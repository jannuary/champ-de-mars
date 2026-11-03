use smithay::{
    desktop::{Window, WindowSurfaceType},
    input::pointer::MotionEvent,
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Physical, Point, SERIAL_COUNTER, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};

use crate::{
    focus::KeyboardFocusTarget,
    state::Desktop,
    tiling::{
        TilingMode, mark_recently_used, miniature_region, remember_preferred_size, set_tiling_mode,
    },
};

pub struct WindowAwaitingFirstBuffer {
    pub window: Window,
    pub monitor_index: usize,
}

fn toplevel_is_dialog(toplevel: &ToplevelSurface) -> bool {
    toplevel.parent().is_some()
        || with_states(toplevel.wl_surface(), |surface_states| {
            surface_states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .is_some_and(|toplevel_data| toplevel_data.lock().unwrap().modal)
        })
}

fn initial_configure_was_sent(surface: &WlSurface) -> bool {
    with_states(surface, |surface_states| {
        surface_states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .is_some_and(|toplevel_data| toplevel_data.lock().unwrap().initial_configure_sent)
    })
}

impl Desktop {
    pub fn monitor_size(&self, monitor_index: usize) -> Option<Size<i32, Logical>> {
        let monitor = self.monitors.get(monitor_index)?;
        Some(self.space.output_geometry(&monitor.output)?.size)
    }

    pub fn output_size(&self, output: &Output) -> Option<Size<i32, Physical>> {
        let geometry = self.space.output_geometry(output)?;
        Some((geometry.size.w, geometry.size.h).into())
    }

    pub fn placed_windows(&self) -> impl Iterator<Item = &Window> {
        self.monitors
            .iter()
            .flat_map(|monitor| monitor.all_windows())
    }

    pub fn add_window(&mut self, toplevel: ToplevelSurface) {
        let monitor_index = self.monitor_index_under_pointer();
        self.windows_awaiting_first_buffer
            .push(WindowAwaitingFirstBuffer {
                window: Window::new_wayland_window(toplevel),
                monitor_index,
            });
    }

    pub fn remove_window(&mut self, toplevel: &ToplevelSurface) {
        self.windows_awaiting_first_buffer
            .retain(|awaiting| awaiting.window.toplevel() != Some(toplevel));

        let closed_window = self
            .placed_windows()
            .find(|window| window.toplevel() == Some(toplevel))
            .cloned();
        if let Some(closed_window) = closed_window {
            self.remove_placed_window(&closed_window);
        }
    }

    pub fn remove_placed_window(&mut self, closed_window: &Window) {
        let closed_window = closed_window.clone();
        self.space.unmap_elem(&closed_window);
        if self.dragged_window.as_ref() == Some(&closed_window) {
            self.dragged_window = None;
        }
        if self
            .window_resize
            .as_ref()
            .is_some_and(|resize| resize.window == closed_window)
        {
            self.window_resize = None;
        }
        let owning_monitor_index = self.monitor_index_holding(&closed_window);
        if let Some(monitor_index) = owning_monitor_index {
            self.clear_mosaic_drag_preview(monitor_index);
        }
        for monitor in &mut self.monitors {
            monitor.forget_window(&closed_window);
        }
        if let Some(owning_monitor_index) = owning_monitor_index {
            self.retile_monitor(owning_monitor_index);
        }

        if self.focused_window.as_ref() != Some(&closed_window) {
            return;
        }
        let topmost_window = self.topmost_placed_window();
        self.focus_window(topmost_window.as_ref());
    }

