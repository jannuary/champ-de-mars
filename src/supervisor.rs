use std::{
    io,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, ExitStatus},
    time::{Duration, Instant},
};

use crate::{graphical_session, logind::end_with_the_compositor};

pub const OPEN_APPS_FILE_FLAG: &str = "--open-apps-file";
pub const STARTUP_COMMAND_SEPARATOR: &str = "--";
const SHORTEST_RUN_WORTH_RESTARTING: Duration = Duration::from_secs(10);
const PANIC_EXIT_CODE: i32 = 101;
const SIGNALS_ASKING_TO_END: [i32; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

fn crashed(status: ExitStatus) -> bool {
    match status.signal() {
        Some(signal) => !SIGNALS_ASKING_TO_END.contains(&signal),
        None => status.code() == Some(PANIC_EXIT_CODE),
    }
}

fn open_apps_file() -> PathBuf {
    let runtime_directory = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    runtime_directory.join(format!("champ-de-mars-open-apps-{}", std::process::id()))
}

fn without_startup_command(arguments: &[String]) -> &[String] {
    let flags_end = arguments
        .iter()
        .position(|argument| argument == STARTUP_COMMAND_SEPARATOR)
        .unwrap_or(arguments.len());
    &arguments[..flags_end]
}

fn run_compositor(arguments: &[String], open_apps_file: &Path) -> io::Result<ExitStatus> {
    let program = std::env::args_os().next().unwrap_or_default();
    let mut compositor = Command::new(program);
    compositor
        .arg(OPEN_APPS_FILE_FLAG)
        .arg(open_apps_file)
        .args(arguments);
    end_with_the_compositor(&mut compositor);
    compositor.status()
}

fn exit_code_of(status: ExitStatus) -> ExitCode {
    match status.success() {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    }
}

pub fn keep_compositor_running(arguments: &[String], is_login_session: bool) -> ExitCode {
    let open_apps_file = open_apps_file();
    let _ = std::fs::remove_file(&open_apps_file);
    let mut arguments = arguments;
    let exit_code = loop {
        let started_at = Instant::now();
        let status = match run_compositor(arguments, &open_apps_file) {
            Ok(status) => status,
            Err(start_error) => {
                tracing::error!("failed to start the compositor: {start_error}");
                break ExitCode::FAILURE;
            }
        };
        if is_login_session {
            graphical_session::stop();
        }
        if !crashed(status) {
            break exit_code_of(status);
        }
        if started_at.elapsed() < SHORTEST_RUN_WORTH_RESTARTING {
            tracing::error!("the compositor crashed right after starting ({status}), giving up");
            break ExitCode::FAILURE;
        }
        tracing::error!("the compositor crashed ({status}), starting it again");
        arguments = without_startup_command(arguments);
    };
    let _ = std::fs::remove_file(&open_apps_file);
    exit_code
}
