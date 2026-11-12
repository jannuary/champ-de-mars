use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use smithay::reexports::calloop::channel::Sender;

use crate::logind::end_with_the_compositor;

pub fn send_whenever_schema_changes<Settings>(
    schema: &str,
    read_settings: fn() -> Settings,
    settings_sender: Sender<Settings>,
) {
    let mut monitor_command = Command::new("gsettings");
    monitor_command
        .args(["monitor", schema])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut monitor_command);
    let mut monitor = match monitor_command.spawn() {
        Ok(monitor) => monitor,
        Err(spawn_error) => {
            tracing::warn!("failed to watch {schema}: {spawn_error}");
            return;
        }
    };
    let Some(monitor_output) = monitor.stdout.take() else {
        return;
    };
    if settings_sender.send(read_settings()).is_err() {
        return;
    }
    for _changed_key in BufReader::new(monitor_output).lines().map_while(Result::ok) {
        if settings_sender.send(read_settings()).is_err() {
            break;
        }
    }
    match monitor.wait() {
        Ok(status) => tracing::warn!("stopped watching {schema}: gsettings exited with {status}"),
        Err(wait_error) => tracing::warn!("stopped watching {schema}: {wait_error}"),
    }
}
