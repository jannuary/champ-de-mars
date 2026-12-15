use std::{
    fs::OpenOptions,
    io,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, ExitStatus},
    time::{Duration, Instant, SystemTime},
};

use crate::{graphical_session, logind::end_with_the_compositor};

pub const OPEN_APPS_FILE_FLAG: &str = "--open-apps-file";
pub const STARTUP_COMMAND_SEPARATOR: &str = "--";
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
const HEARTBEAT_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const LONGEST_SILENCE_OF_A_RESPONDING_COMPOSITOR: Duration = Duration::from_secs(10);
const SHORTEST_RUN_WORTH_RESTARTING: Duration = Duration::from_secs(30);
const PANIC_EXIT_CODE: i32 = 101;
const SIGNALS_ASKING_TO_END: [i32; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

fn crashed(status: ExitStatus) -> bool {
    match status.signal() {
        Some(signal) => !SIGNALS_ASKING_TO_END.contains(&signal),
        None => status.code() == Some(PANIC_EXIT_CODE),
    }
}

fn open_apps_file() -> PathBuf {
    let runtime_directory = crate::logging::runtime_directory();
    runtime_directory.join(format!("champ-de-mars-open-apps-{}", std::process::id()))
}

fn without_startup_command(arguments: &[String]) -> &[String] {
    let flags_end = arguments
        .iter()
        .position(|argument| argument == STARTUP_COMMAND_SEPARATOR)
        .unwrap_or(arguments.len());
    &arguments[..flags_end]
}

pub fn show_the_compositor_responds(open_apps_file: &Path) {
    let touched = OpenOptions::new()
        .create(true)
        .append(true)
        .open(open_apps_file)
        .and_then(|file| file.set_modified(SystemTime::now()));
    if let Err(touch_error) = touched {
        tracing::warn!("failed to show that the compositor responds: {touch_error}");
    }
}

fn wait_ending_a_compositor_that_hangs(
    compositor: &mut Child,
    open_apps_file: &Path,
) -> io::Result<ExitStatus> {
    let mut last_heartbeat = None;
    let mut last_sign_of_life = Instant::now();
    loop {
        if let Some(status) = compositor.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(HEARTBEAT_CHECK_INTERVAL);
        let heartbeat = std::fs::metadata(open_apps_file)
            .and_then(|metadata| metadata.modified())
            .ok();
        if heartbeat != last_heartbeat {
            last_heartbeat = heartbeat;
            last_sign_of_life = Instant::now();
            continue;
        }
        if last_sign_of_life.elapsed() < LONGEST_SILENCE_OF_A_RESPONDING_COMPOSITOR {
            continue;
        }
        tracing::error!("the compositor stopped responding, ending it");
        // SAFETY: the process is a child that has not been waited for, so its id is still its own.
        unsafe { libc::kill(compositor.id() as libc::pid_t, libc::SIGABRT) };
        last_sign_of_life = Instant::now();
    }
}

fn run_compositor(arguments: &[String], open_apps_file: &Path) -> io::Result<ExitStatus> {
    let program = std::env::args_os().next().unwrap_or_default();
    let mut compositor = Command::new(program);
    compositor
        .arg(OPEN_APPS_FILE_FLAG)
        .arg(open_apps_file)
        .args(arguments);
    end_with_the_compositor(&mut compositor);
    wait_ending_a_compositor_that_hangs(&mut compositor.spawn()?, open_apps_file)
}

fn exit_code_of(status: ExitStatus) -> ExitCode {
    match status.success() {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    }
}

pub fn keep_compositor_running(arguments: &[String], is_login_session: bool) -> ExitCode {
    // Only the compositor restarts itself on SIGUSR1 and recovers from SIGABRT, so asking
    // every process of this name to do so must not end the process that keeps it running.
    // SAFETY: the disposition is process-wide and no signal handler can race it here.
    unsafe {
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
        libc::signal(libc::SIGABRT, libc::SIG_IGN);
    }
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
