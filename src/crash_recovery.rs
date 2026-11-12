use std::{fs, path::PathBuf};

use crate::state::Desktop;

const APP_LAUNCHER: &str = "gtk4-launch";
const OPEN_APPS_SEPARATOR: &str = "\n";

pub struct OpenAppsRecord {
    file: PathBuf,
    recorded_apps: String,
}

impl Desktop {
    pub fn reopen_apps_open_before_crash(&mut self, open_apps_file: PathBuf) {
        let recorded_apps = fs::read_to_string(&open_apps_file).unwrap_or_default();
        for application_id in recorded_apps.lines() {
            tracing::info!("reopening {application_id}, which was open before the crash");
            self.spawn_command(&[APP_LAUNCHER.to_string(), application_id.to_string()]);
        }
        self.open_apps_record = Some(OpenAppsRecord {
            file: open_apps_file,
            recorded_apps,
        });
    }

    pub fn record_open_apps(&mut self) {
        if self.open_apps_record.is_none() {
            return;
        }
        let open_apps = self.running_application_ids().join(OPEN_APPS_SEPARATOR);
        let Some(record) = self.open_apps_record.as_mut() else {
            return;
        };
        if record.recorded_apps == open_apps {
            return;
        }
        if let Err(write_error) = fs::write(&record.file, &open_apps) {
            tracing::warn!("failed to record the open apps: {write_error}");
        }
        record.recorded_apps = open_apps;
    }
}
