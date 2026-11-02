use smithay::{
    desktop::Window,
    input::Seat,
    input::pointer::{CursorIcon, Focus, GrabStartData, PointerHandle},
    reexports::{wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::Resource},
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size},
    wayland::{seat::WaylandFocus, shell::xdg::ToplevelSurface},
    xwayland::xwm::ResizeEdge as X11ResizeEdge,
};

use crate::{
    mosaic::WINDOW_SPACING,
    state::Desktop,
    tiling::{
        EdgeSplits, Half, Side, TilingMode, client_maximum_size, client_minimum_size,
        inset_by_spacing, set_preferred_size, tiling_mode, workspace_fits,
    },
    window_grab::{WindowGrab, WindowGrabKind},
};

const MINIMUM_LENGTH_WITHOUT_CLIENT_LIMIT: i32 = 1;
const OUTER_THIRD: f64 = 1.0 / 3.0;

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

impl From<X11ResizeEdge> for ResizeEdges {
    fn from(edge: X11ResizeEdge) -> Self {
        use X11ResizeEdge as Edge;
        let horizontal = match edge {
            Edge::Left | Edge::TopLeft | Edge::BottomLeft => Some(Side::Left),
            Edge::Right | Edge::TopRight | Edge::BottomRight => Some(Side::Right),
            Edge::Top | Edge::Bottom => None,
        };
        let vertical = match edge {
            Edge::Top | Edge::TopLeft | Edge::TopRight => Some(Half::Top),
            Edge::Bottom | Edge::BottomLeft | Edge::BottomRight => Some(Half::Bottom),
            Edge::Left | Edge::Right => None,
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
        if mode == TilingMode::Mosaic {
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

fn length_within_limits(requested: i32, minimum: i32, maximum: i32, room: i32) -> i32 {
    let upper_limit = match maximum {
        0 => room,
        client_maximum => client_maximum.min(room),
    };
    requested
        .min(upper_limit)
        .max(minimum.max(MINIMUM_LENGTH_WITHOUT_CLIENT_LIMIT))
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

fn request_window_size(window: &Window, region: Rectangle<i32, Logical>) {
    if let Some(toplevel) = window.toplevel() {
        toplevel.with_pending_state(|pending_state| pending_state.size = Some(region.size));
        toplevel.send_pending_configure();
    }
    if let Some(surface) = window.x11_surface()
        && let Err(configure_error) = surface.configure(region)
    {
        tracing::warn!("failed to resize an X11 window: {configure_error}");
    }
}

fn location_keeping_far_edges_still(
    geometry_start: Rectangle<i32, Logical>,
    edges: ResizeEdges,
    size: Size<i32, Logical>,
) -> Point<i32, Logical> {
    let x = match edges.horizontal {
        Some(Side::Left) => geometry_start.loc.x + geometry_start.size.w - size.w,
        _ => geometry_start.loc.x,
    };
    let y = match edges.vertical {
        Some(Half::Top) => geometry_start.loc.y + geometry_start.size.h - size.h,
        _ => geometry_start.loc.y,
    };
    (x, y).into()
}

impl Desktop {
    pub fn start_window_resize(
        &mut self,
        toplevel: &ToplevelSurface,
        seat: &Seat<Desktop>,
        serial: Serial,
        edges: ResizeEdges,
    ) {
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        if !pointer.has_grab(serial) {
            return;
        }
        if let Some(window) = self.window_for_toplevel(toplevel) {
            self.begin_client_window_resize(&window, &pointer, serial, edges);
        }
    }

    pub fn start_x11_window_resize(&mut self, window: &Window, edges: ResizeEdges) {
        let pointer = self.seat.get_pointer().unwrap();
        self.begin_client_window_resize(window, &pointer, SERIAL_COUNTER.next_serial(), edges);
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
            TilingMode::Mosaic => ResizeEdges::nearest_to_pointer(location, geometry),
            tiled => ResizeEdges::facing_the_rest_of_the_monitor(tiled),
        };
        let start_data = GrabStartData {
            focus: None,
            button,
            location,
        };
        let pointer = self.seat.get_pointer().unwrap();
        self.begin_window_resize(window, start_data, &pointer, serial, edges);
    }

    fn begin_window_resize(
        &mut self,
        window: &Window,
        start_data: GrabStartData<Desktop>,
        pointer: &PointerHandle<Desktop>,
        serial: Serial,
        requested_edges: ResizeEdges,
    ) {
        let mode = tiling_mode(window);
        let edges = requested_edges.allowed_in(mode);
        if mode.needs_whole_workspace() || edges.is_empty() {
            return;
        }
        let Some(geometry_start) = self.space.element_geometry(window) else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };

        self.window_resize = Some(WindowResize {
            window: window.clone(),
            edges,
            pointer_start: start_data.location,
            geometry_start,
            splits_start: self.monitors[monitor_index].active_workspace().splits,
            requested_size: None,
            button_is_released: false,
        });
        self.grab_cursor_icon = Some(edges.cursor_icon());
        set_window_is_resizing(window, true);
        let grab = WindowGrab {
            start_data,
            window: window.clone(),
            kind: WindowGrabKind::Resize,
        };
        pointer.set_grab(self, grab, serial, Focus::Clear);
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
            TilingMode::Mosaic => self.resize_mosaic_window(&window),
            _ => self.move_edge_splits(&window),
        }
    }

    fn resize_mosaic_window(&mut self, window: &Window) {
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let output = &self.monitors[monitor_index].output;
        let Some(monitor_geometry) = self.space.output_geometry(output) else {
            return;
        };
        let area = inset_by_spacing(monitor_geometry);
        let minimum = client_minimum_size(window);
        let maximum = client_maximum_size(window);
        let Some(resize) = self.window_resize.as_mut() else {
            return;
        };

        let start = resize.geometry_start;
        let offset = (pointer_location - resize.pointer_start).to_i32_round::<i32>();
        let (requested_width, room_across) = match resize.edges.horizontal {
            Some(Side::Left) => (
                start.size.w - offset.x,
                start.loc.x + start.size.w - area.loc.x,
            ),
            Some(Side::Right) => (
                start.size.w + offset.x,
                area.loc.x + area.size.w - start.loc.x,
            ),
            None => (start.size.w, start.size.w),
        };
        let (requested_height, room_down) = match resize.edges.vertical {
            Some(Half::Top) => (
                start.size.h - offset.y,
                start.loc.y + start.size.h - area.loc.y,
            ),
            Some(Half::Bottom) => (
                start.size.h + offset.y,
                area.loc.y + area.size.h - start.loc.y,
            ),
            None => (start.size.h, start.size.h),
        };
        let size = Size::from((
            length_within_limits(requested_width, minimum.w, maximum.w, room_across),
            length_within_limits(requested_height, minimum.h, maximum.h, room_down),
        ));
        if resize.requested_size == Some(size) {
            return;
        }
        resize.requested_size = Some(size);

        let location = location_keeping_far_edges_still(start, resize.edges, size);
        request_window_size(window, Rectangle::new(location, size));
        self.keep_resized_window_anchored(window);
        self.redraw_requested = true;
    }

    pub fn keep_resized_window_anchored(&mut self, window: &Window) {
        let Some(resize) = self.window_resize.as_ref() else {
            return;
        };
        if resize.window != *window || tiling_mode(window) != TilingMode::Mosaic {
            return;
        }
        let location = location_keeping_far_edges_still(
            resize.geometry_start,
            resize.edges,
            window.geometry().size,
        );
        self.space.map_element(window.clone(), location, false);
    }

    fn move_edge_splits(&mut self, window: &Window) {
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
        let Some(side) = tiling_mode(window).side() else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let output = &self.monitors[monitor_index].output;
        let Some(monitor_geometry) = self.space.output_geometry(output) else {
            return;
        };
        let Some(resize) = self.window_resize.as_ref() else {
            return;
        };

        let area = inset_by_spacing(monitor_geometry);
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
        if !workspace_fits(workspace, monitor_geometry) {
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
        if tiling_mode(&resize.window) == TilingMode::Mosaic
            && let Some(size) = resize.requested_size
        {
            set_preferred_size(&resize.window, size);
        }
        if let Some(monitor_index) = self.monitor_index_holding(&resize.window) {
            self.retile_monitor(monitor_index);
        }
    }
}
