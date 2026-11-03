use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

use smithay::reexports::calloop::{
    LoopHandle,
    channel::{self, Event as ChannelEvent, Sender},
};

use crate::state::Desktop;

const SESSION_ID_VARIABLE: &str = "XDG_SESSION_ID";
const SESSION_OBJECT_PATH_PREFIX: &str = "/org/freedesktop/login1/session/";
const LOCK_SIGNAL: &str = "org.freedesktop.login1.Session.Lock ";
const SLEEP_STARTS_SIGNAL: &str = "org.freedesktop.login1.Manager.PrepareForSleep (true,)";
const SLEEP_ENDED_SIGNAL: &str = "org.freedesktop.login1.Manager.PrepareForSleep (false,)";

enum LogindEvent {
    LockRequested,
    SleepStarts,
    SleepEnded,
}

// A child outlives a compositor that crashes unless the kernel is told to end it. A sleep
// inhibitor left behind would delay every later suspend.
pub fn end_with_the_compositor(command: &mut Command) {
    // SAFETY: prctl is async-signal-safe and touches nothing shared with the parent.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

fn session_object_path(session_id: &str) -> String {
    let escaped: String = session_id
        .bytes()
        .enumerate()
        .map(|(position, byte)| {
            let needs_no_escaping =
                byte.is_ascii_alphabetic() || (position > 0 && byte.is_ascii_digit());
            match needs_no_escaping {
                true => (byte as char).to_string(),
                false => format!("_{byte:02x}"),
            }
        })
        .collect();
    format!("{SESSION_OBJECT_PATH_PREFIX}{escaped}")
}

fn event_for_line(line: &str, session_object_path: &str) -> Option<LogindEvent> {
    if line.contains(SLEEP_STARTS_SIGNAL) {
        return Some(LogindEvent::SleepStarts);
    }
    if line.contains(SLEEP_ENDED_SIGNAL) {
        return Some(LogindEvent::SleepEnded);
    }
    let is_for_this_session = line.starts_with(&format!("{session_object_path}:"));
    (is_for_this_session && line.contains(LOCK_SIGNAL)).then_some(LogindEvent::LockRequested)
}

fn send_events_from_logind(session_object_path: &str, event_sender: Sender<LogindEvent>) {
    let mut monitor_command = Command::new("gdbus");
    monitor_command
        .args(["monitor", "--system", "--dest", "org.freedesktop.login1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut monitor_command);
    let mut monitor = match monitor_command.spawn() {
        Ok(monitor) => monitor,
        Err(spawn_error) => {
            tracing::error!("failed to watch logind, so suspending won't lock: {spawn_error}");
            return;
        }
    };
    let Some(monitor_output) = monitor.stdout.take() else {
        return;
    };
    for line in BufReader::new(monitor_output).lines().map_while(Result::ok) {
        if let Some(event) = event_for_line(&line, session_object_path) {
            let _ = event_sender.send(event);
        }
    }
    let _ = monitor.wait();
    tracing::error!("stopped hearing from logind, so suspending won't lock");
}

fn take_sleep_inhibitor() -> Option<Child> {
    let mut inhibitor_command = Command::new("systemd-inhibit");
    inhibitor_command
        .args([
            "--what=sleep",
            "--mode=delay",
            "--who=champ-de-mars",
            "--why=Lock the screen before suspending",
            "sleep",
            "infinity",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut inhibitor_command);
    match inhibitor_command.spawn() {
        Ok(inhibitor) => Some(inhibitor),
        Err(spawn_error) => {
            tracing::warn!("failed to delay suspending until the screen is locked: {spawn_error}");
            None
        }
    }
}

pub fn watch_logind(loop_handle: &LoopHandle<'static, Desktop>, desktop: &mut Desktop) {
    let Some(session_id) = std::env::var(SESSION_ID_VARIABLE)
        .ok()
        .filter(|session_id| !session_id.is_empty())
    else {
        tracing::info!("not in a logind session, so nothing will ask to lock before suspending");
        return;
    };
    let session_object_path = session_object_path(&session_id);
    let (event_sender, event_receiver) = channel::channel();
    let inserted = loop_handle.insert_source(event_receiver, |event, _, desktop: &mut Desktop| {
        let ChannelEvent::Msg(event) = event else {
            return;
        };
        match event {
            LogindEvent::LockRequested => {
                desktop.lock_session();
            }
            LogindEvent::SleepStarts => desktop.prepare_for_sleep(),
            LogindEvent::SleepEnded => desktop.finish_sleeping(),
        }
    });
    if let Err(insert_error) = inserted {
        tracing::error!("failed to watch logind: {insert_error}");
        return;
    }
    std::thread::spawn(move || send_events_from_logind(&session_object_path, event_sender));
    desktop.sleep_inhibitor = take_sleep_inhibitor();
}

impl Desktop {
    fn prepare_for_sleep(&mut self) {
        self.is_preparing_for_sleep = true;
        if self.idle_settings.lock_is_enabled {
            self.lock_session();
        }
        self.allow_sleep_if_preparing_for_it();
    }

    fn finish_sleeping(&mut self) {
        self.is_preparing_for_sleep = false;
        self.note_user_activity();
        if self.sleep_inhibitor.is_none() {
            self.sleep_inhibitor = take_sleep_inhibitor();
        }
    }

    pub fn allow_sleep_if_preparing_for_it(&mut self) {
        if !self.is_preparing_for_sleep || !self.every_output_is_blank() {
            return;
        }
        let Some(mut inhibitor) = self.sleep_inhibitor.take() else {
            return;
        };
        let _ = inhibitor.kill();
        let _ = inhibitor.wait();
    }
}
