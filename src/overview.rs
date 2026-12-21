use smithay::wayland::seat::WaylandFocus;
use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle},
};

use crate::state::Desktop;

pub(crate) const OVERVIEW_TOP_MARGIN: i32 = 70;
pub(crate) const OVERVIEW_BOTTOM_MARGIN: i32 = 112;
const WORKSPACE_GAP: i32 = 32;
pub(crate) const WORKSPACE_WIDTH_FRACTION: f64 = 0.60;
pub const WORKSPACE_STRIP_HEIGHT_FRACTION: f64 = 0.16;
const WORKSPACE_STRIP_GAP: i32 = 12;
const OVERVIEW_TRANSITION: std::time::Duration = std::time::Duration::from_millis(300);
const OVERVIEW_BOUNCE: f64 = 0.7;

fn eased_past_the_end_and_back(elapsed_fraction: f64) -> f64 {
    let remaining = elapsed_fraction - 1.0;
    1.0 + (OVERVIEW_BOUNCE + 1.0) * remaining.powi(3) + OVERVIEW_BOUNCE * remaining.powi(2)
}

pub struct OverviewTransition {
    pub started_at: std::time::Instant,
    pub initial_progress: f64,
    pub target_progress: f64,
    pub held_by_fingers: bool,
}

impl OverviewTransition {
    pub fn towards(current_progress: f64, target_progress: f64) -> Self {
        Self {
            started_at: std::time::Instant::now(),
            initial_progress: current_progress,
            target_progress,
            held_by_fingers: false,
        }
    }

    pub fn held_by_fingers_at(progress: f64) -> Self {
        Self {
            started_at: std::time::Instant::now(),
            initial_progress: progress,
            target_progress: progress,
            held_by_fingers: true,
        }
    }

    fn duration(&self) -> f64 {
        OVERVIEW_TRANSITION.as_secs_f64() * (self.target_progress - self.initial_progress).abs()
    }

    pub fn is_finished(&self) -> bool {
        !self.held_by_fingers && self.started_at.elapsed().as_secs_f64() >= self.duration()
    }

    pub fn progress(&self) -> f64 {
        if self.held_by_fingers {
            return self.initial_progress;
        }
        if self.is_finished() {
            return self.target_progress;
        }
        let elapsed = self.started_at.elapsed().as_secs_f64() / self.duration();
        let eased = eased_past_the_end_and_back(elapsed);
        self.initial_progress + (self.target_progress - self.initial_progress) * eased
    }
}

const HOT_SPOT_DEPTH: f64 = 1.0;
const HOT_SPOT_REARM_DISTANCE: f64 = 50.0;
const HOT_SLAM_SPEED: f64 = 2000.0;
const HOT_SLAM_DISTANCE: f64 = 4.0;
const HOT_SLAM_WINDOW: std::time::Duration = std::time::Duration::from_millis(100);
const HOT_SLAM_TRAIL: std::time::Duration = std::time::Duration::from_millis(150);

#[derive(Clone, Copy, PartialEq)]
enum HotSpotNearness {
    InCorner,
    OnBottomEdge,
    Near,
    Away,
}

fn hot_spot_nearness(
    location: Point<f64, Logical>,
    monitor: Rectangle<i32, Logical>,
) -> HotSpotNearness {
    let monitor = monitor.to_f64();
    let from_left = location.x - monitor.loc.x;
    let from_top = location.y - monitor.loc.y;
    let from_bottom = monitor.loc.y + monitor.size.h - 1.0 - location.y;
    let in_corner = from_left < HOT_SPOT_DEPTH && from_top < HOT_SPOT_DEPTH;
    let on_bottom_edge = from_bottom < HOT_SPOT_DEPTH;
    if in_corner {
        return HotSpotNearness::InCorner;
    }
    if on_bottom_edge {
        return HotSpotNearness::OnBottomEdge;
    }
    let near_corner = from_left < HOT_SPOT_REARM_DISTANCE && from_top < HOT_SPOT_REARM_DISTANCE;
    let near_bottom_edge = from_bottom < HOT_SPOT_REARM_DISTANCE;
    match near_corner || near_bottom_edge {
        true => HotSpotNearness::Near,
        false => HotSpotNearness::Away,
    }
}

