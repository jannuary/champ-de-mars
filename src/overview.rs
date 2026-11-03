use smithay::wayland::seat::WaylandFocus;
use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle},
};

use crate::state::Desktop;

pub const MAXIMUM_THUMBNAIL_SCALE: f64 = 0.85;
const OVERVIEW_SIDE_MARGIN: i32 = 80;
const OVERVIEW_TOP_MARGIN: i32 = 100;
const OVERVIEW_BOTTOM_MARGIN: i32 = 100;
const OVERVIEW_WINDOW_GAP: i32 = 32;

pub fn window_regions(
    desktop: &Desktop,
    output: &Output,
) -> Vec<(Window, Rectangle<i32, Logical>)> {
    let Some(geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let Some(monitor) = desktop
        .monitors
        .iter()
        .find(|monitor| monitor.output == *output)
    else {
        return Vec::new();
    };
    let windows: Vec<_> = monitor
        .active_workspace()
        .windows_bottom_to_top
        .iter()
        .filter(|window| window.wl_surface().is_some())
        .cloned()
        .collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let columns = (windows.len() as f64).sqrt().ceil() as i32;
    let rows = (windows.len() as i32 + columns - 1) / columns;
    let width = (geometry.size.w - OVERVIEW_SIDE_MARGIN * 2 - OVERVIEW_WINDOW_GAP * (columns - 1))
        .max(columns)
        / columns;
    let height = (geometry.size.h
        - OVERVIEW_TOP_MARGIN
        - OVERVIEW_BOTTOM_MARGIN
        - OVERVIEW_WINDOW_GAP * (rows - 1))
        .max(rows)
        / rows;
    windows
        .into_iter()
        .enumerate()
        .map(|(index, window)| {
            let column = index as i32 % columns;
            let row = index as i32 / columns;
            let region = Rectangle::new(
                (
                    geometry.loc.x + OVERVIEW_SIDE_MARGIN + column * (width + OVERVIEW_WINDOW_GAP),
                    geometry.loc.y + OVERVIEW_TOP_MARGIN + row * (height + OVERVIEW_WINDOW_GAP),
                )
                    .into(),
                (width, height).into(),
            );
            (window, region)
        })
        .collect()
}

pub fn window_at(desktop: &Desktop, location: Point<f64, Logical>) -> Option<Window> {
    let output = desktop.space.output_under(location).next()?;
    window_regions(desktop, output)
        .into_iter()
        .find(|(window, region)| {
            let size = window.geometry().size;
            if size.w <= 0 || size.h <= 0 {
                return false;
            }
            let scale = (region.size.w as f64 / size.w as f64)
                .min(region.size.h as f64 / size.h as f64)
                .min(MAXIMUM_THUMBNAIL_SCALE);
            let width = size.w as f64 * scale;
            let height = size.h as f64 * scale;
            let left = region.loc.x as f64 + (region.size.w as f64 - width) / 2.0;
            let top = region.loc.y as f64 + (region.size.h as f64 - height) / 2.0;
            location.x >= left
                && location.x < left + width
                && location.y >= top
                && location.y < top + height
        })
        .map(|(window, _)| window)
}

const ICON_SIZE: i32 = 48;
const ICON_RENDERER: &str = r#"
imports.gi.versions.Gtk = '4.0';
const Gtk = imports.gi.Gtk;
const Gio = imports.gi.Gio;
const GioUnix = imports.gi.GioUnix;
const Gdk = imports.gi.Gdk;
const GdkPixbuf = imports.gi.GdkPixbuf;
Gtk.init();
const app = GioUnix.DesktopAppInfo.new(ARGV[0] + '.desktop');
const icon = app?.get_icon() ?? Gio.ThemedIcon.new(ARGV[0]);
const theme = Gtk.IconTheme.get_for_display(Gdk.Display.get_default());
const paintable = theme.lookup_by_gicon(icon, 48, 1, Gtk.TextDirection.NONE, Gtk.IconLookupFlags.FORCE_REGULAR);
const file = paintable.get_file();
if (file) GdkPixbuf.Pixbuf.new_from_file_at_scale(file.get_path(), 48, 48, true).savev(ARGV[1], 'png', [], []);
"#;

pub fn application_id(window: &Window) -> Option<String> {
    if let Some(surface) = window.toplevel() {
        return smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok()?.app_id.clone())
        });
    }
    window
        .x11_surface()
        .map(|surface| surface.class())
        .filter(|id| !id.is_empty())
}

pub type IconPixels = (Vec<u8>, i32, i32);

pub fn load_icon(application_id: &str, wayland_display: &std::ffi::OsStr) -> Option<IconPixels> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    application_id.hash(&mut hasher);
    let path = std::env::temp_dir().join(format!(
        "champ-overview-icon-{}-{}.png",
        std::process::id(),
        hasher.finish()
    ));
    let status = std::process::Command::new("gjs")
        .args(["-c", ICON_RENDERER, application_id])
        .env("WAYLAND_DISPLAY", wayland_display)
        .arg(&path)
        .status()
        .ok()?;
    if !status.success() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let image = image::open(&path).ok()?.into_rgba8();
    let _ = std::fs::remove_file(path);
    Some((
        image.as_raw().clone(),
        image.width() as i32,
        image.height() as i32,
    ))
}

pub fn icon_buffer(
    pixels: IconPixels,
) -> smithay::backend::renderer::element::memory::MemoryRenderBuffer {
    use smithay::{
        backend::allocator::Fourcc,
        utils::{Buffer, Size, Transform},
    };
    let (bytes, width, height) = pixels;
    smithay::backend::renderer::element::memory::MemoryRenderBuffer::from_slice(
        &bytes,
        Fourcc::Abgr8888,
        Size::<i32, Buffer>::from((width, height)),
        1,
        Transform::Normal,
        None,
    )
}

pub fn icon_location(
    region: Rectangle<i32, Logical>,
    output_location: Point<i32, Logical>,
) -> Point<f64, smithay::utils::Physical> {
    (
        (region.loc.x - output_location.x + (region.size.w - ICON_SIZE) / 2) as f64,
        (region.loc.y - output_location.y + (region.size.h - ICON_SIZE) / 2) as f64,
    )
        .into()
}
