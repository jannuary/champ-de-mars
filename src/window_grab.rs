use smithay::{
    desktop::Window,
    input::{
        Seat,
        pointer::{
            AxisFrame, ButtonEvent, CursorIcon, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
            GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
            GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
            MotionEvent, PointerGrab, PointerHandle, PointerInnerHandle, RelativeMotionEvent,
        },
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, SERIAL_COUNTER, Serial},
    wayland::seat::WaylandFocus,
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    state::Desktop,
    tiling::{
        Side, TilingMode, drop_zone_for_side, is_dialog, set_tiling_mode, stop_carrying_window,
        tiling_mode,
    },
};

const SCREEN_EDGE_DROP_ZONE: f64 = 32.0;

#[derive(Clone, Copy)]
pub enum WindowGrabKind {
    Move {
        window_start_location: Point<i32, Logical>,
    },
    Resize,
}

pub struct WindowGrab {
    pub start_data: GrabStartData<Desktop>,
    pub window: Window,
    pub kind: WindowGrabKind,
}

impl PointerGrab<Desktop> for WindowGrab {
    fn motion(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        handle.motion(desktop, None, event);
        let WindowGrabKind::Move {
            window_start_location,
        } = self.kind
        else {
            return;
        };
        if desktop.dragged_window.as_ref() != Some(&self.window) {
            return;
        }
        let pointer_offset = event.location - self.start_data.location;
        let dragged_location = window_start_location.to_f64() + pointer_offset;
        desktop
            .space
            .map_element(self.window.clone(), dragged_location.to_i32_round(), true);
        // The pointer's lock is held during grab callbacks, so asking the seat's pointer
        // for its location here would deadlock. The event already has it.
        let edge_zone = desktop
            .space
            .output_under(event.location)
            .next()
            .and_then(|output| desktop.space.output_geometry(output))
            .is_some_and(|geometry| {
                event.location.x - geometry.loc.x as f64 <= SCREEN_EDGE_DROP_ZONE
                    || geometry.loc.x as f64 + geometry.size.w as f64 - event.location.x
                        <= SCREEN_EDGE_DROP_ZONE
            });
        desktop.update_mosaic_drag_preview(&self.window, event.location, edge_zone);
        desktop.redraw_requested = true;
    }

    fn relative_motion(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(desktop, focus, event);
    }

    fn button(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &ButtonEvent,
    ) {
        handle.button(desktop, event);
        if handle.current_pressed().contains(&self.start_data.button) {
            return;
        }
        handle.unset_grab(self, desktop, event.serial, event.time, true);
    }

    fn axis(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        details: AxisFrame,
    ) {
        handle.axis(desktop, details);
    }

    fn frame(&mut self, desktop: &mut Desktop, handle: &mut PointerInnerHandle<'_, Desktop>) {
        handle.frame(desktop);
    }

    fn gesture_swipe_begin(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(desktop, event);
    }

    fn gesture_swipe_update(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(desktop, event);
    }

    fn gesture_swipe_end(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(desktop, event);
    }

    fn gesture_pinch_begin(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(desktop, event);
    }

    fn gesture_pinch_update(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(desktop, event);
    }

    fn gesture_pinch_end(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(desktop, event);
    }

    fn gesture_hold_begin(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(desktop, event);
    }

    fn gesture_hold_end(
        &mut self,
        desktop: &mut Desktop,
        handle: &mut PointerInnerHandle<'_, Desktop>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(desktop, event);
    }

    fn start_data(&self) -> &GrabStartData<Desktop> {
        &self.start_data
    }

    fn unset(&mut self, desktop: &mut Desktop) {
        desktop.grab_cursor_icon = None;
        match self.kind {
            WindowGrabKind::Move { .. } => {
                desktop.window_dropped_by_grab = desktop.dragged_window.take();
            }
            WindowGrabKind::Resize => {
                if let Some(resize) = desktop.window_resize.as_mut() {
                    resize.button_is_released = true;
                }
            }
        }
    }
}

impl Desktop {
    pub fn start_window_move(
        &mut self,
        toplevel: &ToplevelSurface,
        seat: &Seat<Desktop>,
        serial: Serial,
    ) {
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        if !pointer.has_grab(serial) {
            return;
        }
        if let Some(window) = self.window_for_toplevel(toplevel) {
            self.begin_window_move(&window, &pointer, serial);
        }
    }

    pub fn start_x11_window_move(&mut self, window: &Window) {
        let pointer = self.seat.get_pointer().unwrap();
        self.begin_window_move(window, &pointer, SERIAL_COUNTER.next_serial());
    }

