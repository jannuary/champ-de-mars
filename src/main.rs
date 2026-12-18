mod activation;
mod app_grid;
mod capture_overlay;
mod closing;
mod crash_recovery;
mod cursor;
mod custom_shortcuts;
mod dash;
mod dbus_idle_inhibit;
mod explicit_sync;
mod focus;
mod foreground;
mod foreign_toplevel;
mod foreign_toplevel_list;
mod frame_stats;
mod gamma_control;
mod gnome_display_settings;
mod graphical_session;
mod gsettings;
mod idle;
mod image_copy_capture;
mod input;
mod input_settings;
mod keymap;
mod layer_shell;
mod logging;
mod logind;
mod monitor_config;
mod mosaic;
mod nested;
mod output_management;
mod output_scale;
mod overview;
mod overview_drag;
mod panel;
mod panel_requests;
mod pointer_constraints;
mod pointer_highlight;
mod presentation;
mod protocols;
mod render;
mod replay;
mod resize;
mod restart;
mod rounded;
mod screencopy;
mod screenshot;
mod service_channel;
mod session;
mod session_lock;
mod state;
mod supervisor;
mod surface_protocols;
mod switcher;
mod tiling;
mod touch_and_tablet;
mod virtual_pointer;
mod wallpaper;
mod window_grab;
mod windows;
mod workspace_protocol;
mod workspaces;
mod xwayland;

use std::{error::Error, path::PathBuf, process::ExitCode};

use smithay::reexports::{
    calloop::{
        EventLoop, LoopHandle,
        timer::{TimeoutAction, Timer},
    },
    wayland_server::Display,
};

use crate::{
    input::CompositorModifier,
    state::{Desktop, PendingStartup},
    supervisor::{OPEN_APPS_FILE_FLAG, STARTUP_COMMAND_SEPARATOR},
};

const USAGE: &str = "usage: champ-de-mars [--window [--monitors count] [--scale factor] | --session] [-- command [arguments...]]";
const SINGLE_MONITOR: usize = 1;
const UNSCALED: f64 = 1.0;
const SMALLEST_SCALE: f64 = 0.5;
const LARGEST_SCALE: f64 = 4.0;
const WINDOW_LOG_NAME: &str = "window";
const SESSION_LOG_NAME: &str = "session";
const MOST_PANICS_IN_A_ROW: u32 = 3;

enum BackendKind {
    Window { monitor_count: usize, scale: f64 },
    Session,
}

struct LaunchOptions {
    backend_kind: BackendKind,
    startup_command: Vec<String>,
    open_apps_file: Option<PathBuf>,
}

fn runs_inside_another_desktop() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

fn parse_launch_options(arguments: Vec<String>) -> Result<LaunchOptions, String> {
    let separator_index = arguments
        .iter()
        .position(|argument| argument == STARTUP_COMMAND_SEPARATOR);
    let (flags, startup_command) = match separator_index {
        Some(index) => (&arguments[..index], arguments[index + 1..].to_vec()),
        None => (&arguments[..], Vec::new()),
    };

    let mut wants_window = None;
    let mut monitor_count = SINGLE_MONITOR;
    let mut scale = UNSCALED;
    let mut open_apps_file = None;
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--window" => wants_window = Some(true),
            "--session" => wants_window = Some(false),
            "--monitors" => {
                monitor_count = parse_monitor_count(flags.next().ok_or(USAGE)?)?;
                wants_window.get_or_insert(true);
            }
            "--scale" => {
                scale = parse_scale(flags.next().ok_or(USAGE)?)?;
                wants_window.get_or_insert(true);
            }
            OPEN_APPS_FILE_FLAG => {
                open_apps_file = Some(PathBuf::from(flags.next().ok_or(USAGE)?));
            }
            _ => return Err(USAGE.to_string()),
        }
    }
    let shows_window = wants_window.unwrap_or_else(runs_inside_another_desktop);
    let uses_window_options = monitor_count != SINGLE_MONITOR || scale != UNSCALED;
    let backend_kind = match shows_window {
        true => BackendKind::Window {
            monitor_count,
            scale,
        },
        false if uses_window_options => return Err(USAGE.to_string()),
        false => BackendKind::Session,
    };

    Ok(LaunchOptions {
        backend_kind,
        startup_command,
        open_apps_file,
    })
}

fn parse_scale(factor: &str) -> Result<f64, String> {
    factor
        .parse()
        .ok()
        .filter(|scale| (SMALLEST_SCALE..=LARGEST_SCALE).contains(scale))
        .ok_or_else(|| USAGE.to_string())
}

fn parse_monitor_count(count: &str) -> Result<usize, String> {
    count
        .parse()
        .ok()
        .filter(|monitor_count| *monitor_count >= SINGLE_MONITOR)
        .ok_or_else(|| USAGE.to_string())
}

