use smithay::{
    desktop::LayerSurface,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::shell::wlr_layer::Layer,
};

use crate::{overview::OverviewTransition, state::Desktop};

const APP_GRID_NAMESPACE: &str = "champ-de-mars-app-grid";
const APP_GRID_OPENED_LINE: &str = "app grid opened";
const APP_GRID_CLOSED_LINE: &str = "app grid closed";
pub const SHOW_APP_GRID_LINE: &str = "show app grid";
pub const HIDE_APP_GRID_LINE: &str = "hide app grid";
pub const APP_FOLDER_OPENED_LINE: &str = "app folder opened";
pub const APP_FOLDER_CLOSED_LINE: &str = "app folder closed";
const CLOSE_APP_FOLDER_LINE: &str = "close app folder";
const APP_GRID_SHOWN: f64 = 1.0;
const APP_GRID_HIDDEN: f64 = 0.0;

pub fn is_app_grid(layer: &LayerSurface) -> bool {
    layer.namespace() == APP_GRID_NAMESPACE
}

impl Desktop {
    pub fn app_grid_progress(&self) -> f64 {
        let resting = match self.app_grid_is_open {
            true => APP_GRID_SHOWN,
            false => APP_GRID_HIDDEN,
        };
        self.app_grid_transition
            .as_ref()
            .map_or(resting, OverviewTransition::progress)
    }

    pub fn set_app_grid_open(&mut self, open: bool) {
        if open && !self.overview_is_open {
            self.set_overview_open(true);
        }
        let progress = self.app_grid_progress();
        self.app_grid_is_open = open;
        let target = match open {
            true => APP_GRID_SHOWN,
            false => APP_GRID_HIDDEN,
        };
        self.app_grid_transition = Some(OverviewTransition::towards(progress, target));
        self.forget_overview_window_press();
        self.tell_dash(match open {
            true => APP_GRID_OPENED_LINE,
            false => APP_GRID_CLOSED_LINE,
        });
        self.refresh_pointer_focus();
        self.redraw_requested = true;
    }

    pub fn close_app_folder(&mut self) {
        self.tell_dash(CLOSE_APP_FOLDER_LINE);
    }

    pub fn finish_app_grid_transition(&mut self) {
        let Some(transition) = self.app_grid_transition.as_ref() else {
            return;
        };
        if !transition.is_finished() {
            self.redraw_requested = true;
            return;
        }
        self.app_grid_transition = None;
    }

    pub fn app_grid_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if !self.app_grid_is_open {
            return None;
        }
        let (layer, _) = self.layer_under(location, &[Layer::Overlay])?;
        if !is_app_grid(&layer) {
            return None;
        }
        self.surface_under_layers(location, &[Layer::Overlay])
    }

    pub fn overview_layer_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.app_grid_surface_under(location)
            .or_else(|| self.dash_surface_under(location))
    }
}
