use std::{
    ffi::OsStr,
    process::{Child, Command},
};

use smithay::{
    desktop::{LayerSurface, WindowSurfaceType, layer_map_for_output},
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point},
};

use crate::state::Desktop;

pub const DOCK_NAMESPACE: &str = "champ-de-mars-overview-dock";
const DOCK_LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/panel/run-dock.sh");

#[derive(Default)]
pub struct OverviewDock {
    process: Option<Child>,
}

impl OverviewDock {
    pub fn start(&mut self, socket_name: &OsStr) {
        if let Some(process) = self.process.as_mut()
            && matches!(process.try_wait(), Ok(None))
        {
            return;
        }
        match Command::new("sh")
            .arg(DOCK_LAUNCHER)
            .env("WAYLAND_DISPLAY", socket_name)
            .env("GDK_BACKEND", "wayland")
            .env_remove("DISPLAY")
            .spawn()
        {
            Ok(process) => self.process = Some(process),
            Err(error) => tracing::warn!("failed to start the overview dock: {error}"),
        }
    }

    pub fn owns_surface(&self, desktop: &Desktop, surface: &WlSurface) -> bool {
        let Some(process) = &self.process else {
            return false;
        };
        surface
            .client()
            .and_then(|client| client.get_credentials(&desktop.display_handle).ok())
            .is_some_and(|credentials| credentials.pid as u32 == process.id())
    }
}

impl Drop for OverviewDock {
    fn drop(&mut self) {
        if let Some(process) = self.process.as_mut() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

pub fn is_overview_dock(layer: &LayerSurface) -> bool {
    layer.namespace() == DOCK_NAMESPACE
}

impl Desktop {
    pub fn overview_dock_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if !self.overview_is_open || self.session_is_locked() {
            return None;
        }
        let monitor_index = self.monitor_index_at(location)?;
        let output = &self.monitors[monitor_index].output;
        let output_origin = self.space.output_geometry(output)?.loc;
        let layer_map = layer_map_for_output(output);
        layer_map
            .layers()
            .rev()
            .filter(|layer| is_overview_dock(layer))
            .find_map(|layer| {
                let origin = layer_map.layer_geometry(layer)?.loc + output_origin;
                let (surface, surface_origin) =
                    layer.surface_under(location - origin.to_f64(), WindowSurfaceType::ALL)?;
                Some((surface, (origin + surface_origin).to_f64()))
            })
    }
}