impl Desktop {
    fn pointer_is_slamming(
        &mut self,
        now: std::time::Instant,
        location: Point<f64, Logical>,
    ) -> bool {
        self.pointer_trail.push_back((now, location));
        while let Some((recorded_at, _)) = self.pointer_trail.front() {
            if now.duration_since(*recorded_at) <= HOT_SLAM_TRAIL {
                break;
            }
            self.pointer_trail.pop_front();
        }
        let Some((started_at, started_from)) = self
            .pointer_trail
            .iter()
            .find(|(recorded_at, _)| now.duration_since(*recorded_at) <= HOT_SLAM_WINDOW)
            .copied()
        else {
            return false;
        };
        let elapsed = now.duration_since(started_at).as_secs_f64();
        let downwards = location.y - started_from.y;
        elapsed > 0.0 && downwards >= HOT_SLAM_DISTANCE && downwards / elapsed >= HOT_SLAM_SPEED
    }

    pub fn check_hot_spots(&mut self, location: Point<f64, Logical>, pointer_is_captured: bool) {
        if pointer_is_captured {
            // A pointer constraint holds the mouse (a game's mouse-look): in-game
            // movement must not trigger hot spots, and a corner position reached
            // under the constraint must not fire when the game releases it.
            self.hot_spots_are_armed = false;
            return;
        }
        let slammed = self.pointer_is_slamming(std::time::Instant::now(), location);
        let Some(monitor_index) = self.monitor_index_at(location) else {
            return;
        };
        let Some(monitor) = self
            .space
            .output_geometry(&self.monitors[monitor_index].output)
        else {
            return;
        };
        let at_a_hot_spot = match hot_spot_nearness(location, monitor) {
            HotSpotNearness::Away => {
                self.hot_spots_are_armed = true;
                false
            }
            HotSpotNearness::Near => false,
            HotSpotNearness::InCorner => self.hot_spots_are_armed,
            // Getting to the bottom edge is easy by accident, so only a fast
            // downward slam counts, and only once per approach.
            HotSpotNearness::OnBottomEdge => {
                if self.hot_spots_are_armed && !slammed {
                    self.hot_spots_are_armed = false;
                }
                self.hot_spots_are_armed && slammed
            }
        };
        if !at_a_hot_spot {
            return;
        }
        let is_busy = self.pointer.is_grabbed()
            || self.switcher_is_open()
            || self.session_is_locked()
            || self.is_selecting_region()
            || self.monitors[monitor_index]
                .active_workspace()
                .is_fullscreen();
        if !is_busy {
            self.hot_spots_are_armed = false;
            self.set_overview_open(!self.overview_is_open);
        }
    }

    pub fn overview_progress(&self) -> f64 {
        self.overview_transition.as_ref().map_or(
            if self.overview_is_open { 1.0 } else { 0.0 },
            OverviewTransition::progress,
        )
    }

    pub fn set_overview_open(&mut self, open: bool) {
        if open {
            self.window_switcher = None;
        }
        let progress = self.overview_progress();
        self.overview_is_open = open;
        if !open {
            self.focus_window(self.focused_window.clone().as_ref());
        }
        self.refresh_pointer_focus();
        self.forget_overview_window_press();
        if !open && self.app_grid_is_open {
            self.set_app_grid_open(false);
        }
        let target_progress = if open { 1.0 } else { 0.0 };
        self.overview_transition = Some(OverviewTransition::towards(progress, target_progress));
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
        slide.direction as f64 * (1.0 - slide.progress())
    });
    let workspace_count = monitor.workspaces.len() as i32;
    let fitted_width = ((geometry.size.w - WORKSPACE_GAP * (workspace_count + 1))
        / workspace_count)
        .clamp(1, width);
    let fitted_height = (height as f64 * fitted_width as f64 / width as f64).round() as i32;
    let fitted_row_width = workspace_count * fitted_width + (workspace_count - 1) * WORKSPACE_GAP;
    let fitted_left = geometry.loc.x + (geometry.size.w - fitted_row_width) / 2;
    let fitted_top = geometry.loc.y + OVERVIEW_TOP_MARGIN + (height - fitted_height) / 2;
    let fit_amount = desktop.workspaces_fit_amount();
    let strip_amount = desktop.app_grid_progress();
    let strip_height = (geometry.size.h as f64 * WORKSPACE_STRIP_HEIGHT_FRACTION).round() as i32;
    let strip_width = (width as f64 * strip_height as f64 / height as f64).round() as i32;
    let strip_left = geometry.loc.x + (geometry.size.w - strip_width) / 2;
    monitor
        .workspaces
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let offset = index as f64 - monitor.active_workspace_index as f64 + slide_offset;
            let in_a_row_around_the_active_one = Rectangle::new(
                (
                    center + (offset * (width + WORKSPACE_GAP) as f64).round() as i32,
                    geometry.loc.y + OVERVIEW_TOP_MARGIN,
                )
                    .into(),
                (width, height).into(),
            );
            let all_fitted_in_a_row = Rectangle::new(
                (
                    fitted_left + index as i32 * (fitted_width + WORKSPACE_GAP),
                    fitted_top,
                )
                    .into(),
                (fitted_width, fitted_height).into(),
            );
            let in_a_strip_above_the_app_grid = Rectangle::new(
                (
                    strip_left
                        + (offset * (strip_width + WORKSPACE_STRIP_GAP) as f64).round() as i32,
                    geometry.loc.y + OVERVIEW_TOP_MARGIN,
                )
                    .into(),
                (strip_width, strip_height).into(),
            );
            let picked = blended(
                in_a_row_around_the_active_one,
                all_fitted_in_a_row,
                fit_amount,
            );
            (
                index,
                blended(picked, in_a_strip_above_the_app_grid, strip_amount),
            )
        })
        .collect()
}

