use std::{ffi::OsStr, fs, path::PathBuf, process::Command};

use crate::{
    cursor::CursorTheme,
    state::{CLIENT_CURRENT_DESKTOP, CLIENT_SESSION_TYPE},
};

const SESSION_TARGET: &str = "champ-de-mars-session.target";
const PORTAL_FRONTEND_UNIT: &str = "xdg-desktop-portal.service";
// The GNOME backend shares the screen through Mutter itself, which only exists in a GNOME session.
const SCREEN_SHARING_PREFERENCES: &str = "[preferred]\n\
    org.freedesktop.impl.portal.ScreenCast=wlr\n\
    org.freedesktop.impl.portal.Screenshot=wlr\n";

pub(crate) fn run_session_command(program: &str, arguments: &[&str]) {
    match Command::new(program).args(arguments).status() {
        Ok(status) if status.success() => {}
        Ok(status) => tracing::warn!("{program} {arguments:?} failed with {status}"),
        Err(run_error) => tracing::warn!("failed to run {program}: {run_error}"),
    }
}

pub fn start(socket_name: &OsStr, x11_display: Option<&str>, cursor_theme: &CursorTheme) {
    let wayland_display = format!("WAYLAND_DISPLAY={}", socket_name.to_string_lossy());
    let current_desktop = format!("XDG_CURRENT_DESKTOP={CLIENT_CURRENT_DESKTOP}");
    let session_type = format!("XDG_SESSION_TYPE={CLIENT_SESSION_TYPE}");
    let x11_display = format!("DISPLAY={}", x11_display.unwrap_or_default());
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
    prefer_wlr_for_screen_sharing();
}

fn portals_conf_path() -> Option<PathBuf> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config_home.join("xdg-desktop-portal").join(format!(
        "{}-portals.conf",
        CLIENT_CURRENT_DESKTOP.to_lowercase()
    )))
}

fn prefer_wlr_for_screen_sharing() {
    let Some(path) = portals_conf_path() else {
        return;
    };
    if path.exists() {
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    let written =
        fs::create_dir_all(parent).and_then(|()| fs::write(&path, SCREEN_SHARING_PREFERENCES));
    if let Err(write_error) = written {
        tracing::warn!("screen sharing portal preference unwritten: {write_error}");
        return;
    }
    run_session_command("systemctl", &["--user", "restart", PORTAL_FRONTEND_UNIT]);
}

pub fn stop() {
    run_session_command("systemctl", &["--user", "stop", SESSION_TARGET]);
    run_session_command(
        "systemctl",
        &["--user", "unset-environment", "WAYLAND_DISPLAY", "DISPLAY"],
    );
}
