use std::time::{Duration, Instant};

use smithay::{
    delegate_session_lock,
    desktop::{WindowSurfaceType, utils::under_from_surface_tree},
    input::pointer::CursorImageStatus,
    output::Output,
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1,
        wayland_server::{
            Resource,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::session_lock::{
        LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
    },
};

use crate::{focus::KeyboardFocusTarget, state::Desktop};

const LOCKER_COMMAND: [&str; 6] = [
    "swaylock",
    "--color",
    "000000",
    "--ignore-empty-password",
    "--show-failed-attempts",
    "--show-keyboard-layout",
];
const LOCKER_RESTART_INTERVAL: Duration = Duration::from_secs(2);

struct LockSurfaceOnOutput {
    output: Output,
    surface: LockSurface,
}

pub struct ActiveLock {
    holder: Option<ExtSessionLockV1>,
    unconfirmed_holder: Option<SessionLocker>,
    outputs_awaiting_blank_frame: Vec<Output>,
    surfaces: Vec<LockSurfaceOnOutput>,
    locker_started_at: Option<Instant>,
}

impl ActiveLock {
    fn holder_is_alive(&self) -> bool {
        self.holder.as_ref().is_some_and(Resource::is_alive)
    }

    fn surface_on(&self, output: &Output) -> Option<&LockSurface> {
        self.surfaces
            .iter()
            .find(|candidate| candidate.output == *output && candidate.surface.alive())
            .map(|candidate| &candidate.surface)
    }
}

impl Desktop {
    pub fn session_is_locked(&self) -> bool {
        self.active_lock.is_some()
    }

    pub fn desktop_is_hidden(&self) -> bool {
        self.session_is_locked() || self.screen_is_blanked_by_idle
    }

    pub fn lock_session(&mut self) -> bool {
        if self.idle_settings.locking_is_forbidden {
            tracing::warn!("not locking: GNOME's disable-lock-screen setting forbids it");
            return false;
        }
        if self.session_is_locked() {
            return true;
        }
        if !self.start_locker() {
            return false;
        }
        self.hide_desktop_behind_lock();
        if let Some(active_lock) = self.active_lock.as_mut() {
            active_lock.locker_started_at = Some(Instant::now());
        }
        true
    }

    fn start_locker(&mut self) -> bool {
        let locker_command: Vec<String> = LOCKER_COMMAND.map(str::to_string).to_vec();
        self.spawn_command(&locker_command)
    }

    pub fn restart_dead_locker(&mut self) {
        let Some(active_lock) = self.active_lock.as_mut() else {
            return;
        };
        active_lock
            .surfaces
            .retain(|candidate| candidate.surface.alive());
        if active_lock.holder_is_alive() {
            return;
        }
        let recently_started = active_lock
            .locker_started_at
            .is_some_and(|started_at| started_at.elapsed() < LOCKER_RESTART_INTERVAL);
        if recently_started {
            return;
        }
        active_lock.locker_started_at = Some(Instant::now());
        self.start_locker();
    }

    fn hide_desktop_behind_lock(&mut self) {
        self.activation.revoke();
        if self.session_is_locked() {
            return;
        }
        self.screen_is_blanked_by_idle = false;
        self.active_lock = Some(ActiveLock {
            holder: None,
            unconfirmed_holder: None,
            outputs_awaiting_blank_frame: self
                .monitors
                .iter()
                .map(|monitor| monitor.output.clone())
                .collect(),
            surfaces: Vec::new(),
            locker_started_at: None,
        });
        self.cancel_region_screenshot();
        self.pending_screenshot = None;
        self.swallowed_pointer_button = None;
        self.drop_every_grab();
        self.cursor_status = CursorImageStatus::default_named();
        self.focus_window(self.focused_window.clone().as_ref());
        self.redraw_requested = true;
    }

    fn drop_every_grab(&mut self) {
        let serial = SERIAL_COUNTER.next_serial();
        let time = self.start_time.elapsed().as_millis() as u32;
        self.seat
            .get_pointer()
            .unwrap()
            .unset_grab(self, serial, time);
        self.seat.get_keyboard().unwrap().unset_grab(self);
        self.finish_released_grab();
    }

    pub fn note_blank_frame_shown(&mut self, output: &Output) {
        let Some(active_lock) = self.active_lock.as_mut() else {
            return;
        };
        active_lock
            .outputs_awaiting_blank_frame
            .retain(|awaiting| awaiting != output);
        self.finish_locking_once_every_output_is_blank();
    }

    pub fn note_every_output_is_blank(&mut self) {
        let Some(active_lock) = self.active_lock.as_mut() else {
            return;
        };
        active_lock.outputs_awaiting_blank_frame.clear();
        self.finish_locking_once_every_output_is_blank();
    }

    fn finish_locking_once_every_output_is_blank(&mut self) {
        let Some(active_lock) = self.active_lock.as_mut() else {
            return;
        };
        if !active_lock.outputs_awaiting_blank_frame.is_empty() {
            return;
        }
        if let Some(confirmation) = active_lock.unconfirmed_holder.take() {
            confirmation.lock();
        }
        self.allow_sleep_if_preparing_for_it();
    }

    pub fn every_output_is_blank(&self) -> bool {
        self.active_lock
            .as_ref()
            .is_none_or(|active_lock| active_lock.outputs_awaiting_blank_frame.is_empty())
    }

    pub fn lock_surface_on(&self, output: &Output) -> Option<WlSurface> {
        let active_lock = self.active_lock.as_ref()?;
        let surface = active_lock.surface_on(output)?;
        Some(surface.wl_surface().clone())
    }

    pub fn is_lock_surface(&self, surface: &WlSurface) -> bool {
        self.active_lock.as_ref().is_some_and(|active_lock| {
            active_lock
                .surfaces
                .iter()
                .any(|candidate| candidate.surface.wl_surface() == surface)
        })
    }

    pub fn lock_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let monitor_index = self.monitor_index_at(location)?;
        let output = &self.monitors[monitor_index].output;
        let lock_surface = self.lock_surface_on(output)?;
        let output_origin = self.space.output_geometry(output)?.loc;
        let (surface, surface_location) = under_from_surface_tree(
            &lock_surface,
            location - output_origin.to_f64(),
            (0, 0),
            WindowSurfaceType::ALL,
        )?;
        Some((surface, (surface_location + output_origin).to_f64()))
    }

    pub fn lock_surface_for_keyboard(&self) -> Option<KeyboardFocusTarget> {
        let active_lock = self.active_lock.as_ref()?;
        let output_under_pointer = &self.monitors[self.monitor_index_under_pointer()].output;
        let surface = active_lock.surface_on(output_under_pointer).or_else(|| {
            active_lock
                .surfaces
                .iter()
                .find(|candidate| candidate.surface.alive())
                .map(|candidate| &candidate.surface)
        })?;
        Some(KeyboardFocusTarget::Surface(surface.wl_surface().clone()))
    }

    fn keyboard_is_on_a_live_lock_surface(&self) -> bool {
        let focus = self.seat.get_keyboard().unwrap().current_focus();
        let Some(KeyboardFocusTarget::Surface(focused_surface)) = focus else {
            return false;
        };
        focused_surface.is_alive() && self.is_lock_surface(&focused_surface)
    }

    fn focus_lock_surface(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let target = self.lock_surface_for_keyboard();
        keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
    }

    pub fn focus_lock_surface_under_pointer(&mut self) {
        let location = self.seat.get_pointer().unwrap().current_location();
        let Some((surface, _)) = self.lock_surface_under(location) else {
            return;
        };
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.set_focus(
            self,
            Some(KeyboardFocusTarget::Surface(surface)),
            SERIAL_COUNTER.next_serial(),
        );
    }

    pub fn resize_lock_surfaces(&mut self) {
        let Some(active_lock) = self.active_lock.as_ref() else {
            return;
        };
        for lock_surface in &active_lock.surfaces {
            let Some(size) = self.output_size(&lock_surface.output) else {
                continue;
            };
            lock_surface.surface.with_pending_state(|state| {
                state.size = Some((size.w as u32, size.h as u32).into());
            });
            lock_surface.surface.send_configure();
        }
    }
}

