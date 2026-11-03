use smithay::wayland::seat::WaylandFocus;
use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle},
};

use crate::state::Desktop;

pub const MAXIMUM_THUMBNAIL_SCALE: f64 = 0.85;
const OVERVIEW_SIDE_MARGIN: i32 = 24;
const OVERVIEW_TOP_MARGIN: i32 = 70;
const OVERVIEW_BOTTOM_MARGIN: i32 = 70;
const OVERVIEW_WINDOW_GAP: i32 = 24;
const WORKSPACE_GAP: i32 = 32;
const WORKSPACE_WIDTH_FRACTION: f64 = 0.60;
const OVERVIEW_TRANSITION: std::time::Duration = std::time::Duration::from_millis(240);

pub struct OverviewTransition {
    pub started_at: std::time::Instant,
    pub initial_progress: f64,
    pub target_progress: f64,
}

impl OverviewTransition {
    pub fn progress(&self) -> f64 {
        let duration = OVERVIEW_TRANSITION.as_secs_f64()
            * (self.target_progress - self.initial_progress).abs();
        if duration == 0.0 {
            return self.target_progress;
        }
        let elapsed = (self.started_at.elapsed().as_secs_f64() / duration).min(1.0);
        let eased = 1.0 - (1.0 - elapsed).powi(3);
        self.initial_progress + (self.target_progress - self.initial_progress) * eased
    }
}

impl Desktop {
    pub fn overview_progress(&self) -> f64 {
        self.overview_transition.as_ref().map_or(
            if self.overview_is_open { 1.0 } else { 0.0 },
            OverviewTransition::progress,
        )
    }

    pub fn set_overview_open(&mut self, open: bool) {
        let progress = self.overview_progress();
        self.overview_is_open = open;
        self.overview_transition = Some(OverviewTransition {
            started_at: std::time::Instant::now(),
            initial_progress: progress,
            target_progress: if open { 1.0 } else { 0.0 },
        });
        self.redraw_requested = true;
    }
}

pub fn workspace_regions(
    desktop: &Desktop,
    output: &Output,
) -> Vec<(usize, Rectangle<i32, Logical>)> {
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
    let width = (geometry.size.w as f64 * WORKSPACE_WIDTH_FRACTION).round() as i32;
    let height = (geometry.size.h - OVERVIEW_TOP_MARGIN - OVERVIEW_BOTTOM_MARGIN).max(1);
    let center = geometry.loc.x + (geometry.size.w - width) / 2;
    let slide_offset = monitor.workspace_slide.as_ref().map_or(0.0, |slide| {
        let progress = (slide.started_at.elapsed().as_secs_f64()
            / crate::workspaces::WORKSPACE_SLIDE_DURATION.as_secs_f64())
        .min(1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        slide.direction as f64 * (1.0 - eased)
    });
    monitor
        .workspaces
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let offset = index as f64 - monitor.active_workspace_index as f64 + slide_offset;
            (
                index,
                Rectangle::new(
                    (
                        center + (offset * (width + WORKSPACE_GAP) as f64).round() as i32,
                        geometry.loc.y + OVERVIEW_TOP_MARGIN,
                    )
                        .into(),
                    (width, height).into(),
                ),
            )
        })
        .collect()
}

fn arrange_windows(
    windows: &[Window],
    region: Rectangle<i32, Logical>,
    gap: i32,
) -> Vec<(Window, Rectangle<i32, Logical>)> {
    if windows.is_empty() {
        return Vec::new();
    }
    let columns = (windows.len() as f64).sqrt().ceil() as i32;
    let rows = (windows.len() as i32 + columns - 1) / columns;
    let width = ((region.size.w - gap * (columns - 1)) / columns).max(1);
    let height = ((region.size.h - gap * (rows - 1)) / rows).max(1);
    windows
        .iter()
        .enumerate()
        .map(|(index, window)| {
            let column = index as i32 % columns;
            let row = index as i32 / columns;
            (
                window.clone(),
                Rectangle::new(
                    (
                        region.loc.x + column * (width + gap),
                        region.loc.y + row * (height + gap),
                    )
                        .into(),
                    (width, height).into(),
                ),
            )
        })
        .collect()
}

