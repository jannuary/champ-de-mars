//! Rootless X11 support, delegated to xwayland-satellite.
//!
//! champ-de-mars owns the X11 sockets, so `DISPLAY` is valid before the first
//! X11 app starts, and spawns `xwayland-satellite` against them. Everything
//! else — the X11 window manager, clipboard synchronisation, scaling and title
//! bars — lives in satellite, and X11 windows reach the compositor as ordinary
//! xdg_toplevels.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, OwnedFd, RawFd},
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use smithay::{
    desktop::Window,
    reexports::{calloop, wayland_server::Resource},
    wayland::seat::WaylandFocus,
};

use crate::{logind::end_with_the_compositor, state::Desktop};

const SATELLITE_PROGRAM: &str = "xwayland-satellite";
const SATELLITE_PROGRAM_VARIABLE: &str = "CHAMP_DE_MARS_XWAYLAND_SATELLITE";
const X11_SOCKET_DIRECTORY: &str = "/tmp/.X11-unix";
const TMP_DIRECTORY: &str = "/tmp";
const FIRST_DISPLAY_NUMBER: u32 = 0;
const DISPLAY_NUMBERS_TO_TRY: u32 = 50;
const LOCK_FILE_READ_LIMIT: u64 = 16;
const SATELLITE_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const SATELLITE_PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The X11 sockets this compositor listens on, removed when it stops.
pub struct X11Display {
    /// The display name, including the leading colon, as in `:0`.
    pub name: String,
    listeners: Vec<OwnedFd>,
    socket_path: PathBuf,
    lock_path: PathBuf,
}

impl X11Display {
    pub fn open() -> io::Result<Self> {
        ensure_socket_directory()?;

        let last_display_number = FIRST_DISPLAY_NUMBER + DISPLAY_NUMBERS_TO_TRY - 1;
        let mut last_error = None;
        for display_number in FIRST_DISPLAY_NUMBER..=last_display_number {
            let lock_path = PathBuf::from(format!("{TMP_DIRECTORY}/.X{display_number}-lock"));
            match create_lock_file(&lock_path) {
                Ok(()) => {}
                Err(lock_error) if lock_error.kind() == ErrorKind::AlreadyExists => {
                    if !take_over_stale_lock(&lock_path, display_number) {
                        continue;
                    }
                    match create_lock_file(&lock_path) {
                        Ok(()) => {}
                        Err(_) => continue,
                    }
                }
                Err(lock_error) => return Err(lock_error),
            }

            match bind_display_sockets(display_number) {
                Ok((listeners, socket_path)) => {
                    return Ok(Self {
                        name: format!(":{display_number}"),
                        listeners,
                        socket_path,
                        lock_path,
                    });
                }
                Err(bind_error) => {
                    let _ = fs::remove_file(&lock_path);
                    last_error = Some(bind_error);
                }
            }
        }

        Err(last_error
            .unwrap_or_else(|| io::Error::other("no free X11 display after trying 50 of them")))
    }

    fn listener_fds(&self) -> impl Iterator<Item = RawFd> + '_ {
        self.listeners.iter().map(AsRawFd::as_raw_fd)
    }
}

impl Drop for X11Display {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
        let _ = fs::remove_file(&self.lock_path);
    }
}

