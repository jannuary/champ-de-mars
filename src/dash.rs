use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender, TrySendError},
    },
};

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use smithay::{
    desktop::{LayerSurface, Window},
    reexports::{
        calloop::{
            RegistrationToken,
            channel::{self, Event as ChannelEvent},
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    app_grid::{
        APP_FOLDER_CLOSED_LINE, APP_FOLDER_OPENED_LINE, HIDE_APP_GRID_LINE, SHOW_APP_GRID_LINE,
    },
    logind::end_with_the_compositor,
    overview::application_id,
    state::Desktop,
};

const DASH_NAMESPACE: &str = "champ-de-mars-dash";
const DASH_PROGRAM: &str = "panel/run-dash.sh";
const FIELD_SEPARATOR: char = '\t';
const RUNNING_APPS_LINE_START: &str = "running";
const ACTIVATE_LINE_START: &str = "activate";
const DRAG_ACTIVE_LINE: &str = "drag active";
const DRAG_INACTIVE_LINE: &str = "drag inactive";
const LAUNCHED_LINE: &str = "launched";
const MAX_PENDING_CONTROLS: usize = 16;

pub fn is_dash(layer: &LayerSurface) -> bool {
    layer.namespace() == DASH_NAMESPACE
}

// Control messages are ordered; running apps are a snapshot and only the latest matters.
#[derive(Default)]
struct DashUpdates {
    controls: VecDeque<String>,
    pointer: Option<String>,
    swipe: Option<String>,
    running_apps: Option<String>,
}

impl DashUpdates {
    fn next_line(&mut self) -> Option<String> {
        self.controls
            .pop_front()
            .or_else(|| self.pointer.take())
            .or_else(|| self.swipe.take())
            .or_else(|| self.running_apps.take())
    }
}

pub struct Dash {
    updates: Arc<Mutex<DashUpdates>>,
    writer_wake: SyncSender<()>,
    last_running_apps: Option<Vec<String>>,
    process_id: u32,
    request_token: RegistrationToken,
}

impl Dash {
    fn wake_writer(&self) -> bool {
        match self.writer_wake.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => true,
            Err(TrySendError::Disconnected(())) => false,
        }
    }
}

fn running_apps_line(app_ids: &[String]) -> String {
    let mut line = RUNNING_APPS_LINE_START.to_owned();
    for id in app_ids {
        line.push(FIELD_SEPARATOR);
        line.extend(utf8_percent_encode(id, NON_ALPHANUMERIC));
    }
    line
}

impl Desktop {
    pub fn dash_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (layer, _) = self.layer_under(location, &[Layer::Overlay])?;
        if !is_dash(&layer) {
            return None;
        }
        self.surface_under_layers(location, &[Layer::Overlay])
    }

    pub fn tell_dash_swipe(&mut self, fraction_open: f64) {
        let Some(dash) = self.dash.as_mut() else {
            return;
        };
        let line = format!("swipe\t{fraction_open:.3}");
        dash.updates.lock().unwrap().swipe = Some(line);
        if !dash.wake_writer() {
            self.dash = None;
        }
    }

    pub fn clear_dash_swipe(&mut self) {
        if let Some(dash) = self.dash.as_mut() {
            dash.updates.lock().unwrap().swipe = None;
        }
    }

    pub fn tell_dash_pointer(&mut self, location: Point<f64, Logical>, released: bool) {
        let Some(dash) = self.dash.as_mut() else {
            return;
        };
        let line = format!(
            "pointer\t{:.1}\t{:.1}\t{}",
            location.x,
            location.y,
            u8::from(released)
        );
        dash.updates.lock().unwrap().pointer = Some(line);
        if !dash.wake_writer() {
            self.dash = None;
        }
    }

    pub fn tell_dash(&mut self, line: &str) {
        let Some(dash) = self.dash.as_mut() else {
            return;
        };
        {
            let mut updates = dash.updates.lock().unwrap();
            if updates.controls.len() == MAX_PENDING_CONTROLS {
                tracing::warn!("dash stopped accepting control messages");
                drop(updates);
                self.dash = None;
                return;
            }
            updates.controls.push_back(line.to_owned());
        }
        if !dash.wake_writer() {
            self.dash = None;
        }
    }

    fn windows_of_every_workspace(&self) -> impl Iterator<Item = &Window> {
        self.monitors
            .iter()
            .flat_map(|monitor| monitor.all_windows())
    }

    pub fn running_application_ids(&self) -> Vec<String> {
        let mut running_apps: Vec<String> = Vec::new();
        for running_app in self.windows_of_every_workspace().filter_map(application_id) {
            if !running_apps.contains(&running_app) {
                running_apps.push(running_app);
            }
        }
        running_apps
    }

    pub fn tell_dash_which_apps_run(&mut self) {
        if self.dash.is_none() {
            return;
        }
        let running_apps = self.running_application_ids();
        let Some(dash) = self.dash.as_mut() else {
            return;
        };
        if dash.last_running_apps.as_ref() == Some(&running_apps) {
            return;
        }
        let line = running_apps_line(&running_apps);
        dash.updates.lock().unwrap().running_apps = Some(line);
        dash.last_running_apps = Some(running_apps);
        if !dash.wake_writer() {
            self.dash = None;
        }
    }

    fn activate_app_chosen_in_dash(&mut self, chosen_application_id: &str) {
        let is_of_chosen_app =
            |window: &&Window| application_id(window).as_deref() == Some(chosen_application_id);
        let focused_window_of_app = self
            .focused_window
            .clone()
            .filter(|window| is_of_chosen_app(&window));
        let window = focused_window_of_app.or_else(|| {
            self.windows_of_every_workspace()
                .find(is_of_chosen_app)
                .cloned()
        });
        if let Some(window) = window {
            self.activate_window(&window);
        }
    }

    fn do_what_dash_asked(&mut self, line: &str) {
        if self.session_is_locked() {
            return;
        }
        if line == LAUNCHED_LINE {
            self.set_overview_open(false);
            return;
        }
        if line == SHOW_APP_GRID_LINE {
            self.set_app_grid_open(true);
            return;
        }
        if line == HIDE_APP_GRID_LINE {
            self.set_app_grid_open(false);
            return;
        }
        if line == APP_FOLDER_OPENED_LINE || line == APP_FOLDER_CLOSED_LINE {
            self.app_folder_is_open = line == APP_FOLDER_OPENED_LINE;
            return;
        }
        if line == DRAG_ACTIVE_LINE {
            self.dashboard_drag_is_active = true;
            let location = self.pointer.current_location();
            self.tell_dash_pointer(location, false);
            return;
        }
        if line == DRAG_INACTIVE_LINE {
            self.dashboard_drag_is_active = false;
            if let Some(dash) = self.dash.as_mut() {
                dash.updates.lock().unwrap().pointer = None;
            }
            return;
        }
        if let Some((ACTIVATE_LINE_START, application_id)) = line.split_once(FIELD_SEPARATOR) {
            if let Ok(application_id) = percent_decode_str(application_id).decode_utf8() {
                self.activate_app_chosen_in_dash(&application_id);
            }
        }
    }

    pub fn restart_dash(&mut self) {
        if let Some(dash) = self.dash.take() {
            self.loop_handle.remove(dash.request_token);
            // SAFETY: process_id is the pid of our own dash child, and kill(2) is safe to call here.
            unsafe { libc::kill(dash.process_id as libc::pid_t, libc::SIGTERM) };
        }
        self.start_dash();
    }

    pub fn start_dash(&mut self) {
        let (request_sender, request_receiver) = channel::channel::<String>();
        let request_token =
            match self
                .loop_handle
                .insert_source(request_receiver, |event, _, desktop| {
                    if let ChannelEvent::Msg(line) = event {
                        desktop.do_what_dash_asked(&line);
                    }
                }) {
                Ok(token) => token,
                Err(insert_error) => {
                    tracing::warn!("the overview has no dash: {insert_error}");
                    return;
                }
            };
        let mut dash_command =
            Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join(DASH_PROGRAM));
        dash_command
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(display) = &self.x11_display {
            dash_command.env("DISPLAY", display);
        }
        end_with_the_compositor(&mut dash_command);
        let mut dash_process = match dash_command.spawn() {
            Ok(dash_process) => dash_process,
            Err(spawn_error) => {
                tracing::warn!("the overview has no dash: {spawn_error}");
                return;
            }
        };
        let (Some(mut input), Some(output)) =
            (dash_process.stdin.take(), dash_process.stdout.take())
        else {
            return;
        };
        let process_id = dash_process.id();
        let updates = Arc::new(Mutex::new(DashUpdates::default()));
        let (writer_wake, wake_receiver) = mpsc::sync_channel(1);
        self.app_folder_is_open = false;
        self.dash = Some(Dash {
            updates: updates.clone(),
            writer_wake,
            last_running_apps: None,
            process_id,
            request_token,
        });
        std::thread::spawn(move || {
            while wake_receiver.recv().is_ok() {
                loop {
                    // Never hold the mailbox lock while writing to the pipe.
                    let line = updates.lock().unwrap().next_line();
                    let Some(line) = line else {
                        break;
                    };
                    if writeln!(input, "{line}").is_err() {
                        return;
                    }
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if request_sender.send(line).is_err() {
                    break;
                }
            }
            let _ = dash_process.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids_round_trip_as_single_fields() {
        let ids = ["org.example.Editor", "line\nbreak\twith% café", ""].map(str::to_owned);
        let line = running_apps_line(&ids);
        assert_eq!(line.lines().count(), 1);
        let mut fields = line.split(FIELD_SEPARATOR);
        assert_eq!(fields.next(), Some(RUNNING_APPS_LINE_START));
        let decoded: Vec<_> = fields
            .map(|field| percent_decode_str(field).decode_utf8().unwrap())
            .collect();
        assert_eq!(decoded, ids);
        assert_eq!(running_apps_line(&[]), RUNNING_APPS_LINE_START);
    }
}
