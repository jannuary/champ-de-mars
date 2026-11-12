use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    delegate_layer_shell,
    desktop::{
        LayerSurface, PopupKind, WindowSurfaceType, find_popup_root_surface,
        get_popup_toplevel_coords, layer_map_for_output,
    },
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::with_states,
        shell::{
            wlr_layer::{
                KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData,
                WlrLayerShellHandler, WlrLayerShellState,
            },
            xdg::PopupSurface,
        },
    },
};

use crate::{focus::KeyboardFocusTarget, state::Desktop};

const LAYERS_ABOVE_WINDOWS: [Layer; 2] = [Layer::Overlay, Layer::Top];
const LAYERS_BELOW_WINDOWS: [Layer; 2] = [Layer::Bottom, Layer::Background];

fn wants_keyboard_exclusively(layer: &LayerSurface) -> bool {
    LAYERS_ABOVE_WINDOWS.contains(&layer.layer())
        && layer.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
}

fn initial_configure_was_sent(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        states
            .data_map
            .get::<LayerSurfaceData>()
            .is_some_and(|data| data.lock().unwrap().initial_configure_sent)
    })
}

impl WlrLayerShellHandler for Desktop {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        wl_output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let requested_output = wl_output.as_ref().and_then(Output::from_resource);
        let output = requested_output.unwrap_or_else(|| {
            self.monitors[self.monitor_index_under_pointer()]
                .output
                .clone()
        });
        let mapped =
            layer_map_for_output(&output).map_layer(&LayerSurface::new(surface, namespace));
        if let Err(map_error) = mapped {
            tracing::warn!("failed to place a layer surface: {map_error}");
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.keep_layer_popup_inside_output(&popup);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let Some(output) = self.output_holding_layer(surface.wl_surface()) else {
            return;
        };
        {
            let mut layer_map = layer_map_for_output(&output);
            let layer = layer_map
                .layers()
                .find(|layer| layer.layer_surface() == &surface)
                .cloned();
            if let Some(layer) = layer {
                layer_map.unmap_layer(&layer);
            }
        }
        self.layers_changed_on(&output);
        if self.keyboard_focus_is_on(surface.wl_surface()) {
            self.focus_window_after_focused_surface_left(self.focused_window.clone().as_ref());
        }
    }
}

delegate_layer_shell!(Desktop);

impl Desktop {
    pub fn usable_area(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let geometry = self.space.output_geometry(output)?;
        let zone = layer_map_for_output(output).non_exclusive_zone();
        if zone.size.w <= 0 || zone.size.h <= 0 {
            return Some(geometry);
        }
        Some(Rectangle::new(geometry.loc + zone.loc, zone.size))
    }

    pub fn arrange_layers(&mut self) {
        let outputs: Vec<Output> = self
            .monitors
            .iter()
            .map(|monitor| monitor.output.clone())
            .collect();
        for output in outputs {
            layer_map_for_output(&output).arrange();
            self.layers_changed_on(&output);
        }
    }