impl Desktop {
    pub fn start_xwayland(&mut self) {
        let satellite_program = satellite_program();
        if !satellite_accepts_listenfds(&satellite_program) {
            tracing::warn!(
                "X11 apps won't run: {} is missing or doesn't support -listenfd; install xwayland-satellite 0.8 or newer",
                satellite_program.to_string_lossy()
            );
            self.finish_startup();
            return;
        }

        let (exit_sender, exit_channel) = calloop::channel::channel();
        let inserted = self
            .loop_handle
            .insert_source(exit_channel, |event, _, desktop| {
                if let calloop::channel::Event::Msg(()) = event {
                    desktop.stop_xwayland("xwayland-satellite exited");
                }
            });
        if let Err(insert_error) = inserted {
            tracing::warn!(
                "X11 apps won't run: failed to watch xwayland-satellite: {insert_error}"
            );
            self.finish_startup();
            return;
        }

        match X11Display::open() {
            Ok(x11_display) => {
                match spawn_xwayland_satellite(
                    &satellite_program,
                    &self.socket_name,
                    &x11_display,
                    exit_sender,
                ) {
                    Ok(satellite_pid) => {
                        tracing::info!(
                            "X11 apps run on DISPLAY={} through xwayland-satellite",
                            x11_display.name
                        );
                        self.x11_client_pid = Some(satellite_pid);
                        self.x11_display = Some(x11_display.name.clone());
                        self.x11_sockets = Some(x11_display);
                    }
                    Err(spawn_error) => tracing::warn!(
                        "X11 apps won't run: failed to start {}: {spawn_error}",
                        satellite_program.to_string_lossy()
                    ),
                }
            }
            Err(socket_error) => {
                tracing::warn!("X11 apps won't run: failed to open the X11 sockets: {socket_error}")
            }
        }
        self.finish_startup();
    }

    fn stop_xwayland(&mut self, reason: &str) {
        if self.x11_sockets.take().is_some() {
            tracing::warn!("X11 apps won't run any more: {reason}");
            self.x11_display = None;
            self.x11_client_pid = None;
        }
    }
}

pub fn window_is_served_by_x11(desktop: &Desktop, window: &Window) -> bool {
    let Some(x11_client_pid) = desktop.x11_client_pid else {
        return false;
    };
    window
        .wl_surface()
        .and_then(|surface| surface.client())
        .and_then(|client| client.get_credentials(&desktop.display_handle).ok())
        .is_some_and(|credentials| credentials.pid as u32 == x11_client_pid)
}

fn satellite_program() -> OsString {
    env::var_os(SATELLITE_PROGRAM_VARIABLE).unwrap_or_else(|| OsString::from(SATELLITE_PROGRAM))
}

