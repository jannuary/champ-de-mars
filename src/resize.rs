use smithay::{
    desktop::Window,
    input::pointer::{CursorIcon, Focus, GrabStartData, PointerHandle},
    reexports::{wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::Resource},
    utils::{Logical, Point, Rectangle, Serial, Size},
    wayland::{seat::WaylandFocus, shell::xdg::ToplevelSurface},
};

use crate::{
    mosaic::WINDOW_SPACING,
    state::Desktop,
    tiling::{
        EdgeSplits, Half, Side, TilingMode, clear_rubber_band, client_maximum_size,
        client_minimum_size, inset_by_spacing, miniature_region, set_preferred_size,
        set_rubber_frame, start_rubber_spring, take_rubber_frame, tiling_mode, workspace_fits,
    },
    window_grab::{WindowGrab, WindowGrabKind},
    xwayland::window_is_served_by_x11,
};

const MINIMUM_LENGTH_WITHOUT_CLIENT_LIMIT: i32 = 1;
const OUTER_THIRD: f64 = 1.0 / 3.0;
const X11_EDGE_OUTSIDE_REACH: f64 = 4.0;
const X11_EDGE_INSIDE_REACH: f64 = 2.0;

fn within_edge_reach(distance: f64) -> bool {
    (-X11_EDGE_OUTSIDE_REACH..=X11_EDGE_INSIDE_REACH).contains(&distance)
}

#[derive(Clone, Copy, PartialEq)]
pub struct ResizeEdges {
    pub horizontal: Option<Side>,
    pub vertical: Option<Half>,
}

pub struct WindowResize {
    pub window: Window,
    pub edges: ResizeEdges,
    pub pointer_start: Point<f64, Logical>,
    pub geometry_start: Rectangle<i32, Logical>,
    pub splits_start: EdgeSplits,
    pub requested_size: Option<Size<i32, Logical>>,
    pub rubber_size: Option<Size<i32, Logical>>,
    pub button_is_released: bool,
}

impl From<xdg_toplevel::ResizeEdge> for ResizeEdges {
    fn from(edge: xdg_toplevel::ResizeEdge) -> Self {
        use xdg_toplevel::ResizeEdge as Edge;
        let horizontal = match edge {
            Edge::Left | Edge::TopLeft | Edge::BottomLeft => Some(Side::Left),
            Edge::Right | Edge::TopRight | Edge::BottomRight => Some(Side::Right),
            _ => None,
        };
        let vertical = match edge {
            Edge::Top | Edge::TopLeft | Edge::TopRight => Some(Half::Top),
            Edge::Bottom | Edge::BottomLeft | Edge::BottomRight => Some(Half::Bottom),
            _ => None,
        };
        Self {
            horizontal,
            vertical,
        }
    }
}

impl ResizeEdges {
    fn is_empty(self) -> bool {
        self.horizontal.is_none() && self.vertical.is_none()
    }

    fn near_pointer(
        location: Point<f64, Logical>,
        geometry: Rectangle<i32, Logical>,
    ) -> Option<Self> {
        let geometry = geometry.to_f64();
        let left = location.x - geometry.loc.x;
        let right = geometry.loc.x + geometry.size.w - location.x;
        let top = location.y - geometry.loc.y;
        let bottom = geometry.loc.y + geometry.size.h - location.y;
        let horizontal = match (left, right) {
            (left, _) if within_edge_reach(left) => Some(Side::Left),
            (_, right) if within_edge_reach(right) => Some(Side::Right),
            _ => None,
        };
        let vertical = match (top, bottom) {
            (top, _) if within_edge_reach(top) => Some(Half::Top),
            (_, bottom) if within_edge_reach(bottom) => Some(Half::Bottom),
            _ => None,
        };
        let edges = Self {
            horizontal,
            vertical,
        };
        (!edges.is_empty()).then_some(edges)
    }

    fn nearest_to_pointer(
        location: Point<f64, Logical>,
        geometry: Rectangle<i32, Logical>,
    ) -> Self {
        let geometry = geometry.to_f64();
        let fraction_across = (location.x - geometry.loc.x) / geometry.size.w;
        let fraction_down = (location.y - geometry.loc.y) / geometry.size.h;
        let horizontal = match fraction_across {
            fraction if fraction < OUTER_THIRD => Some(Side::Left),
            fraction if fraction > 1.0 - OUTER_THIRD => Some(Side::Right),
            _ => None,
        };
        let vertical = match fraction_down {
            fraction if fraction < OUTER_THIRD => Some(Half::Top),
            fraction if fraction > 1.0 - OUTER_THIRD => Some(Half::Bottom),
            _ => None,
        };
        let edges = Self {
            horizontal,
            vertical,
        };
        match edges.is_empty() {
            true => Self {
                horizontal: Some(Side::Right),
                vertical: Some(Half::Bottom),
            },
            false => edges,
        }
    }

