use std::{ffi::OsStr, process::Command};

use crate::{
    cursor::CursorTheme,
    state::{CLIENT_CURRENT_DESKTOP, CLIENT_SESSION_TYPE},
};

const SESSION_TARGET: &str = "champ-de-mars-session.target";

fn run_session_command(program: &str, arguments: &[&str]) {
    match Command::new(program).args(arguments).status() {
        Ok(status) if status.success() => {}
        Ok(status) => tracing::warn!("{program} {arguments:?} failed with {status}"),
        Err(run_error) => tracing::warn!("failed to run {program}: {run_error}"),
    }
}

pub fn start(socket_name: &OsStr, x_display: Option<u32>, cursor_theme: &CursorTheme) {
    let wayland_display = format!("WAYLAND_DISPLAY={}", socket_name.to_string_lossy());
    let current_desktop = format!("XDG_CURRENT_DESKTOP={CLIENT_CURRENT_DESKTOP}");
    let session_type = format!("XDG_SESSION_TYPE={CLIENT_SESSION_TYPE}");
    let x11_display = format!(
        "DISPLAY={}",
        x_display.map_or_else(String::new, |number| format!(":{number}"))
    );
    let cursor_theme_name = format!("XCURSOR_THEME={}", cursor_theme.name);
    let cursor_size = format!("XCURSOR_SIZE={}", cursor_theme.size);
    run_session_command(
        "dbus-update-activation-environment",
        &[
            "--systemd",
            &wayland_display,
            &current_desktop,
            &session_type,
            &x11_display,
            &cursor_theme_name,
            &cursor_size,
        ],
    );
    run_session_command("systemctl", &["--user", "start", SESSION_TARGET]);
}

pub fn stop() {
    run_session_command("systemctl", &["--user", "stop", SESSION_TARGET]);
    run_session_command(
        "systemctl",
        &["--user", "unset-environment", "WAYLAND_DISPLAY", "DISPLAY"],
    );
}