pub(crate) fn blended(
    start: Rectangle<i32, Logical>,
    end: Rectangle<i32, Logical>,
    amount: f64,
) -> Rectangle<i32, Logical> {
    let interpolate =
        |start: i32, end: i32| (start as f64 + (end - start) as f64 * amount).round() as i32;
    Rectangle::new(
        (
            interpolate(start.loc.x, end.loc.x),
            interpolate(start.loc.y, end.loc.y),
        )
            .into(),
        (
            interpolate(start.size.w, end.size.w).max(1),
            interpolate(start.size.h, end.size.h).max(1),
        )
            .into(),
    )
}

fn slot_scale(monitor: Rectangle<i32, Logical>, slot: Rectangle<i32, Logical>) -> f64 {
    (slot.size.w as f64 / monitor.size.w as f64).min(slot.size.h as f64 / monitor.size.h as f64)
}

pub fn shown_in_slot(
    region: Rectangle<i32, Logical>,
    monitor: Rectangle<i32, Logical>,
    slot: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let scale = slot_scale(monitor, slot);
    let shown_width = monitor.size.w as f64 * scale;
    let shown_height = monitor.size.h as f64 * scale;
    let origin_x = slot.loc.x as f64 + (slot.size.w as f64 - shown_width) / 2.0;
    let origin_y = slot.loc.y as f64 + (slot.size.h as f64 - shown_height) / 2.0;
    let left = origin_x + (region.loc.x - monitor.loc.x) as f64 * scale;
    let top = origin_y + (region.loc.y - monitor.loc.y) as f64 * scale;
    let right = left + region.size.w as f64 * scale;
    let bottom = top + region.size.h as f64 * scale;
    Rectangle::new(
        (left.round() as i32, top.round() as i32).into(),
        (
            ((right.round() - left.round()) as i32).max(1),
            ((bottom.round() - top.round()) as i32).max(1),
        )
            .into(),
    )
}

struct OverviewPlacement {
    window: Window,
    in_slot: Rectangle<i32, Logical>,
    at_full_size: Rectangle<i32, Logical>,
}

pub fn window_regions(
    desktop: &Desktop,
    output: &Output,
) -> Vec<(Window, Rectangle<i32, Logical>)> {
    overview_placements(desktop, output)
        .into_iter()
        .map(|placement| (placement.window, placement.in_slot))
        .collect()
}

fn overview_placements(desktop: &Desktop, output: &Output) -> Vec<OverviewPlacement> {
    let Some(geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let Some(monitor_index) = desktop
        .monitors
        .iter()
        .position(|monitor| monitor.output == *output)
    else {
        return Vec::new();
    };
    workspace_regions(desktop, output)
        .into_iter()
        .filter(|(_, slot)| {
            slot.loc.x < geometry.loc.x + geometry.size.w
                && slot.loc.x + slot.size.w > geometry.loc.x
        })
        .flat_map(|(workspace_index, slot)| {
            let current_slot_x = geometry.loc.x + (geometry.size.w - slot.size.w) / 2;
            let full_size_shift =
                ((slot.loc.x - current_slot_x) as f64 / slot_scale(geometry, slot)).round() as i32;
            desktop
                .workspace_layout(monitor_index, workspace_index)
                .into_iter()
                .filter(|(window, _)| window.wl_surface().is_some())
                .map(move |(window, region)| {
                    let mut at_full_size = region;
                    at_full_size.loc.x += full_size_shift;
                    OverviewPlacement {
                        in_slot: shown_in_slot(region, geometry, slot),
                        at_full_size,
                        window,
                    }
                })
        })
        .collect()
}

pub fn animated_window_regions(
    desktop: &Desktop,
    output: &Output,
    progress: f64,
) -> Vec<(Window, Rectangle<i32, Logical>)> {
    let mut regions = overview_placements(desktop, output)
        .into_iter()
        .map(|placement| {
            let OverviewPlacement {
                window,
                in_slot: target,
                at_full_size,
            } = placement;
            let source = desktop
                .space
                .element_geometry(&window)
                .or_else(|| crate::tiling::miniature_region(&window))
                .unwrap_or(at_full_size);
            (window, blended(source, target, progress))
        })
        .map(|(window, region)| {
            let region = desktop
                .dragged_overview_window_region(&window)
                .unwrap_or(region);
            (window, region)
        })
        .collect::<Vec<_>>();
    regions.sort_by_key(|(window, _)| desktop.dragged_overview_window_region(window).is_none());
    regions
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
    let surface = window.toplevel()?;
    smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
        states
            .data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .and_then(|data| data.lock().ok()?.app_id.clone())
    })
}

