use std::{
    io,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    sync::atomic::{AtomicBool, AtomicI32, Ordering},
};

use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

use crate::{cursor::CursorTheme, custom_shortcuts::load_custom_shortcuts, state::Desktop};

const RESTART_REQUEST: libc::c_int = libc::SIGUSR1;
const CRASH_RECOVERY_REQUEST: libc::c_int = libc::SIGABRT;
const NO_FILE_DESCRIPTOR: libc::c_int = -1;
const BYTES_TO_DRAIN: usize = 16;

static WAKE_FILE_DESCRIPTOR: AtomicI32 = AtomicI32::new(NO_FILE_DESCRIPTOR);
static RESTART_WAS_ASKED_FOR: AtomicBool = AtomicBool::new(false);
static ABORT_WAS_ASKED_FOR: AtomicBool = AtomicBool::new(false);
static ABORT_RECOVERY_IS_PENDING: AtomicBool = AtomicBool::new(false);

extern "C" fn ask_for_a_restart(signal_number: libc::c_int) {
    if signal_number == CRASH_RECOVERY_REQUEST {
        if ABORT_RECOVERY_IS_PENDING.swap(true, Ordering::Relaxed) {
            // The event loop has not recovered from the first abort, so it is stuck.
            // SAFETY: putting back the default handler and raising the signal is async-signal-safe.
            unsafe {
                libc::signal(CRASH_RECOVERY_REQUEST, libc::SIG_DFL);
                libc::kill(libc::getpid(), CRASH_RECOVERY_REQUEST);
            }
            return;
        }
        ABORT_WAS_ASKED_FOR.store(true, Ordering::Relaxed);
    }
    RESTART_WAS_ASKED_FOR.store(true, Ordering::Relaxed);
    let wake_file_descriptor = WAKE_FILE_DESCRIPTOR.load(Ordering::Relaxed);
    if wake_file_descriptor == NO_FILE_DESCRIPTOR {
        return;
    }
    let one_byte = 1u8;
    // SAFETY: writing one byte to the pipe made at startup, which outlives this handler.
    unsafe { libc::write(wake_file_descriptor, (&one_byte as *const u8).cast(), 1) };
}

fn wake_up_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut file_descriptors: [libc::c_int; 2] = [NO_FILE_DESCRIPTOR; 2];
    // SAFETY: the array has room for the two descriptors pipe2 writes.
    let made = unsafe {
        libc::pipe2(
            file_descriptors.as_mut_ptr(),
            libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if made != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 just made both descriptors, which nothing else owns yet.
    Ok(unsafe {
        (
            OwnedFd::from_raw_fd(file_descriptors[0]),
            OwnedFd::from_raw_fd(file_descriptors[1]),
        )
    })
}

pub fn restart_when_asked(loop_handle: &LoopHandle<'static, Desktop>) -> io::Result<()> {
    let (reader, writer) = wake_up_pipe()?;
    WAKE_FILE_DESCRIPTOR.store(writer.as_raw_fd(), Ordering::Relaxed);
    std::mem::forget(writer);

    for signal_number in [RESTART_REQUEST, CRASH_RECOVERY_REQUEST] {
        // SAFETY: the handler only sets atomic flags, writes to the pipe above and raises SIGABRT.
        let previous_handler = unsafe {
            libc::signal(
                signal_number,
                ask_for_a_restart as *const () as libc::sighandler_t,
            )
        };
        if previous_handler == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
    }

    loop_handle
        .insert_source(
            Generic::new(reader, Interest::READ, Mode::Level),
            |_, pipe, desktop| {
                let mut bytes = [0u8; BYTES_TO_DRAIN];
                // SAFETY: reading from the pipe this source owns.
                unsafe {
                    libc::read(
                        pipe.as_fd().as_raw_fd(),
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                    )
                };
                ABORT_RECOVERY_IS_PENDING.store(false, Ordering::Relaxed);
                if ABORT_WAS_ASKED_FOR.swap(false, Ordering::Relaxed) {
                    tracing::warn!(
                        "the compositor was sent SIGABRT, so it rebuilds its backend and keeps the apps open"
                    );
                }
                desktop.restart_requested |= RESTART_WAS_ASKED_FOR.swap(false, Ordering::Relaxed);
                Ok(PostAction::Continue)
            },
        )
        .map_err(|insert_error| io::Error::other(insert_error.to_string()))?;
    Ok(())
}

impl Desktop {
    pub fn reload_settings(&mut self) {
        self.cursor_theme = CursorTheme::load_from_settings();
        self.custom_shortcuts = load_custom_shortcuts();
    }

    // The old renderer's GL context, input devices and DRM lease state go away with its backend.
    pub fn forget_what_the_last_backend_made(&mut self) {
        self.closing_windows.clear();
        self.replay = None;
        self.rounded_corners = None;
        self.foreground_program = None;
        self.input_devices.clear();
        if let Some(mut leasing) = self.headset_leasing.take() {
            leasing.stop_offering_headsets();
        }
    }
}