    fn output_holding_layer(&self, surface: &WlSurface) -> Option<Output> {
        self.monitors
            .iter()
            .map(|monitor| &monitor.output)
            .find(|output| {
                layer_map_for_output(output)
                    .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .cloned()
    }

    fn layers_changed_on(&mut self, output: &Output) {
        let Some(monitor_index) = self
            .monitors
            .iter()
            .position(|monitor| monitor.output == *output)
        else {
            return;
        };
        let usable_area = self.usable_area(output);
        if self.monitors[monitor_index].usable_area != usable_area {
            self.monitors[monitor_index].usable_area = usable_area;
            self.retile_monitor(monitor_index);
        }
        self.tell_surfaces_their_scale(monitor_index);
        self.redraw_requested = true;
    }

    pub fn handle_layer_commit(&mut self, surface: &WlSurface) -> bool {
        let Some(output) = self.output_holding_layer(surface) else {
            return false;
        };
        let layer = {
            let mut layer_map = layer_map_for_output(&output);
            layer_map.arrange();
            let layer = layer_map
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .cloned();
            if let Some(layer) = &layer
                && !initial_configure_was_sent(surface)
            {
                layer.layer_surface().send_configure();
            }
            layer
        };
        self.layers_changed_on(&output);

        let Some(layer) = layer else {
            return true;
        };
        let is_shown =
            with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false);
        if is_shown && wants_keyboard_exclusively(&layer) {
            if !self.keyboard_focus_is_on(surface) {
                self.focus_layer(&layer);
            }
        } else if self.keyboard_focus_is_on(surface) && !layer.can_receive_keyboard_focus() {
            self.focus_window(self.focused_window.clone().as_ref());
        }
        true
    }

    fn keyboard_focus_is_on(&self, surface: &WlSurface) -> bool {
        let focus = self.seat.get_keyboard().unwrap().current_focus();
        matches!(focus, Some(KeyboardFocusTarget::Surface(focused)) if focused == *surface)
    }

    pub fn focus_layer(&mut self, layer: &LayerSurface) {
        if self.session_is_locked() {
            return;
        }
        let keyboard = self.seat.get_keyboard().unwrap();
        let target = KeyboardFocusTarget::Surface(layer.wl_surface().clone());
        if keyboard.current_focus().as_ref() != Some(&target) {
            self.activation.focus_generation = self.activation.focus_generation.wrapping_add(1);
        }
        keyboard.set_focus(self, Some(target), SERIAL_COUNTER.next_serial());
    }

    pub fn layer_wanting_keyboard_exclusively(&self) -> Option<LayerSurface> {
        self.monitors.iter().find_map(|monitor| {
            let layer_map = layer_map_for_output(&monitor.output);
            layer_map
                .layers()
                .rev()
                .find(|layer| wants_keyboard_exclusively(layer))
                .cloned()
        })
    }

    fn top_layer_is_hidden(&self, monitor_index: usize) -> bool {
        self.monitors[monitor_index]
            .active_workspace()
            .is_fullscreen()
    }

    pub fn layer_under(
        &self,
        location: Point<f64, Logical>,
        layers: &[Layer],
    ) -> Option<(LayerSurface, Point<f64, Logical>)> {
        let monitor_index = self.monitor_index_at(location)?;
        let output = &self.monitors[monitor_index].output;
        let output_origin = self.space.output_geometry(output)?.loc.to_f64();
        let layer_map = layer_map_for_output(output);
        layers
            .iter()
            .filter(|layer| **layer != Layer::Top || !self.top_layer_is_hidden(monitor_index))
            .find_map(|layer| {
                let mut shown_layers = layer_map
                    .layers_on(*layer)
                    .rev()
                    .filter(|candidate| self.overview_is_open || !crate::dash::is_dash(candidate))
                    .filter(|candidate| {
                        self.app_grid_is_open || !crate::app_grid::is_app_grid(candidate)
                    });
                shown_layers.find_map(|candidate| {
                    let candidate_origin =
                        layer_map.layer_geometry(candidate)?.loc.to_f64() + output_origin;
                    candidate.surface_under(location - candidate_origin, WindowSurfaceType::ALL)?;
                    Some((candidate.clone(), candidate_origin))
                })
            })
    }

    pub fn surface_under_layers(
        &self,
        location: Point<f64, Logical>,
        layers: &[Layer],
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (layer, layer_location) = self.layer_under(location, layers)?;
        let (surface, surface_location) =
            layer.surface_under(location - layer_location, WindowSurfaceType::ALL)?;
        Some((surface, surface_location.to_f64() + layer_location))
    }

    pub fn surface_under_layers_above_windows(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.surface_under_layers(location, &LAYERS_ABOVE_WINDOWS)
    }

    pub fn surface_under_layers_below_windows(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.surface_under_layers(location, &LAYERS_BELOW_WINDOWS)
    }

    pub fn focus_layer_under_pointer(&mut self) -> bool {
        let location = self.seat.get_pointer().unwrap().current_location();
        let Some((layer, _)) = self.layer_under(location, &LAYERS_ABOVE_WINDOWS) else {
            return false;
        };
        if layer.can_receive_keyboard_focus() {
            self.focus_layer(&layer);
        }
        true
    }

    fn keep_layer_popup_inside_output(&self, popup: &PopupSurface) {
        let popup_kind = PopupKind::Xdg(popup.clone());
        let Ok(root_surface) = find_popup_root_surface(&popup_kind) else {
            return;
        };
        let Some(output) = self.output_holding_layer(&root_surface) else {
            return;
        };
        let Some(output_geometry) = self.space.output_geometry(&output) else {
            return;
        };
        let layer_location = {
            let layer_map = layer_map_for_output(&output);
            let Some(layer) =
                layer_map.layer_for_surface(&root_surface, WindowSurfaceType::TOPLEVEL)
            else {
                return;
            };
            let Some(layer_geometry) = layer_map.layer_geometry(layer) else {
                return;
            };
            layer_geometry.loc
        };
        let output_relative_to_popup_parent = Rectangle::new(
            Point::default() - layer_location - get_popup_toplevel_coords(&popup_kind),
            output_geometry.size,
        );
        popup.with_pending_state(|pending_state| {
            pending_state.geometry = pending_state
                .positioner
                .get_unconstrained_geometry(output_relative_to_popup_parent);
        });
    }
}

pub fn layers_on_output_front_to_back(
    output: &Output,
    layers: &[Layer],
) -> Vec<(LayerSurface, Rectangle<i32, Logical>)> {
    let layer_map = layer_map_for_output(output);
    layers
        .iter()
        .flat_map(|layer| layer_map.layers_on(*layer).rev())
        .filter_map(|layer| Some((layer.clone(), layer_map.layer_geometry(layer)?)))
        .collect()
}

pub fn layers_above_windows(
    output: &Output,
    top_layer_shown: bool,
) -> Vec<(LayerSurface, Rectangle<i32, Logical>)> {
    match top_layer_shown {
        true => layers_on_output_front_to_back(output, &LAYERS_ABOVE_WINDOWS),
        false => layers_on_output_front_to_back(output, &[Layer::Overlay]),
    }
}

pub fn layers_below_windows(output: &Output) -> Vec<(LayerSurface, Rectangle<i32, Logical>)> {
    layers_on_output_front_to_back(output, &LAYERS_BELOW_WINDOWS)
}
