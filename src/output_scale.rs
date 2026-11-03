use smithay::{
    delegate_fractional_scale, delegate_viewporter,
    desktop::{Window, layer_map_for_output},
    output::Output,
    reexports::wayland_server::{DisplayHandle, protocol::wl_surface::WlSurface},
    wayland::{
        compositor::{SurfaceData, send_surface_state},
        fractional_scale::{
            FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale,
        },
        viewporter::ViewporterState,
    },
};

use crate::state::Desktop;

pub fn advertise_output_scale_protocols(display_handle: &DisplayHandle) {
    FractionalScaleManagerState::new::<Desktop>(display_handle);
    ViewporterState::new::<Desktop>(display_handle);
}

fn tell_surface_its_scale(surface: &WlSurface, states: &SurfaceData, output: &Output) {
    let scale = output.current_scale();
    send_surface_state(
        surface,
        states,
        scale.integer_scale(),
        output.current_transform(),
    );
    with_fractional_scale(states, |fractional_scale| {
        fractional_scale.set_preferred_scale(scale.fractional_scale())
    });
}

pub fn tell_window_its_scale(window: &Window, output: &Output) {
    window.with_surfaces(|surface, states| tell_surface_its_scale(surface, states, output));
}

impl Desktop {
    /// Lets every window and layer surface on a monitor know the scale it is
    /// shown at, so it can draw its buffers at that scale and stay sharp.
    pub fn tell_surfaces_their_scale(&self, monitor_index: usize) {
        let Some(monitor) = self.monitors.get(monitor_index) else {
            return;
        };
        for window in monitor.all_windows() {
            tell_window_its_scale(window, &monitor.output);
        }
        for awaiting in &self.windows_awaiting_first_buffer {
            if awaiting.monitor_index == monitor_index {
                tell_window_its_scale(&awaiting.window, &monitor.output);
            }
        }
        for layer in layer_map_for_output(&monitor.output).layers() {
            layer.with_surfaces(|surface, states| {
                tell_surface_its_scale(surface, states, &monitor.output)
            });
        }
    }
}

impl FractionalScaleHandler for Desktop {
    fn new_fractional_scale(&mut self, _surface: WlSurface) {
        for monitor_index in 0..self.monitors.len() {
            self.tell_surfaces_their_scale(monitor_index);
        }
    }
}

delegate_fractional_scale!(Desktop);
delegate_viewporter!(Desktop);