    fn begin_window_move(
        &mut self,
        window: &Window,
        pointer: &PointerHandle<Desktop>,
        serial: Serial,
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
        if !grabbed_this_client {
            return;
        }
        self.begin_window_drag(window, start_data, pointer, serial);
    }

    pub fn start_modifier_window_move(
        &mut self,
        window: &Window,
        button: u32,
        location: Point<f64, Logical>,
        serial: Serial,
    ) {
        let start_data = GrabStartData {
            focus: None,
            button,
            location,
        };
        let pointer = self.seat.get_pointer().unwrap();
        self.begin_window_drag(window, start_data, &pointer, serial);
    }

    fn begin_window_drag(
        &mut self,
        window: &Window,
        start_data: GrabStartData<Desktop>,
        pointer: &PointerHandle<Desktop>,
        serial: Serial,
    ) {
        let Some(window_start_location) = self.space.element_location(window) else {
            return;
        };
        self.dragged_window = Some(window.clone());
        self.grab_cursor_icon = Some(CursorIcon::Grabbing);
        let grab = WindowGrab {
            start_data,
            window: window.clone(),
            kind: WindowGrabKind::Move {
                window_start_location,
            },
        };
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    pub fn finish_released_grab(&mut self) {
        self.finish_window_resize();
        if let Some(window) = self.window_dropped_by_grab.take() {
            self.drop_dragged_window(&window);
        }
    }

    fn drop_dragged_window(&mut self, window: &Window) {
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
        let target_index = self.monitor_index_under_pointer();
        let Some(source_index) = self.monitor_index_holding(window) else {
            return;
        };
        let preview_target = self.monitors[source_index]
            .drag_preview
            .as_ref()
            .filter(|preview| preview.dragged_window == *window)
            .map(|preview| preview.swap_with.clone());
        self.clear_mosaic_drag_preview(source_index);
        let was_carried = stop_carrying_window(window);
        let is_floating = tiling_mode(window) == TilingMode::Dialog;
        if is_floating {
            self.remember_dialog_location(window, target_index);
        }
        if source_index != target_index {
            self.transfer_window_between_monitors(window, source_index, target_index);
        } else if was_carried {
            self.monitors[target_index]
                .active_workspace_mut()
                .remove_window(window);
            self.place_window_on_monitor(window.clone(), target_index);
        }
        if tiling_mode(window).needs_whole_workspace() {
            self.return_window_to_mosaic(window);
        }
        if is_floating {
            self.retile_monitor(target_index);
            return;
        }

        let Some(monitor_geometry) = self
            .space
            .output_geometry(&self.monitors[target_index].output)
        else {
            return;
        };
        let monitor_geometry = monitor_geometry.to_f64();
        let distance_from_left = pointer_location.x - monitor_geometry.loc.x;
        let distance_from_right =
            monitor_geometry.loc.x + monitor_geometry.size.w - pointer_location.x;

        let dropped_on_side = if distance_from_left <= SCREEN_EDGE_DROP_ZONE {
            Some(Side::Left)
        } else if distance_from_right <= SCREEN_EDGE_DROP_ZONE {
            Some(Side::Right)
        } else {
            None
        };
        if let Some(side) = dropped_on_side {
            let side_is_taken = !self.windows_on_side(target_index, side, window).is_empty();
            let pointer_height_fraction =
                (pointer_location.y - monitor_geometry.loc.y) / monitor_geometry.size.h;
            let zone = drop_zone_for_side(side, side_is_taken, pointer_height_fraction);
            self.tile_window_to_zone(window, zone);
            return;
        }

        let window_under_drop = if source_index == target_index {
            preview_target
                .unwrap_or_else(|| self.mosaic_window_under(pointer_location, window, target_index))
        } else {
            self.mosaic_window_under(pointer_location, window, target_index)
        };
        let cancelled_from = match window_under_drop {
            Some(window_under_drop) => {
                self.swap_places(target_index, window, &window_under_drop);
                None
            }
            None => {
                let dropped_at = self.space.element_location(window);
                set_tiling_mode(window, TilingMode::Mosaic);
                dropped_at
            }
        };
        self.retile_monitor(target_index);
        if let Some(dropped_at) = cancelled_from {
            self.glide_window_from(target_index, window, dropped_at);
        }
    }

    fn mosaic_window_under(
        &self,
        location: Point<f64, Logical>,
        dragged_window: &Window,
        monitor_index: usize,
    ) -> Option<Window> {
        self.monitors[monitor_index]
            .active_workspace()
            .mosaic_order
            .iter()
            .filter(|candidate| *candidate != dragged_window && !is_dialog(candidate))
            .find(|candidate| {
                self.space
                    .element_geometry(candidate)
                    .is_some_and(|geometry| geometry.to_f64().contains(location))
            })
            .cloned()
    }
}
