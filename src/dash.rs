use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
};

use smithay::{
    desktop::{LayerSurface, Window},
    reexports::{
        calloop::channel::{self, Event as ChannelEvent},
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
const LAUNCHED_LINE: &str = "launched";

pub fn is_dash(layer: &LayerSurface) -> bool {
    layer.namespace() == DASH_NAMESPACE
}

pub struct Dash {
    input: ChildStdin,
    running_apps_it_knows: Option<String>,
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

    pub fn tell_dash(&mut self, line: &str) {
        let Some(dash) = self.dash.as_mut() else {
            return;
        };
        if writeln!(dash.input, "{line}").is_err() {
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
        let running_apps = self
            .running_application_ids()
            .join(&FIELD_SEPARATOR.to_string());
        let dash_already_knows = self
            .dash
            .as_ref()
            .is_none_or(|dash| dash.running_apps_it_knows.as_ref() == Some(&running_apps));
        if dash_already_knows {
            return;
        }
        self.tell_dash(&format!(
            "{RUNNING_APPS_LINE_START}{FIELD_SEPARATOR}{running_apps}"
        ));
        if let Some(dash) = self.dash.as_mut() {
            dash.running_apps_it_knows = Some(running_apps);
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
        let mut fields = line.split(FIELD_SEPARATOR);
        if let (Some(ACTIVATE_LINE_START), Some(chosen_application_id)) =
            (fields.next(), fields.next())
        {
            self.activate_app_chosen_in_dash(chosen_application_id);
        }
    }

    pub fn start_dash(&mut self) {
        let (request_sender, request_receiver) = channel::channel::<String>();
        let inserted = self
            .loop_handle
            .insert_source(request_receiver, |event, _, desktop| {
                if let ChannelEvent::Msg(line) = event {
                    desktop.do_what_dash_asked(&line);
                }
            });
        if let Err(insert_error) = inserted {
            tracing::warn!("the overview has no dash: {insert_error}");
            return;
        }
        let mut dash_command =
            Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join(DASH_PROGRAM));
        dash_command
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(display_number) = self.x_display {
            dash_command.env("DISPLAY", format!(":{display_number}"));
        }
        end_with_the_compositor(&mut dash_command);
        let mut dash_process = match dash_command.spawn() {
            Ok(dash_process) => dash_process,
            Err(spawn_error) => {
                tracing::warn!("the overview has no dash: {spawn_error}");
                return;
            }
        };
        let (Some(input), Some(output)) = (dash_process.stdin.take(), dash_process.stdout.take())
        else {
            return;
        };
        self.app_folder_is_open = false;
        self.dash = Some(Dash {
            input,
            running_apps_it_knows: None,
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