    fn facing_the_rest_of_the_monitor(mode: TilingMode) -> Self {
        let horizontal = mode.side().map(|side| match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        });
        let vertical = match mode {
            TilingMode::EdgeQuarter(_, Half::Top) => Some(Half::Bottom),
            TilingMode::EdgeQuarter(_, Half::Bottom) => Some(Half::Top),
            _ => None,
        };
        Self {
            horizontal,
            vertical,
        }
    }

    fn allowed_in(self, mode: TilingMode) -> Self {
        if matches!(mode, TilingMode::Mosaic | TilingMode::Dialog) {
            return self;
        }
        let allowed = Self::facing_the_rest_of_the_monitor(mode);
        Self {
            horizontal: self
                .horizontal
                .filter(|_| self.horizontal == allowed.horizontal),
            vertical: self.vertical.filter(|_| self.vertical == allowed.vertical),
        }
    }

    fn cursor_icon(self) -> CursorIcon {
        match (self.horizontal, self.vertical) {
            (Some(Side::Left), Some(Half::Top)) => CursorIcon::NwResize,
            (Some(Side::Right), Some(Half::Top)) => CursorIcon::NeResize,
            (Some(Side::Left), Some(Half::Bottom)) => CursorIcon::SwResize,
            (Some(Side::Right), Some(Half::Bottom)) => CursorIcon::SeResize,
            (Some(Side::Left), None) => CursorIcon::WResize,
            (Some(Side::Right), None) => CursorIcon::EResize,
            (None, Some(Half::Top)) => CursorIcon::NResize,
            (None, Some(Half::Bottom)) => CursorIcon::SResize,
            (None, None) => CursorIcon::Default,
        }
    }
}

const RUBBER_BAND_RESISTANCE: f64 = 0.55;

fn rubber_length(requested: i32, clamped: i32, minimum: i32) -> i32 {
    let below_minimum = minimum > 0 && requested < minimum;
    match below_minimum {
        true => {
            let distance_past_minimum = (minimum - requested) as f64;
            let minimum_length = minimum as f64;
            let resisted_length = minimum_length
                / (1.0 + distance_past_minimum * RUBBER_BAND_RESISTANCE / minimum_length);
            (resisted_length.round() as i32).max(MINIMUM_LENGTH_WITHOUT_CLIENT_LIMIT)
        }
        false => clamped,
    }
}

fn length_within_limits(requested: i32, minimum: i32, maximum: i32, room: i32) -> i32 {
    let upper_limit = match maximum {
        0 => room,
        client_maximum => client_maximum.min(room),
    };
    requested
        .min(upper_limit)
        .max(minimum.max(MINIMUM_LENGTH_WITHOUT_CLIENT_LIMIT))
}

fn anchored_location(
    edges: ResizeEdges,
    start: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
) -> Point<i32, Logical> {
    Point::from((
        match edges.horizontal {
            Some(Side::Left) => start.loc.x + start.size.w - size.w,
            _ => start.loc.x,
        },
        match edges.vertical {
            Some(Half::Top) => start.loc.y + start.size.h - size.h,
            _ => start.loc.y,
        },
    ))
}

