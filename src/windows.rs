use smithay::{
    desktop::{Window, WindowSurfaceType},
    input::pointer::MotionEvent,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, SERIAL_COUNTER, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};

use crate::state::Desktop;

pub struct WindowAwaitingFirstBuffer {
    pub window: Window,
    pub monitor_index: usize,
}

pub fn set_maximized_pending_state(
    toplevel: &ToplevelSurface,
    monitor_size: Option<Size<i32, Logical>>,
) {
    toplevel.with_pending_state(|pending_state| {
        pending_state.size = monitor_size;
        pending_state.states.set(xdg_toplevel::State::Maximized);
    });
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

    pub fn placed_windows(&self) -> impl Iterator<Item = &Window> {
        self.monitors
            .iter()
            .flat_map(|monitor| monitor.all_windows())
    }

    pub fn add_window(&mut self, toplevel: ToplevelSurface) {
        let monitor_index = self.monitor_index_under_pointer();
        set_maximized_pending_state(&toplevel, self.monitor_size(monitor_index));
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
        let Some(closed_window) = closed_window else {
            return;
        };
        self.space.unmap_elem(&closed_window);
        for monitor in &mut self.monitors {
            monitor.forget_window(&closed_window);
        }
        self.redraw_requested = true;

        if self.focused_window.as_ref() != Some(&closed_window) {
            return;
        }
        let topmost_window = self.space.elements().last().cloned();
        self.focus_window(topmost_window.as_ref());
    }

    pub fn reconfigure_windows_for_monitor_sizes(&self) {
        for (monitor_index, monitor) in self.monitors.iter().enumerate() {
            let monitor_size = self.monitor_size(monitor_index);
            let awaiting_windows = self
                .windows_awaiting_first_buffer
                .iter()
                .filter(|awaiting| awaiting.monitor_index == monitor_index)
                .map(|awaiting| &awaiting.window);
            for toplevel in monitor
                .all_windows()
                .chain(awaiting_windows)
                .filter_map(Window::toplevel)
            {
                set_maximized_pending_state(toplevel, monitor_size);
                toplevel.send_pending_configure();
            }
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
        self.place_window_on_monitor(awaiting.window.clone(), awaiting.monitor_index);
        self.focus_window(Some(&awaiting.window));
    }

    pub fn focus_window(&mut self, window: Option<&Window>) {
        let serial = SERIAL_COUNTER.next_serial();
        let keyboard = self.seat.get_keyboard().unwrap();
        let focused_surface = window
            .and_then(Window::toplevel)
            .map(|toplevel| toplevel.wl_surface().clone());
        keyboard.set_focus(self, focused_surface, serial);
        self.focused_window = window.cloned();

        if let Some(window) = window {
            self.space.raise_element(window, true);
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
        let focused_toplevel = self.focused_window.as_ref().and_then(Window::toplevel);
        if let Some(toplevel) = focused_toplevel {
            toplevel.send_close();
        }
    }

    pub fn surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (window, window_location) = self.space.element_under(location)?;
        let location_in_window = location - window_location.to_f64();
        let (surface, surface_location) =
            window.surface_under(location_in_window, WindowSurfaceType::ALL)?;
        Some((surface, (surface_location + window_location).to_f64()))
    }

    fn refresh_pointer_focus(&mut self) {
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