pub type IconPixels = (Vec<u8>, i32, i32);

const BYTES_PER_PIXEL: usize = 4;
const BLUE_BYTE: usize = 0;
const RED_BYTE: usize = 2;

pub enum IconSource {
    Themed(String),
    DrawnByTheApp(smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer),
}

impl IconSource {
    pub fn cache_key(&self) -> String {
        use smithay::reexports::wayland_server::Resource;
        use std::hash::{Hash, Hasher};
        match self {
            Self::Themed(name) => name.clone(),
            Self::DrawnByTheApp(buffer) => {
                let mut client_and_buffer = std::collections::hash_map::DefaultHasher::new();
                buffer.id().hash(&mut client_and_buffer);
                format!("drawn by the app in {}", client_and_buffer.finish())
            }
        }
    }
}

fn icon_buffer_width(
    buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
) -> i32 {
    smithay::wayland::shm::with_buffer_contents(buffer, |_, _, data| data.width).unwrap_or(0)
}

fn icon_set_by_the_app(window: &Window) -> Option<IconSource> {
    let toplevel = window.toplevel()?;
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        let mut cached_icon = states
            .cached_state
            .get::<smithay::wayland::xdg_toplevel_icon::ToplevelIconCachedState>(
        );
        let icon = cached_icon.current();
        if let Some(name) = icon.icon_name() {
            return Some(IconSource::Themed(name.to_owned()));
        }
        icon.buffers()
            .iter()
            .map(|(buffer, _)| buffer)
            .max_by_key(|buffer| icon_buffer_width(buffer))
            .cloned()
            .map(IconSource::DrawnByTheApp)
    })
}

pub fn icon_source(window: &Window) -> Option<IconSource> {
    icon_set_by_the_app(window).or_else(|| application_id(window).map(IconSource::Themed))
}

pub fn icon_drawn_by_the_app(
    buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
) -> Option<IconPixels> {
    let rgba_image =
        smithay::wayland::shm::with_buffer_contents(buffer, |pool, pool_length, data| {
            // SAFETY: the shm pool stays mapped for this call, as with_buffer_contents promises.
            let pool = unsafe { std::slice::from_raw_parts(pool, pool_length) };
            let row_length = data.width as usize * BYTES_PER_PIXEL;
            let mut rgba = Vec::with_capacity(row_length * data.height as usize);
            for row in 0..data.height as usize {
                let row_start = data.offset as usize + row * data.stride as usize;
                rgba.extend_from_slice(pool.get(row_start..row_start + row_length)?);
            }
            for pixel in rgba.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
                pixel.swap(BLUE_BYTE, RED_BYTE);
            }
            image::RgbaImage::from_raw(data.width as u32, data.height as u32, rgba)
        })
        .ok()??;
    let shown = image::imageops::resize(
        &rgba_image,
        ICON_SIZE as u32,
        ICON_SIZE as u32,
        image::imageops::FilterType::Triangle,
    );
    Some((shown.into_raw(), ICON_SIZE, ICON_SIZE))
}

pub fn load_icon(application_id: &str, wayland_display: &std::ffi::OsStr) -> Option<IconPixels> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    application_id.hash(&mut hasher);
    let private_directory = crate::logging::runtime_directory();
    let path = private_directory.join(format!(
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
    output_scale: smithay::utils::Scale<f64>,
) -> Point<f64, smithay::utils::Physical> {
    let icon_size: smithay::utils::Size<i32, Logical> = (ICON_SIZE, ICON_SIZE).into();
    let centered_in_region = region.loc - output_location
        + Point::from((
            (region.size.w - icon_size.w) / 2,
            (region.size.h - icon_size.h) / 2,
        ));
    centered_in_region.to_f64().to_physical(output_scale)
}