    pub fn topmost_placed_window(&self) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|window| self.monitor_index_holding(window).is_some())
            .cloned()
    }

    pub fn retile_every_monitor(&mut self) {
        for monitor_index in 0..self.monitors.len() {
            self.retile_monitor(monitor_index);
        }
    }

    pub fn handle_toplevel_commit(&mut self, surface: &WlSurface) {
        let awaiting_index = self
            .windows_awaiting_first_buffer
            .iter()
            .position(|awaiting| {
                awaiting
                    .window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == surface)
            });
        let Some(awaiting_index) = awaiting_index else {
            return;
        };

        if !initial_configure_was_sent(surface) {
            self.windows_awaiting_first_buffer[awaiting_index]
                .window
                .toplevel()
                .unwrap()
                .send_configure();
            return;
        }

        let window = &self.windows_awaiting_first_buffer[awaiting_index].window;
        window.on_commit();
        let has_buffer = !window.bbox().is_empty();
        if !has_buffer {
            return;
        }

        let awaiting = self.windows_awaiting_first_buffer.remove(awaiting_index);
        if awaiting.window.toplevel().is_some_and(toplevel_is_dialog) {
            set_tiling_mode(&awaiting.window, TilingMode::Dialog);
            if let Some(parent) = awaiting
                .window
                .toplevel()
                .and_then(|toplevel| toplevel.parent())
            {
                self.center_dialog_over_parent(&awaiting.window, &parent, awaiting.monitor_index);
            }
        }
        remember_preferred_size(&awaiting.window);
        mark_recently_used(&awaiting.window);
        self.place_window_on_monitor(awaiting.window.clone(), awaiting.monitor_index);
        self.focus_window(Some(&awaiting.window));
    }

    pub fn focus_window(&mut self, window: Option<&Window>) {
        let serial = SERIAL_COUNTER.next_serial();
        let keyboard = self.seat.get_keyboard().unwrap();
        let focus_target = match self.layer_wanting_keyboard_exclusively() {
            Some(layer) => Some(KeyboardFocusTarget::Surface(layer.wl_surface().clone())),
            None => window.map(KeyboardFocusTarget::for_window),
        };
        keyboard.set_focus(self, focus_target, serial);
        self.focused_window = window.cloned();

        if let Some(window) = window {
            mark_recently_used(window);
            let restoring_miniature = miniature_region(window).is_some();
            if restoring_miniature && let Some(monitor_index) = self.monitor_index_holding(window) {
                self.retile_monitor(monitor_index);
            }
            self.space.raise_element(window, true);
            if let (Some(xwm), Some(surface)) = (self.xwm.as_mut(), window.x11_surface())
                && let Err(raise_error) = xwm.raise_window(surface)
            {
                tracing::warn!("failed to raise an X11 window: {raise_error}");
            }
            self.move_window_to_top_of_its_workspace(window);
        }
        for toplevel in self.space.elements().filter_map(Window::toplevel) {
            toplevel.send_pending_configure();
        }
        self.refresh_pointer_focus();
    }

    fn move_window_to_top_of_its_workspace(&mut self, window: &Window) {
        for workspace in self
            .monitors
            .iter_mut()
            .flat_map(|monitor| &mut monitor.workspaces)
        {
            let windows = &mut workspace.windows_bottom_to_top;
            if let Some(position) = windows.iter().position(|held| held == window) {
                let raised_window = windows.remove(position);
                windows.push(raised_window);
            }
        }
    }

    pub fn focus_next_window(&mut self) {
        let monitor = &self.monitors[self.monitor_index_under_pointer()];
        let bottom_window = monitor.active_workspace().windows_bottom_to_top.first();
        let bottom_window = bottom_window.cloned();
        self.focus_window(bottom_window.as_ref());
    }

    pub fn close_focused_window(&self) {
        let Some(window) = self.focused_window.as_ref() else {
            return;
        };
        if let Some(toplevel) = window.toplevel() {
            toplevel.send_close();
        }
        if let Some(surface) = window.x11_surface()
            && let Err(close_error) = surface.close()
        {
            tracing::warn!("failed to close an X11 window: {close_error}");
        }
    }

    pub fn surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.surface_under_layers_above_windows(location)
            .or_else(|| self.window_surface_under(location))
            .or_else(|| self.surface_under_layers_below_windows(location))
    }

    fn window_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (window, window_location) = self.space.element_under(location)?;
        let location_in_window = location - window_location.to_f64();
        let (surface, surface_location) =
            window.surface_under(location_in_window, WindowSurfaceType::ALL)?;
        Some((surface, (surface_location + window_location).to_f64()))
    }

    pub fn refresh_pointer_focus(&mut self) {
        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: self.start_time.elapsed().as_millis() as u32,
        };
        pointer.motion(self, self.surface_under(location), &motion_event);
        pointer.frame(self);
    }
}