fn run_compositor(launch_options: LaunchOptions) -> Result<(), Box<dyn Error>> {
    let compositor_modifier = match launch_options.backend_kind {
        BackendKind::Window { .. } => CompositorModifier::Alt,
        BackendKind::Session => CompositorModifier::Super,
    };

    let mut event_loop: EventLoop<'static, Desktop> = EventLoop::try_new()?;
    let display: Display<Desktop> = Display::new()?;
    let mut desktop = Desktop::new(display, &event_loop, compositor_modifier)?;
    let loop_handle = event_loop.handle();

    let mut backend = match launch_options.backend_kind {
        BackendKind::Window {
            monitor_count,
            scale,
        } => RunningBackend::Window(nested::start(
            &loop_handle,
            &mut desktop,
            monitor_count,
            scale,
        )?),
        BackendKind::Session => {
            RunningBackend::Session(session::start(&loop_handle, &mut desktop)?)
        }
    };

    tracing::info!("listening on WAYLAND_DISPLAY={:?}", desktop.socket_name);
    desktop.pending_startup = Some(PendingStartup {
        command: launch_options.startup_command,
        open_apps_file: launch_options.open_apps_file.clone(),
        starts_graphical_session: matches!(launch_options.backend_kind, BackendKind::Session),
    });
    desktop.start_xwayland();
    desktop.start_replay_buffer_if_it_was_on();
    if let Some(open_apps_file) = launch_options.open_apps_file {
        loop_handle.insert_source(Timer::immediate(), move |_, _, _| {
            supervisor::show_the_compositor_responds(&open_apps_file);
            TimeoutAction::ToDuration(supervisor::HEARTBEAT_INTERVAL)
        })?;
    }
    restart::restart_when_asked(&loop_handle)?;
    wallpaper::watch_wallpaper(&loop_handle);
    idle::watch_idle_settings(&loop_handle);
    dbus_idle_inhibit::listen_for_apps_inhibiting_idle_over_dbus(&loop_handle);
    panel_requests::listen_for_panel_requests(&loop_handle, &desktop);
    gnome_display_settings::serve_gnome_display_settings(&loop_handle, &mut desktop);
    if let Some(service_channel_socket) = desktop.runtime_state_path("service-channel") {
        service_channel::serve_wayland_connections(&loop_handle, service_channel_socket);
    }
    input_settings::watch_input_settings(&loop_handle);
    idle::watch_for_idle_and_dead_lockers(&loop_handle);
    logind::watch_logind(&loop_handle, &mut desktop);

    let mut panics_in_a_row = 0;
    while !desktop.stop_requested {
        let finished_dispatch = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            event_loop.dispatch(None, &mut desktop)?;
            after_every_dispatch(&mut backend, &mut desktop);
            Ok::<(), Box<dyn Error>>(())
        }));
        match finished_dispatch {
            Ok(Ok(())) => panics_in_a_row = 0,
            Ok(Err(dispatch_error)) => return Err(dispatch_error),
            Err(_) => {
                panics_in_a_row += 1;
                if panics_in_a_row > MOST_PANICS_IN_A_ROW {
                    tracing::error!(
                        "the compositor kept panicking, so it stops here and starts again with the open apps"
                    );
                    std::process::abort();
                }
                recover_after_a_panic(&mut backend, &mut desktop);
            }
        }
    }

    Ok(())
}

fn after_every_dispatch(backend: &mut RunningBackend, desktop: &mut Desktop) {
    desktop.reap_acquire_waits();
    let session_is_ready_to_restart = desktop
        .session_backend
        .as_ref()
        .is_none_or(|backend| backend.borrow().is_active());
    if session_is_ready_to_restart && std::mem::take(&mut desktop.restart_requested) {
        restart(backend, desktop);
    }
    backend.after_dispatch(desktop);
    desktop.publish_replay_buffer_state();
    desktop.space.refresh();
    desktop.popups.cleanup();
    if let Err(flush_error) = desktop.display_handle.flush_clients() {
        tracing::warn!("failed to flush clients: {flush_error}");
    }
}

fn recover_after_a_panic(backend: &mut RunningBackend, desktop: &mut Desktop) {
    if desktop.stop_requested {
        return;
    }
    let session_is_ready_to_restart = desktop
        .session_backend
        .as_ref()
        .is_none_or(|backend| backend.borrow().is_active());
    if !session_is_ready_to_restart {
        desktop.restart_requested = true;
        desktop.loop_signal.wakeup();
        return;
    }
    tracing::warn!("rebuilding the backend after a panic, keeping the apps that were open");
    desktop.restart_requested = false;
    restart(backend, desktop);
    desktop.loop_signal.wakeup();
}

enum RunningBackend {
    Window(nested::NestedWindow),
    Session(session::SessionRuntime),
}

impl RunningBackend {
    fn restart(
        &mut self,
        loop_handle: &LoopHandle<'static, Desktop>,
        desktop: &mut Desktop,
    ) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Window(window) => window.restart(desktop),
            Self::Session(session) => session.restart(loop_handle, desktop),
        }
    }

    fn after_dispatch(&mut self, desktop: &mut Desktop) {
        if let Self::Session(session) = self {
            session.after_dispatch(desktop);
        }
    }
}

fn restart(backend: &mut RunningBackend, desktop: &mut Desktop) {
    let loop_handle = desktop.loop_handle.clone();
    match backend.restart(&loop_handle, desktop) {
        Ok(()) => {
            desktop.reload_settings();
            desktop.start_replay_buffer_if_it_was_on();
            desktop.restart_dash();
            desktop.redraw_requested = true;
            tracing::info!("restarted, keeping the apps that were open");
        }
        Err(restart_error) => {
            tracing::error!(
                "failed to restart the compositor ({restart_error}), so it stops here and starts again with the open apps"
            );
            std::process::abort();
        }
    }
}

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let launch_options = parse_launch_options(arguments.clone())?;
    let is_login_session = matches!(launch_options.backend_kind, BackendKind::Session);
    let log_name = match is_login_session {
        true => SESSION_LOG_NAME,
        false => WINDOW_LOG_NAME,
    };

    if launch_options.open_apps_file.is_none() {
        logging::keep_last_log_as_previous(log_name);
        logging::start_logging(log_name);
        return Ok(supervisor::keep_compositor_running(
            &arguments,
            is_login_session,
        ));
    }

    logging::start_logging(log_name);
    logging::log_panics();
    if let Err(fatal_error) = run_compositor(launch_options) {
        tracing::error!("the compositor stopped: {fatal_error}");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}
