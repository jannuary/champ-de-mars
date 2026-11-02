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

const WINDOW_ORIGIN: (i32, i32) = (0, 0);

fn set_maximized_pending_state(
    toplevel: &ToplevelSurface,
    output_size: Option<Size<i32, Logical>>,
) {
    toplevel.with_pending_state(|pending_state| {
        pending_state.size = output_size;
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
    pub fn output_size(&self) -> Option<Size<i32, Logical>> {
        let output = self.space.outputs().next()?;
        Some(self.space.output_geometry(output)?.size)
    }

    pub fn add_window(&mut self, toplevel: ToplevelSurface) {
        set_maximized_pending_state(&toplevel, self.output_size());
        self.windows_awaiting_first_buffer
            .push(Window::new_wayland_window(toplevel));
    }

    pub fn remove_window(&mut self, toplevel: &ToplevelSurface) {
        self.windows_awaiting_first_buffer
            .retain(|window| window.toplevel() != Some(toplevel));

        let closed_window = self
            .space
            .elements()
            .find(|window| window.toplevel() == Some(toplevel))
            .cloned();
        let Some(closed_window) = closed_window else {
            return;
        };
        self.space.unmap_elem(&closed_window);
        self.redraw_requested = true;

        let topmost_window = self.space.elements().last().cloned();
        self.focus_window(topmost_window.as_ref());
    }

    pub fn reconfigure_windows_for_output_size(&self) {
        let output_size = self.output_size();
        let mapped_windows = self.space.elements();
        let unmapped_windows = self.windows_awaiting_first_buffer.iter();
        for toplevel in mapped_windows
            .chain(unmapped_windows)
            .filter_map(Window::toplevel)
        {
            set_maximized_pending_state(toplevel, output_size);
            toplevel.send_pending_configure();
        }
    }

    pub fn handle_toplevel_commit(&mut self, surface: &WlSurface) {
        let awaiting_index = self
            .windows_awaiting_first_buffer
            .iter()
            .position(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == surface)
            });
        let Some(awaiting_index) = awaiting_index else {
            return;
        };

        if !initial_configure_was_sent(surface) {
            self.windows_awaiting_first_buffer[awaiting_index]
                .toplevel()
                .unwrap()
                .send_configure();
            return;
        }

        let window = &self.windows_awaiting_first_buffer[awaiting_index];
        window.on_commit();
        let has_buffer = !window.bbox().is_empty();
        if !has_buffer {
            return;
        }

        let window = self.windows_awaiting_first_buffer.remove(awaiting_index);
        self.space.map_element(window.clone(), WINDOW_ORIGIN, true);
        self.focus_window(Some(&window));
    }

    pub fn focus_window(&mut self, window: Option<&Window>) {
        let serial = SERIAL_COUNTER.next_serial();
        let keyboard = self.seat.get_keyboard().unwrap();
        let focused_surface = window
            .and_then(Window::toplevel)
            .map(|toplevel| toplevel.wl_surface().clone());
        keyboard.set_focus(self, focused_surface, serial);

        if let Some(window) = window {
            self.space.raise_element(window, true);
        }
        for toplevel in self.space.elements().filter_map(Window::toplevel) {
            toplevel.send_pending_configure();
        }
        self.refresh_pointer_focus();
    }

    pub fn focus_next_window(&mut self) {
        let bottom_window = self.space.elements().next().cloned();
        self.focus_window(bottom_window.as_ref());
    }

    pub fn close_focused_window(&self) {
        if let Some(toplevel) = self.space.elements().last().and_then(Window::toplevel) {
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