fn workspace_windows(workspace: &crate::workspaces::Workspace) -> Vec<Window> {
    let mut windows = workspace.mosaic_order.clone();
    for window in &workspace.windows_bottom_to_top {
        if !windows.contains(window) {
            windows.push(window.clone());
        }
    }
    windows.retain(|window| window.wl_surface().is_some());
    windows
}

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
    workspace_regions(desktop, output)
        .into_iter()
        .filter(|(_, region)| {
            region.loc.x < geometry.loc.x + geometry.size.w
                && region.loc.x + region.size.w > geometry.loc.x
        })
        .flat_map(|(index, region)| {
            let inset = OVERVIEW_SIDE_MARGIN
                .min(region.size.w / 4)
                .min(region.size.h / 4);
            let inner = Rectangle::new(
                (region.loc.x + inset, region.loc.y + inset).into(),
                (
                    (region.size.w - inset * 2).max(1),
                    (region.size.h - inset * 2).max(1),
                )
                    .into(),
            );
            arrange_windows(
                &workspace_windows(&monitor.workspaces[index]),
                inner,
                OVERVIEW_WINDOW_GAP,
            )
        })
        .collect()
}

pub fn thumbnail_region(
    window: &Window,
    region: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let size = window.geometry().size;
    if size.w <= 0 || size.h <= 0 {
        return region;
    }
    let scale = (region.size.w as f64 / size.w as f64)
        .min(region.size.h as f64 / size.h as f64)
        .min(MAXIMUM_THUMBNAIL_SCALE);
    let width = (size.w as f64 * scale).round() as i32;
    let height = (size.h as f64 * scale).round() as i32;
    Rectangle::new(
        (
            region.loc.x + (region.size.w - width) / 2,
            region.loc.y + (region.size.h - height) / 2,
        )
            .into(),
        (width, height).into(),
    )
}

pub fn animated_window_regions(
    desktop: &Desktop,
    output: &Output,
    progress: f64,
) -> Vec<(Window, Rectangle<i32, Logical>)> {
    window_regions(desktop, output)
        .into_iter()
        .map(|(window, region)| {
            let target = thumbnail_region(&window, region);
            let source = desktop
                .space
                .element_location(&window)
                .map(|location| Rectangle::new(location, window.geometry().size))
                .unwrap_or(target);
            let interpolate = |start: i32, end: i32| {
                (start as f64 + (end - start) as f64 * progress).round() as i32
            };
            let result = Rectangle::new(
                (
                    interpolate(source.loc.x, target.loc.x),
                    interpolate(source.loc.y, target.loc.y),
                )
                    .into(),
                (
                    interpolate(source.size.w, target.size.w).max(1),
                    interpolate(source.size.h, target.size.h).max(1),
                )
                    .into(),
            );
            (window, result)
        })
        .collect()
}

pub fn window_at(desktop: &Desktop, location: Point<f64, Logical>) -> Option<Window> {
    let output = desktop.space.output_under(location).next()?;
    window_regions(desktop, output)
        .into_iter()
        .find(|(window, region)| {
            thumbnail_region(window, *region)
                .to_f64()
                .contains(location)
        })
        .map(|(window, _)| window)
}

pub fn workspace_at(desktop: &Desktop, location: Point<f64, Logical>) -> Option<(usize, usize)> {
    let output = desktop.space.output_under(location).next()?;
    let monitor_index = desktop
        .monitors
        .iter()
        .position(|monitor| monitor.output == *output)?;
    let (workspace_index, _) = workspace_regions(desktop, output)
        .into_iter()
        .find(|(_, region)| region.to_f64().contains(location))?;
    Some((monitor_index, workspace_index))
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
