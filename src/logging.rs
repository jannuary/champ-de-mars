use std::{
    backtrace::Backtrace,
    fs::{self, File, OpenOptions},
    io,
    path::PathBuf,
    sync::Arc,
};

use tracing_subscriber::{EnvFilter, fmt::writer::MakeWriterExt};

const LOG_DIRECTORY_NAME: &str = "champ-de-mars";
const STATE_DIRECTORY_BELOW_HOME: &str = ".local/state";

pub fn state_directory() -> PathBuf {
    let state_directory = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|directory| directory.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(STATE_DIRECTORY_BELOW_HOME)
        });
    state_directory.join(LOG_DIRECTORY_NAME)
}

fn log_file_path(log_name: &str) -> PathBuf {
    state_directory().join(format!("{log_name}.log"))
}

fn previous_log_file_path(log_name: &str) -> PathBuf {
    state_directory().join(format!("{log_name}.previous.log"))
}

pub fn keep_last_log_as_previous(log_name: &str) {
    let _ = fs::rename(log_file_path(log_name), previous_log_file_path(log_name));
}

fn open_log_file(log_name: &str) -> io::Result<File> {
    fs::create_dir_all(state_directory())?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file_path(log_name))
}

pub fn start_logging(log_name: &str) {
    let log_format = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_ansi(false);
    match open_log_file(log_name) {
        Ok(log_file) => log_format
            .with_writer(io::stderr.and(Arc::new(log_file)))
            .init(),
        Err(open_error) => {
            log_format.with_writer(io::stderr).init();
            tracing::warn!("no log file is kept: {open_error}");
        }
    }
}

pub fn log_panics() {
    std::panic::set_hook(Box::new(|panic| {
        tracing::error!(
            "the compositor panicked: {panic}\n{}",
            Backtrace::force_capture()
        );
    }));
}

pub fn runtime_directory() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}
