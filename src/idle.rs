use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use smithay::{
    delegate_idle_inhibit, delegate_idle_notify,
    reexports::{
        calloop::{
            LoopHandle,
            channel::{self, Event as ChannelEvent, Sender},
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::get_parent,
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        seat::WaylandFocus,
    },
};

use crate::{logind::end_with_the_compositor, state::Desktop, wallpaper::read_gnome_setting};

const SESSION_SCHEMA: &str = "org.gnome.desktop.session";
const SCREENSAVER_SCHEMA: &str = "org.gnome.desktop.screensaver";
const LOCKDOWN_SCHEMA: &str = "org.gnome.desktop.lockdown";
const WATCHED_SCHEMAS: [&str; 3] = [SESSION_SCHEMA, SCREENSAVER_SCHEMA, LOCKDOWN_SCHEMA];
const GNOME_MEANS_NEVER_IDLE: u64 = 0;
const LOCK_WATCH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
pub struct IdleSettings {
    pub blank_screen_after: Option<Duration>,
    pub lock_after_blanking: Duration,
    pub lock_is_enabled: bool,
    pub locking_is_forbidden: bool,
}

impl Default for IdleSettings {
    fn default() -> Self {
        Self {
            blank_screen_after: None,
            lock_after_blanking: Duration::ZERO,
            lock_is_enabled: true,
            locking_is_forbidden: false,
        }
    }
}

fn read_seconds(schema: &str, key: &str) -> Option<u64> {
    let value = read_gnome_setting(schema, key).ok()?;
    value.split_whitespace().last()?.parse().ok()
}

fn read_boolean(schema: &str, key: &str) -> Option<bool> {
    read_gnome_setting(schema, key).ok()?.parse().ok()
}

impl IdleSettings {
    fn read() -> Self {
        let defaults = Self::default();
        Self {
            blank_screen_after: read_seconds(SESSION_SCHEMA, "idle-delay")
                .filter(|seconds| *seconds != GNOME_MEANS_NEVER_IDLE)
                .map(Duration::from_secs),
            lock_after_blanking: read_seconds(SCREENSAVER_SCHEMA, "lock-delay")
                .map_or(defaults.lock_after_blanking, Duration::from_secs),
            lock_is_enabled: read_boolean(SCREENSAVER_SCHEMA, "lock-enabled")
                .unwrap_or(defaults.lock_is_enabled),
            locking_is_forbidden: read_boolean(LOCKDOWN_SCHEMA, "disable-lock-screen")
                .unwrap_or(defaults.locking_is_forbidden),
        }
    }
}

fn send_settings_whenever_schema_changes(schema: &str, settings_sender: Sender<IdleSettings>) {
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
    let _ = settings_sender.send(IdleSettings::read());
    for _changed_key in BufReader::new(monitor_output).lines() {
        let _ = settings_sender.send(IdleSettings::read());
    }
    let _ = monitor.wait();
}

pub fn watch_idle_settings(loop_handle: &LoopHandle<'static, Desktop>) {
    let (settings_sender, settings_receiver) = channel::channel();
    let inserted = loop_handle.insert_source(settings_receiver, |event, _, desktop| {
        if let ChannelEvent::Msg(settings) = event {
            desktop.idle_settings = settings;
            desktop.last_user_activity = Instant::now();
        }
    });
    if let Err(insert_error) = inserted {
        tracing::warn!("failed to watch the idle settings: {insert_error}");
        return;
    }
    for schema in WATCHED_SCHEMAS {
        let settings_sender = settings_sender.clone();
        std::thread::spawn(move || send_settings_whenever_schema_changes(schema, settings_sender));
    }
}

pub fn watch_for_idle_and_dead_lockers(loop_handle: &LoopHandle<'static, Desktop>) {
    let inserted = loop_handle.insert_source(
        Timer::from_duration(LOCK_WATCH_INTERVAL),
        |_, _, desktop: &mut Desktop| {
            desktop.restart_dead_locker();
            let idle_is_inhibited = desktop.idle_is_inhibited();
            desktop
                .idle_notifier_state
                .set_is_inhibited(idle_is_inhibited);
            desktop.act_on_idle_time();
            TimeoutAction::ToDuration(LOCK_WATCH_INTERVAL)
        },
    );
    if let Err(insert_error) = inserted {
        tracing::warn!("failed to start watching for idle: {insert_error}");
    }
}

impl Desktop {
    pub fn note_user_activity(&mut self) {
        self.idle_notifier_state.notify_activity(&self.seat);
        self.keep_screen_awake();
    }

    fn keep_screen_awake(&mut self) {
        self.last_user_activity = Instant::now();
        self.idle_lock_was_attempted = false;
        if self.screen_is_blanked_by_idle {
            self.screen_is_blanked_by_idle = false;
            self.redraw_requested = true;
        }
    }

    fn act_on_idle_time(&mut self) {
        if self.session_is_locked() {
            return;
        }
        let Some(blank_screen_after) = self.idle_settings.blank_screen_after else {
            self.keep_screen_awake();
            return;
        };
        if self.idle_is_inhibited() {
            self.keep_screen_awake();
            return;
        }
        let idle_time = self.last_user_activity.elapsed();
        if idle_time < blank_screen_after {
            return;
        }
        let lock_is_due = self.idle_settings.lock_is_enabled
            && !self.idle_lock_was_attempted
            && idle_time >= blank_screen_after + self.idle_settings.lock_after_blanking;
        if lock_is_due {
            self.idle_lock_was_attempted = true;
            if self.lock_session() {
                return;
            }
        }
        if !self.screen_is_blanked_by_idle {
            self.screen_is_blanked_by_idle = true;
            self.redraw_requested = true;
        }
    }

    fn idle_is_inhibited(&mut self) -> bool {
        self.idle_inhibiting_surfaces.retain(Resource::is_alive);
        self.idle_inhibiting_surfaces
            .iter()
            .any(|surface| self.surface_belongs_to_a_shown_window(surface))
    }

    fn surface_belongs_to_a_shown_window(&self, surface: &WlSurface) -> bool {
        let mut root_surface = surface.clone();
        while let Some(parent) = get_parent(&root_surface) {
            root_surface = parent;
        }
        self.space
            .elements()
            .any(|window| window.wl_surface().as_deref() == Some(&root_surface))
    }
}

impl IdleInhibitHandler for Desktop {
    fn inhibit(&mut self, surface: WlSurface) {
        self.idle_inhibiting_surfaces.push(surface);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.idle_inhibiting_surfaces
            .retain(|inhibiting_surface| *inhibiting_surface != surface);
    }
}

impl IdleNotifierHandler for Desktop {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

delegate_idle_inhibit!(Desktop);
delegate_idle_notify!(Desktop);
