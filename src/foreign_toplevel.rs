use smithay::{
    desktop::Window,
    output::Output,
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId,
        },
    },
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use crate::{
    overview::application_id,
    state::{Desktop, client_is_outside_any_sandbox},
    tiling::{TilingMode, is_dialog, tiling_mode},
};

const MANAGER_VERSION: u32 = 3;
const FULLSCREEN_STATE_VERSION: u32 = 2;

#[derive(Default)]
pub struct ForeignToplevelState {
    managers: Vec<ManagerInstance>,
}

struct ManagerInstance {
    handle: ZwlrForeignToplevelManagerV1,
    windows: Vec<WindowInstance>,
}

struct WindowInstance {
    handle: ZwlrForeignToplevelHandleV1,
    snapshot: WindowSnapshot,
}

#[derive(Clone, PartialEq)]
struct WindowSnapshot {
    window: Window,
    title: String,
    application_id: String,
    output: Output,
    states: Vec<zwlr_foreign_toplevel_handle_v1::State>,
}

pub fn advertise_foreign_toplevel_protocol(display_handle: &DisplayHandle) {
    display_handle.create_global::<Desktop, ZwlrForeignToplevelManagerV1, _>(MANAGER_VERSION, ());
}

fn title(window: &Window) -> String {
    if let Some(toplevel) = window.toplevel() {
        return with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok()?.title.clone())
                .unwrap_or_default()
        });
    }
    window
        .x11_surface()
        .map(|surface| surface.title())
        .unwrap_or_default()
}

fn snapshots(desktop: &Desktop) -> Vec<WindowSnapshot> {
    desktop
        .monitors
        .iter()
        .flat_map(|monitor| {
            monitor
                .all_windows()
                .filter(|window| !is_dialog(window))
                .map(|window| {
                    let mut states = Vec::new();
                    let flags = [
                        (
                            zwlr_foreign_toplevel_handle_v1::State::Activated,
                            desktop.focused_window.as_ref() == Some(window),
                        ),
                        (
                            zwlr_foreign_toplevel_handle_v1::State::Maximized,
                            tiling_mode(window) == TilingMode::Maximized,
                        ),
                        (
                            zwlr_foreign_toplevel_handle_v1::State::Fullscreen,
                            tiling_mode(window) == TilingMode::Fullscreen,
                        ),
                    ];
                    for (flag, enabled) in flags {
                        if enabled {
                            states.push(flag);
                        }
                    }
                    WindowSnapshot {
                        window: window.clone(),
                        title: title(window),
                        application_id: application_id(window).unwrap_or_default(),
                        output: monitor.output.clone(),
                        states,
                    }
                })
        })
        .collect()
}

pub fn listed_windows(desktop: &Desktop) -> Vec<(Window, String, String)> {
    snapshots(desktop)
        .into_iter()
        .map(|snapshot| (snapshot.window, snapshot.title, snapshot.application_id))
        .collect()
}

fn send_snapshot(instance: &WindowInstance, client: &Client, output_changed: bool) {
    instance.handle.title(instance.snapshot.title.clone());
    instance
        .handle
        .app_id(instance.snapshot.application_id.clone());
    if output_changed {
        for output in instance.snapshot.output.client_outputs(client) {
            instance.handle.output_enter(&output);
        }
    }
    let states = instance
        .snapshot
        .states
        .iter()
        .filter(|state| {
            **state != zwlr_foreign_toplevel_handle_v1::State::Fullscreen
                || instance.handle.version() >= FULLSCREEN_STATE_VERSION
        })
        .flat_map(|state| (*state as u32).to_ne_bytes())
        .collect();
    instance.handle.state(states);
    if instance.handle.version() >= MANAGER_VERSION {
        instance.handle.parent(None);
    }
    instance.handle.done();
}

