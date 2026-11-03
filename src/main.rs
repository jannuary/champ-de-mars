mod cursor;
mod custom_shortcuts;
mod focus;
mod foreground;
mod graphical_session;
mod idle;
mod input;
mod keymap;
mod layer_shell;
mod logind;
mod mosaic;
mod nested;
mod overview;
mod panel;
mod protocols;
mod render;
mod resize;
mod rounded;
mod screencopy;
mod screenshot;
mod session;
mod session_lock;
mod state;
mod tiling;
mod wallpaper;
mod window_grab;
mod windows;
mod workspace_protocol;
mod workspaces;
mod xwayland;

use std::error::Error;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
use tracing_subscriber::EnvFilter;

use crate::{
    input::CompositorModifier,
    state::{Desktop, PendingStartup},
};

const USAGE: &str =
    "usage: champ-de-mars [--window [--monitors count] | --session] [-- command [arguments...]]";
const SINGLE_MONITOR: usize = 1;

enum BackendKind {
    Window { monitor_count: usize },
    Session,
}

struct LaunchOptions {
    backend_kind: BackendKind,
    startup_command: Vec<String>,
}

fn runs_inside_another_desktop() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

fn parse_launch_options(arguments: Vec<String>) -> Result<LaunchOptions, String> {
    let separator_index = arguments.iter().position(|argument| argument == "--");
    let (flags, startup_command) = match separator_index {
        Some(index) => (&arguments[..index], arguments[index + 1..].to_vec()),
        None => (&arguments[..], Vec::new()),
    };

    let backend_kind = match flags {
        [] if runs_inside_another_desktop() => BackendKind::Window {
            monitor_count: SINGLE_MONITOR,
        },
        [] => BackendKind::Session,
        [flag] if flag == "--window" => BackendKind::Window {
            monitor_count: SINGLE_MONITOR,
        },
        [flag] if flag == "--session" => BackendKind::Session,
        [window_flag, monitors_flag, count]
            if window_flag == "--window" && monitors_flag == "--monitors" =>
        {
            BackendKind::Window {
                monitor_count: parse_monitor_count(count)?,
            }
        }
        _ => return Err(USAGE.to_string()),
    };

    Ok(LaunchOptions {
        backend_kind,
        startup_command,
    })
}

fn parse_monitor_count(count: &str) -> Result<usize, String> {
    count
        .parse()
        .ok()
        .filter(|monitor_count| *monitor_count >= SINGLE_MONITOR)
        .ok_or_else(|| USAGE.to_string())
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let launch_options = parse_launch_options(std::env::args().skip(1).collect())?;

    let compositor_modifier = match launch_options.backend_kind {
        BackendKind::Window { .. } => CompositorModifier::Alt,
        BackendKind::Session => CompositorModifier::Super,
    };

    let mut event_loop: EventLoop<'static, Desktop> = EventLoop::try_new()?;
    let display: Display<Desktop> = Display::new()?;
    let mut desktop = Desktop::new(display, &event_loop, compositor_modifier)?;

    let mut after_dispatch = match launch_options.backend_kind {
        BackendKind::Window { monitor_count } => {
            nested::start(&event_loop, &mut desktop, monitor_count)?
        }
        BackendKind::Session => session::start(&event_loop, &mut desktop)?,
    };

    tracing::info!("listening on WAYLAND_DISPLAY={:?}", desktop.socket_name);
    let is_login_session = matches!(launch_options.backend_kind, BackendKind::Session);
    desktop.pending_startup = Some(PendingStartup {
        command: launch_options.startup_command,
        starts_graphical_session: is_login_session,
    });
    desktop.start_xwayland();
    let loop_handle = event_loop.handle();
    idle::watch_idle_settings(&loop_handle);
    idle::watch_for_idle_and_dead_lockers(&loop_handle);
    logind::watch_logind(&loop_handle, &mut desktop);

    event_loop.run(None, &mut desktop, |desktop| {
        after_dispatch(desktop);
        desktop.space.refresh();
        desktop.popups.cleanup();
        if let Err(flush_error) = desktop.display_handle.flush_clients() {
            tracing::warn!("failed to flush clients: {flush_error}");
        }
    })?;

    if is_login_session {
        graphical_session::stop();
    }

    Ok(())
}
