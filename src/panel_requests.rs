use std::{
    ffi::CString,
    fs::File,
    io::{BufRead, BufReader, ErrorKind},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use smithay::reexports::calloop::{
    LoopHandle,
    channel::{self, Event as ChannelEvent, Sender},
};

use crate::state::Desktop;

const REQUESTS_SUFFIX: &str = "requests";
const OWNER_ONLY_MODE: libc::mode_t = 0o600;
const REPLAY_ON_REQUEST: &str = "replay on";
const REPLAY_OFF_REQUEST: &str = "replay off";
const SCREENSHOT_REQUEST: &str = "screenshot";

fn make_fresh_fifo(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let c_path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: c_path is a valid NUL-terminated path that outlives the call.
    if unsafe { libc::mkfifo(c_path.as_ptr(), OWNER_ONLY_MODE) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn forward_requests(path: PathBuf, request_sender: Sender<String>) {
    loop {
        let fifo = match File::open(&path) {
            Ok(fifo) => fifo,
            Err(open_error) => {
                tracing::warn!("the panel can no longer ask for anything: {open_error}");
                return;
            }
        };
        for line in BufReader::new(fifo).lines() {
            match line {
                Ok(request) => {
                    if request_sender.send(request).is_err() {
                        return;
                    }
                }
                Err(read_error) => {
                    tracing::warn!("failed to read a request from the panel: {read_error}");
                    break;
                }
            }
        }
    }
}

pub fn listen_for_panel_requests(loop_handle: &LoopHandle<'static, Desktop>, desktop: &Desktop) {
    let Some(path) = desktop.runtime_state_path(REQUESTS_SUFFIX) else {
        return;
    };
    if let Err(fifo_error) = make_fresh_fifo(&path) {
        tracing::warn!("the panel can't ask for anything: {fifo_error}");
        return;
    }
    let (request_sender, request_receiver) = channel::channel::<String>();
    let inserted = loop_handle.insert_source(request_receiver, |event, _, desktop| {
        if let ChannelEvent::Msg(request) = event {
            desktop.do_what_panel_asked(&request);
        }
    });
    if let Err(insert_error) = inserted {
        tracing::warn!("the panel can't ask for anything: {insert_error}");
        return;
    }
    std::thread::spawn(move || forward_requests(path, request_sender));
}

impl Desktop {
    fn do_what_panel_asked(&mut self, request: &str) {
        match request {
            REPLAY_ON_REQUEST => self.set_replay_buffer_on(true),
            REPLAY_OFF_REQUEST => self.set_replay_buffer_on(false),
            SCREENSHOT_REQUEST => self.open_capture_controls(),
            _ => tracing::warn!("the panel asked for something unknown: {request}"),
        }
    }
}