fn room_for_resize(
    edges: ResizeEdges,
    start: Rectangle<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Size<i32, Logical> {
    Size::from((
        match edges.horizontal {
            Some(Side::Left) => start.loc.x + start.size.w - area.loc.x,
            Some(Side::Right) => area.loc.x + area.size.w - start.loc.x,
            None => area.size.w,
        },
        match edges.vertical {
            Some(Half::Top) => start.loc.y + start.size.h - area.loc.y,
            Some(Half::Bottom) => area.loc.y + area.size.h - start.loc.y,
            None => area.size.h,
        },
    ))
}

fn set_window_is_resizing(window: &Window, is_resizing: bool) {
    let Some(toplevel) = window.toplevel() else {
        return;
    };
    toplevel.with_pending_state(|pending_state| {
        match is_resizing {
            true => pending_state.states.set(xdg_toplevel::State::Resizing),
            false => pending_state.states.unset(xdg_toplevel::State::Resizing),
        };
    });
    toplevel.send_pending_configure();
}

impl Desktop {
    pub fn start_window_resize(
        &mut self,
        toplevel: &ToplevelSurface,
        serial: Serial,
        edges: ResizeEdges,
    ) {
        let pointer = self.pointer.clone();
        if !pointer.has_grab(serial) {
            return;
        }
        if let Some(window) = self.window_for_toplevel(toplevel) {
            self.begin_client_window_resize(&window, &pointer, serial, edges);
        }
    }

    fn begin_client_window_resize(
        &mut self,
        window: &Window,
        pointer: &PointerHandle<Desktop>,
        serial: Serial,
        edges: ResizeEdges,
    ) {
        let Some(start_data) = pointer.grab_start_data() else {
            return;
        };
        let Some(window_surface) = window.wl_surface() else {
            return;
        };
        let grabbed_this_client = start_data
            .focus
            .as_ref()
            .is_some_and(|(surface, _)| surface.id().same_client_as(&window_surface.id()));
        if grabbed_this_client {
            self.begin_window_resize(window, start_data, pointer, serial, edges);
        }
    }

    pub fn start_modifier_window_resize(
        &mut self,
        window: &Window,
        button: u32,
        location: Point<f64, Logical>,
        serial: Serial,
    ) {
        let Some(geometry) = self.space.element_geometry(window) else {
            return;
        };
        let mode = tiling_mode(window);
        let edges = match mode {
            TilingMode::Mosaic | TilingMode::Dialog => {
                ResizeEdges::nearest_to_pointer(location, geometry)
            }
            tiled => ResizeEdges::facing_the_rest_of_the_monitor(tiled),
        };
        let start_data = GrabStartData {
            focus: None,
            button,
            location,
        };
        let pointer = self.pointer.clone();
        self.begin_window_resize(window, start_data, &pointer, serial, edges);
    }

    pub fn start_x11_edge_window_resize(
        &mut self,
        button: u32,
        location: Point<f64, Logical>,
        serial: Serial,
    ) -> bool {
        let Some((window, edges)) = self.x11_window_near_edge(location) else {
            return false;
        };
        let start_data = GrabStartData {
            focus: None,
            button,
            location,
        };
        let pointer = self.pointer.clone();
        if !self.begin_window_resize(&window, start_data, &pointer, serial, edges) {
            return false;
        }
        self.focus_window(Some(&window));
        true
    }

    fn x11_window_near_edge(&self, location: Point<f64, Logical>) -> Option<(Window, ResizeEdges)> {
        let monitor_index = self.monitor_index_under_pointer();
        let monitor = self.monitors.get(monitor_index)?;
        let mut outside_candidate = None;
        for window in monitor
            .active_workspace()
            .windows_bottom_to_top
            .iter()
            .rev()
        {
            let Some(geometry) = self.space.element_geometry(window) else {
                continue;
            };
            if geometry.to_f64().contains(location) {
                if !window_is_served_by_x11(self, window) || miniature_region(window).is_some() {
                    return None;
                }
                return ResizeEdges::near_pointer(location, geometry)
                    .map(|edges| (window.clone(), edges));
            }
            if outside_candidate.is_none()
                && window_is_served_by_x11(self, window)
                && miniature_region(window).is_none()
                && let Some(edges) = ResizeEdges::near_pointer(location, geometry)
            {
                outside_candidate = Some((window.clone(), edges));
            }
        }
        outside_candidate
    }

    fn begin_window_resize(
        &mut self,
        window: &Window,
        start_data: GrabStartData<Desktop>,
        pointer: &PointerHandle<Desktop>,
        serial: Serial,
        requested_edges: ResizeEdges,
    ) -> bool {
        let mode = tiling_mode(window);
        let edges = requested_edges.allowed_in(mode);
        if mode.needs_whole_workspace() || edges.is_empty() {
            return false;
        }
        let Some(geometry_start) = self.space.element_geometry(window) else {
            return false;
        };
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return false;
        };

        self.window_resize = Some(WindowResize {
            window: window.clone(),
            edges,
            pointer_start: start_data.location,
            geometry_start,
            splits_start: self.monitors[monitor_index].active_workspace().splits,
            requested_size: None,
            rubber_size: None,
            button_is_released: false,
        });
        self.grab_cursor_icon = Some(edges.cursor_icon());
        clear_rubber_band(window);
        set_window_is_resizing(window, true);
        let grab = WindowGrab {
            start_data,
            window: window.clone(),
            kind: WindowGrabKind::Resize,
        };
        pointer.set_grab(self, grab, serial, Focus::Clear);
        true
    }

    pub fn apply_window_resize(&mut self) {
        let Some(window) = self
            .window_resize
            .as_ref()
            .map(|resize| resize.window.clone())
        else {
            return;
        };
        match tiling_mode(&window) {
            TilingMode::Mosaic | TilingMode::Dialog => self.resize_mosaic_window(&window),
            _ => self.move_edge_splits(&window),
        }
    }

    fn resize_mosaic_window(&mut self, window: &Window) {
        let pointer_location = self.pointer.current_location();
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let Some(areas) = self.monitor_areas(monitor_index) else {
            return;
        };
        let area = inset_by_spacing(areas.usable);
        let minimum = client_minimum_size(window);
        let maximum = client_maximum_size(window);
        let Some(resize) = self.window_resize.as_mut() else {
            return;
        };

        let start = resize.geometry_start;
        let offset = (pointer_location - resize.pointer_start).to_i32_round::<i32>();
        let requested_width = match resize.edges.horizontal {
            Some(Side::Left) => start.size.w - offset.x,
            Some(Side::Right) => start.size.w + offset.x,
            None => start.size.w,
        };
        let requested_height = match resize.edges.vertical {
            Some(Half::Top) => start.size.h - offset.y,
            Some(Half::Bottom) => start.size.h + offset.y,
            None => start.size.h,
        };
        let room = room_for_resize(resize.edges, start, area);
        let size = Size::from((
            length_within_limits(requested_width, minimum.w, maximum.w, room.w),
            length_within_limits(requested_height, minimum.h, maximum.h, room.h),
        ));
        let rubber_size = Size::from((
            rubber_length(requested_width, size.w, minimum.w),
            rubber_length(requested_height, size.h, minimum.h),
        ));
        if resize.requested_size == Some(size) && resize.rubber_size == Some(rubber_size) {
            return;
        }
        resize.requested_size = Some(size);
        resize.rubber_size = Some(rubber_size);
        let rubber_frame = (rubber_size != size).then(|| {
            Rectangle::new(
                anchored_location(resize.edges, start, rubber_size),
                rubber_size,
            )
        });
        set_rubber_frame(window, rubber_frame);

        let location = anchored_location(resize.edges, start, size);
        if tiling_mode(window) == TilingMode::Dialog {
            self.resize_dialog(window, monitor_index, location, size);
            return;
        }
        set_preferred_size(window, size);
        self.retile_monitor(monitor_index);
    }

    fn move_edge_splits(&mut self, window: &Window) {
        let pointer_location = self.pointer.current_location();
        let Some(side) = tiling_mode(window).side() else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let Some(areas) = self.monitor_areas(monitor_index) else {
            return;
        };
        let Some(resize) = self.window_resize.as_ref() else {
            return;
        };

        let area = inset_by_spacing(areas.usable);
        let offset = pointer_location - resize.pointer_start;
        let mut splits = resize.splits_start;
        if resize.edges.horizontal.is_some() {
            let available_width = (area.size.w - WINDOW_SPACING) as f64;
            splits.move_column_divider(offset.x / available_width);
        }
        if resize.edges.vertical.is_some() {
            let available_height = (area.size.h - WINDOW_SPACING) as f64;
            splits.move_quarter_divider(side, offset.y / available_height);
        }

        let workspace = self.monitors[monitor_index].active_workspace_mut();
        let previous_splits = workspace.splits;
        if splits == previous_splits {
            return;
        }
        workspace.splits = splits;
        if !workspace_fits(workspace, areas) {
            workspace.splits = previous_splits;
            return;
        }
        self.retile_monitor(monitor_index);
    }

    pub fn finish_window_resize(&mut self) {
        let button_is_released = self
            .window_resize
            .as_ref()
            .is_some_and(|resize| resize.button_is_released);
        if !button_is_released {
            return;
        }
        let Some(resize) = self.window_resize.take() else {
            return;
        };
        set_window_is_resizing(&resize.window, false);
        let released_frame = take_rubber_frame(&resize.window);
        if tiling_mode(&resize.window) == TilingMode::Mosaic
            && let Some(size) = resize.requested_size
        {
            set_preferred_size(&resize.window, size);
        }
        let Some(monitor_index) = self.monitor_index_holding(&resize.window) else {
            return;
        };
        self.retile_monitor(monitor_index);
        if let Some(released_frame) = released_frame {
            let settled_location = self
                .space
                .element_location(&resize.window)
                .unwrap_or(released_frame.loc);
            let settled_size = resize.requested_size.unwrap_or(released_frame.size);
            start_rubber_spring(
                &resize.window,
                released_frame,
                Rectangle::new(settled_location, settled_size),
            );
            self.redraw_requested = true;
        }
    }
}