fn satellite_accepts_listenfds(program: &OsStr) -> bool {
    let mut command = Command::new(program);
    command
        .args([":0", "--test-listenfd-support"])
        .env_remove("DISPLAY")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let deadline = Instant::now() + SATELLITE_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(SATELLITE_PROBE_POLL_INTERVAL);
            }
            Ok(None) => {
                tracing::warn!(
                    "{} did not answer the -listenfd check within {} seconds",
                    program.to_string_lossy(),
                    SATELLITE_PROBE_TIMEOUT.as_secs()
                );
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Err(probe_error) => {
                tracing::warn!(
                    "failed to check whether {} supports -listenfd: {probe_error}",
                    program.to_string_lossy()
                );
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn spawn_xwayland_satellite(
    program: &OsStr,
    wayland_display: &OsStr,
    x11_display: &X11Display,
    exit_sender: calloop::channel::Sender<()>,
) -> io::Result<u32> {
    let mut command = Command::new(program);
    command
        .arg(&x11_display.name)
        .env("WAYLAND_DISPLAY", wayland_display)
        .env_remove("DISPLAY")
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());

    let listener_fds: Vec<RawFd> = x11_display.listener_fds().collect();
    for fd in &listener_fds {
        command.arg("-listenfd").arg(fd.to_string());
    }

    end_with_the_compositor(&mut command);
    unsafe {
        command.pre_exec(move || {
            for fd in &listener_fds {
                // SAFETY: the descriptors belong to the listeners, which outlive the spawn.
                if libc::fcntl(*fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }

    let mut child = command.spawn()?;
    let satellite_pid = child.id();
    std::thread::spawn(move || {
        match child.wait() {
            Ok(status) => tracing::warn!("xwayland-satellite exited with {status}"),
            Err(wait_error) => tracing::warn!("failed to watch xwayland-satellite: {wait_error}"),
        }
        let _ = exit_sender.send(());
    });
    Ok(satellite_pid)
}

fn ensure_socket_directory() -> io::Result<()> {
    match DirBuilder::new().mode(0o1777).create(X11_SOCKET_DIRECTORY) {
        Ok(()) => {
            // The mode given to mkdir is masked by the umask, and other X
            // clients must be able to connect to the sockets inside.
            fs::set_permissions(X11_SOCKET_DIRECTORY, fs::Permissions::from_mode(0o1777))
        }
        Err(create_error) if create_error.kind() == ErrorKind::AlreadyExists => {
            check_socket_directory_permissions()
        }
        Err(create_error) => Err(create_error),
    }
}

fn check_socket_directory_permissions() -> io::Result<()> {
    let directory = fs::symlink_metadata(X11_SOCKET_DIRECTORY)?;
    let temporary = fs::symlink_metadata(TMP_DIRECTORY)?;
    // SAFETY: getuid has no preconditions.
    let our_uid = unsafe { libc::getuid() };

    if !directory.is_dir() {
        return Err(io::Error::other(format!(
            "{X11_SOCKET_DIRECTORY} is not a directory"
        )));
    }
    if directory.uid() != temporary.uid() && directory.uid() != our_uid {
        return Err(io::Error::other(format!(
            "{X11_SOCKET_DIRECTORY} is owned by another user"
        )));
    }
    let is_world_writable = directory.mode() & 0o002 != 0;
    let has_the_sticky_bit = directory.mode() & 0o1000 != 0;
    if !is_world_writable || !has_the_sticky_bit {
        return Err(io::Error::other(format!(
            "{X11_SOCKET_DIRECTORY} is not a sticky world-writable directory"
        )));
    }
    Ok(())
}

fn take_over_stale_lock(lock_path: &Path, display_number: u32) -> bool {
    let Ok(lock_file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(lock_path)
    else {
        return false;
    };
    let Ok(metadata) = lock_file.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    let mut contents = String::new();
    let mut limited_lock_file = lock_file.take(LOCK_FILE_READ_LIMIT);
    if limited_lock_file.read_to_string(&mut contents).is_err() {
        return false;
    }
    let Ok(pid) = contents.trim().parse::<i32>() else {
        return false;
    };
    if pid <= 0 {
        return false;
    }

    // SAFETY: signal 0 only checks that the process exists, it doesn't touch it.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return false;
    }
    if io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
        return false;
    }

    tracing::debug!("taking over stale X11 display :{display_number} from process {pid}");
    let _ = fs::remove_file(lock_path);
    true
}

fn create_lock_file(lock_path: &Path) -> io::Result<()> {
    let mut lock_file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o444)
        .open(lock_path)
    {
        Ok(lock_file) => lock_file,
        Err(open_error) if open_error.kind() == ErrorKind::AlreadyExists => {
            return Err(open_error);
        }
        Err(open_error) => return Err(open_error),
    };
    let written =
        writeln!(lock_file, "{:>10}", std::process::id()).and_then(|()| lock_file.flush());
    if let Err(write_error) = written {
        drop(lock_file);
        let _ = fs::remove_file(lock_path);
        return Err(write_error);
    }
    Ok(())
}

fn bind_display_sockets(display_number: u32) -> io::Result<(Vec<OwnedFd>, PathBuf)> {
    let socket_path = PathBuf::from(format!("{X11_SOCKET_DIRECTORY}/X{display_number}"));
    let _ = fs::remove_file(&socket_path);

    #[cfg(target_os = "linux")]
    let abstract_listener = Some(OwnedFd::from(bind_abstract_socket(display_number)?));
    #[cfg(not(target_os = "linux"))]
    let abstract_listener = None;
    let path_listener = OwnedFd::from(bind_unix_socket(&socket_path)?);
    let listeners = abstract_listener
        .into_iter()
        .chain([path_listener])
        .collect();

    Ok((listeners, socket_path))
}

fn bind_unix_socket(socket_path: &Path) -> io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::net::{SocketAddr, UnixListener};
    let address = SocketAddr::from_pathname(socket_path)?;
    UnixListener::bind_addr(&address)
}

#[cfg(target_os = "linux")]
fn bind_abstract_socket(display_number: u32) -> io::Result<std::os::unix::net::UnixListener> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    let name = format!("{X11_SOCKET_DIRECTORY}/X{display_number}");
    let address = SocketAddr::from_abstract_name(name)?;
    UnixListener::bind_addr(&address)
}