pub fn sync_foreign_toplevel_protocol(desktop: &mut Desktop) {
    crate::foreign_toplevel_list::sync_foreign_toplevel_list(desktop);
    if desktop.foreign_toplevel.managers.is_empty() {
        return;
    }
    let snapshots = snapshots(desktop);
    for manager in &mut desktop.foreign_toplevel.managers {
        let Some(client) = manager.handle.client() else {
            continue;
        };
        manager.windows.retain(|instance| {
            let exists = snapshots
                .iter()
                .any(|snapshot| snapshot.window == instance.snapshot.window);
            if !exists {
                instance.handle.closed();
            }
            exists && instance.handle.is_alive()
        });
        for snapshot in &snapshots {
            if let Some(instance) = manager
                .windows
                .iter_mut()
                .find(|instance| instance.snapshot.window == snapshot.window)
            {
                if instance.snapshot == *snapshot {
                    continue;
                }
                let output_changed = instance.snapshot.output != snapshot.output;
                if output_changed {
                    for output in instance.snapshot.output.client_outputs(&client) {
                        instance.handle.output_leave(&output);
                    }
                }
                instance.snapshot = snapshot.clone();
                send_snapshot(instance, &client, output_changed);
                continue;
            }
            let Ok(handle) = client.create_resource::<ZwlrForeignToplevelHandleV1, _, Desktop>(
                &desktop.display_handle,
                manager.handle.version(),
                snapshot.window.clone(),
            ) else {
                continue;
            };
            manager.handle.toplevel(&handle);
            let instance = WindowInstance {
                handle,
                snapshot: snapshot.clone(),
            };
            send_snapshot(&instance, &client, true);
            manager.windows.push(instance);
        }
    }
}

impl Desktop {
    pub fn activate_window(&mut self, window: &Window) {
        let workspace = self
            .monitors
            .iter()
            .enumerate()
            .find_map(|(monitor_index, monitor)| {
                monitor
                    .workspaces
                    .iter()
                    .position(|workspace| workspace.holds_window(window))
                    .map(|workspace_index| (monitor_index, workspace_index))
            });
        let Some((monitor_index, workspace_index)) = workspace else {
            return;
        };
        self.show_workspace(monitor_index, workspace_index);
        self.set_overview_open(false);
        self.focus_window(Some(window));
    }
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, ()> for Desktop {
    fn bind(
        desktop: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let handle = data_init.init(resource, ());
        desktop.foreign_toplevel.managers.push(ManagerInstance {
            handle,
            windows: Vec::new(),
        });
        sync_foreign_toplevel_protocol(desktop);
    }

    fn can_view(client: Client, _: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Self,
        _: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            desktop
                .foreign_toplevel
                .managers
                .retain(|instance| instance.handle != *manager);
            manager.finished();
        }
    }

    fn destroyed(desktop: &mut Self, _: ClientId, manager: &ZwlrForeignToplevelManagerV1, _: &()) {
        desktop
            .foreign_toplevel
            .managers
            .retain(|instance| instance.handle != *manager);
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, Window> for Desktop {
    fn request(
        desktop: &mut Self,
        client: &Client,
        handle: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        window: &Window,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if desktop.session_is_locked()
            || !desktop
                .placed_windows()
                .any(|candidate| candidate == window)
        {
            return;
        }
        use zwlr_foreign_toplevel_handle_v1::Request;
        let changes_windows = matches!(
            request,
            Request::Activate { .. }
                | Request::Close
                | Request::SetMaximized
                | Request::UnsetMaximized
                | Request::SetFullscreen { .. }
                | Request::UnsetFullscreen
        );
        if changes_windows && !desktop.authorize_management_activation(client) {
            return;
        }
        match request {
            Request::Activate { .. } => desktop.activate_window(window),
            Request::Close => {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_close();
                }
                if let Some(surface) = window.x11_surface()
                    && let Err(error) = surface.close()
                {
                    tracing::warn!("failed to close a foreign window: {error}");
                }
            }
            Request::SetMaximized => {
                desktop.give_window_whole_workspace(window, TilingMode::Maximized)
            }
            Request::SetFullscreen { .. } => {
                desktop.give_window_whole_workspace(window, TilingMode::Fullscreen)
            }
            Request::UnsetMaximized if tiling_mode(window) == TilingMode::Maximized => {
                desktop.return_window_to_mosaic(window)
            }
            Request::UnsetFullscreen if tiling_mode(window) == TilingMode::Fullscreen => {
                desktop.return_window_to_mosaic(window)
            }
            Request::SetRectangle { width, height, .. } if width < 0 || height < 0 => {
                handle.post_error(
                    zwlr_foreign_toplevel_handle_v1::Error::InvalidRectangle,
                    "foreign window rectangle dimensions must not be negative",
                );
            }
            _ => {}
        }
    }
}