impl SessionLockHandler for Desktop {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        let another_locker_holds_the_lock = self
            .active_lock
            .as_ref()
            .is_some_and(ActiveLock::holder_is_alive);
        if another_locker_holds_the_lock || self.idle_settings.locking_is_forbidden {
            return;
        }
        self.hide_desktop_behind_lock();
        let Some(active_lock) = self.active_lock.as_mut() else {
            return;
        };
        active_lock.surfaces.clear();
        active_lock.holder = Some(confirmation.ext_session_lock().clone());
        active_lock.unconfirmed_holder = Some(confirmation);
        self.finish_locking_once_every_output_is_blank();
    }

    fn unlock(&mut self) {
        self.active_lock = None;
        self.last_user_activity = Instant::now();
        self.focus_window(self.focused_window.clone().as_ref());
        self.redraw_requested = true;
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        let Some(output) = Output::from_resource(&wl_output) else {
            return;
        };
        let Some(size) = self.output_size(&output) else {
            return;
        };
        let Some(active_lock) = self.active_lock.as_mut() else {
            return;
        };
        let comes_from_holder = active_lock
            .holder
            .as_ref()
            .and_then(Resource::client)
            .is_some_and(|holder_client| surface.wl_surface().client() == Some(holder_client));
        if !comes_from_holder {
            return;
        }
        surface.with_pending_state(|state| {
            state.size = Some((size.w as u32, size.h as u32).into());
        });
        active_lock
            .surfaces
            .push(LockSurfaceOnOutput { output, surface });
        if !self.keyboard_is_on_a_live_lock_surface() {
            self.focus_lock_surface();
        }
        self.redraw_requested = true;
    }
}

delegate_session_lock!(Desktop);
