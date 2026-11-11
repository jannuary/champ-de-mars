use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    desktop::Window,
    output::Output,
    reexports::{
        wayland_protocols::ext::{
            image_capture_source::v1::server::{
                ext_foreign_toplevel_image_capture_source_manager_v1::{
                    self, ExtForeignToplevelImageCaptureSourceManagerV1,
                },
                ext_image_capture_source_v1::{self, ExtImageCaptureSourceV1},
                ext_output_image_capture_source_manager_v1::{
                    self, ExtOutputImageCaptureSourceManagerV1,
                },
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_cursor_session_v1::{
                    self, ExtImageCopyCaptureCursorSessionV1,
                },
                ext_image_copy_capture_frame_v1::{
                    self, ExtImageCopyCaptureFrameV1, FailureReason,
                },
                ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1, Options},
                ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::wl_buffer::WlBuffer,
        },
    },
    utils::{Physical, Rectangle, Size},
};

use crate::{
    screencopy::{CaptureFrame, OFFERED_FORMAT, PendingScreencopy, buffer_fits_region},
    state::{Desktop, client_is_outside_any_sandbox},
};

const MANAGER_VERSION: u32 = 1;

#[derive(Clone)]
pub enum CaptureSubject {
    WholeOutput(Output),
    OnlyWindow(Window),
}

pub struct CaptureSource(Option<CaptureSubject>);

pub struct CaptureSession {
    subject: Option<CaptureSubject>,
    draws_cursor: bool,
    has_captured_a_frame: AtomicBool,
}

pub struct CaptureFrameState {
    session: ExtImageCopyCaptureSessionV1,
    buffer: Mutex<Option<WlBuffer>>,
    capture_was_asked: AtomicBool,
}

pub struct CursorCaptureSession {
    capture_session_exists: AtomicBool,
}

pub fn advertise_image_copy_capture(display_handle: &DisplayHandle) {
    display_handle
        .create_global::<Desktop, ExtOutputImageCaptureSourceManagerV1, _>(MANAGER_VERSION, ());
    display_handle.create_global::<Desktop, ExtImageCopyCaptureManagerV1, _>(MANAGER_VERSION, ());
    display_handle.create_global::<Desktop, ExtForeignToplevelImageCaptureSourceManagerV1, _>(
        MANAGER_VERSION,
        (),
    );
}

impl GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Desktop {
    fn bind(
        _desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        data_init.init(manager, ());
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        _manager: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: ext_foreign_toplevel_image_capture_source_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        if let ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
            source,
            toplevel_handle,
        } = request
        {
            let subject = desktop
                .window_listed_as(&toplevel_handle)
                .map(CaptureSubject::OnlyWindow);
            data_init.init(source, CaptureSource(subject));
        }
    }
}

impl GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Desktop {
    fn bind(
        _desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ExtOutputImageCaptureSourceManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        data_init.init(manager, ());
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _manager: &ExtOutputImageCaptureSourceManagerV1,
        request: ext_output_image_capture_source_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        if let ext_output_image_capture_source_manager_v1::Request::CreateSource {
            source,
            output,
        } = request
        {
            let subject = Output::from_resource(&output).map(CaptureSubject::WholeOutput);
            data_init.init(source, CaptureSource(subject));
        }
    }
}

impl Dispatch<ExtImageCaptureSourceV1, CaptureSource> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _source: &ExtImageCaptureSourceV1,
        _request: ext_image_capture_source_v1::Request,
        _data: &CaptureSource,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
    }
}

impl GlobalDispatch<ExtImageCopyCaptureManagerV1, ()> for Desktop {
    fn bind(
        _desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ExtImageCopyCaptureManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        data_init.init(manager, ());
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Desktop {
    fn output_and_size_of(
        &self,
        subject: &CaptureSubject,
    ) -> Option<(Output, Size<i32, Physical>)> {
        match subject {
            CaptureSubject::WholeOutput(output) => {
                Some((output.clone(), self.output_size(output)?))
            }
            CaptureSubject::OnlyWindow(window) => {
                let monitor_index = self.monitor_index_holding(window)?;
                let output = self.monitors[monitor_index].output.clone();
                let scale = output.current_scale().fractional_scale();
                let size = window
                    .geometry()
                    .size
                    .to_f64()
                    .to_physical(scale)
                    .to_i32_round();
                Some((output, size))
            }
        }
    }

    fn tell_capture_session_what_buffers_it_needs(
        &self,
        session: &ExtImageCopyCaptureSessionV1,
        subject: Option<&CaptureSubject>,
    ) {
        let Some((_, size)) = subject.and_then(|subject| self.output_and_size_of(subject)) else {
            session.stopped();
            return;
        };
        session.buffer_size(size.w as u32, size.h as u32);
        session.shm_format(OFFERED_FORMAT);
        session.done();
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        manager: &ExtImageCopyCaptureManagerV1,
        request: ext_image_copy_capture_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        match request {
            ext_image_copy_capture_manager_v1::Request::CreateSession {
                session,
                source,
                options,
            } => {
                let Ok(options) = options.into_result() else {
                    manager.post_error(
                        ext_image_copy_capture_manager_v1::Error::InvalidOption,
                        "there is no such capture option",
                    );
                    return;
                };
                let subject = source
                    .data::<CaptureSource>()
                    .and_then(|source| source.0.clone());
                let session = data_init.init(
                    session,
                    CaptureSession {
                        subject: subject.clone(),
                        draws_cursor: options.contains(Options::PaintCursors),
                        has_captured_a_frame: AtomicBool::new(false),
                    },
                );
                desktop.tell_capture_session_what_buffers_it_needs(&session, subject.as_ref());
            }
            ext_image_copy_capture_manager_v1::Request::CreatePointerCursorSession {
                session,
                ..
            } => {
                data_init.init(
                    session,
                    CursorCaptureSession {
                        capture_session_exists: AtomicBool::new(false),
                    },
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, CursorCaptureSession> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        cursor_session: &ExtImageCopyCaptureCursorSessionV1,
        request: ext_image_copy_capture_cursor_session_v1::Request,
        data: &CursorCaptureSession,
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let ext_image_copy_capture_cursor_session_v1::Request::GetCaptureSession { session } =
            request
        else {
            return;
        };
        if data.capture_session_exists.swap(true, Ordering::Relaxed) {
            cursor_session.post_error(
                ext_image_copy_capture_cursor_session_v1::Error::DuplicateSession,
                "this cursor session already has a capture session",
            );
            return;
        }
        let session = data_init.init(
            session,
            CaptureSession {
                subject: None,
                draws_cursor: false,
                has_captured_a_frame: AtomicBool::new(false),
            },
        );
        session.stopped();
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, CaptureSession> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        session: &ExtImageCopyCaptureSessionV1,
        request: ext_image_copy_capture_session_v1::Request,
        _data: &CaptureSession,
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        if let ext_image_copy_capture_session_v1::Request::CreateFrame { frame } = request {
            data_init.init(
                frame,
                CaptureFrameState {
                    session: session.clone(),
                    buffer: Mutex::new(None),
                    capture_was_asked: AtomicBool::new(false),
                },
            );
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameState> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        frame: &ExtImageCopyCaptureFrameV1,
        request: ext_image_copy_capture_frame_v1::Request,
        data: &CaptureFrameState,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        match request {
            ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                if data.capture_was_asked.load(Ordering::Relaxed) {
                    frame.post_error(
                        ext_image_copy_capture_frame_v1::Error::AlreadyCaptured,
                        "this frame has already been captured",
                    );
                    return;
                }
                *data.buffer.lock().unwrap() = Some(buffer);
            }
            ext_image_copy_capture_frame_v1::Request::Capture => {
                desktop.capture_frame_for_session(frame, data)
            }
            _ => {}
        }
    }
}

impl Desktop {
    fn capture_frame_for_session(
        &mut self,
        frame: &ExtImageCopyCaptureFrameV1,
        frame_state: &CaptureFrameState,
    ) {
        if frame_state.capture_was_asked.swap(true, Ordering::Relaxed) {
            frame.post_error(
                ext_image_copy_capture_frame_v1::Error::AlreadyCaptured,
                "this frame has already been captured",
            );
            return;
        }
        let Some(buffer) = frame_state.buffer.lock().unwrap().clone() else {
            frame.post_error(
                ext_image_copy_capture_frame_v1::Error::NoBuffer,
                "capturing needs a buffer attached first",
            );
            return;
        };
        let Some(session) = frame_state.session.data::<CaptureSession>() else {
            frame.failed(FailureReason::Stopped);
            return;
        };
        let output_and_size = session
            .subject
            .as_ref()
            .and_then(|subject| self.output_and_size_of(subject));
        let Some((output, output_size)) = output_and_size else {
            frame_state.session.stopped();
            frame.failed(FailureReason::Stopped);
            return;
        };
        if !buffer_fits_region(&buffer, output_size) {
            self.tell_capture_session_what_buffers_it_needs(
                &frame_state.session,
                session.subject.as_ref(),
            );
            frame.failed(FailureReason::BufferConstraints);
            return;
        }
        let is_a_later_frame = session.has_captured_a_frame.swap(true, Ordering::Relaxed);
        self.pending_screencopies.push(PendingScreencopy {
            frame: CaptureFrame::ImageCopy(frame.clone()),
            buffer,
            output,
            only_window: match &session.subject {
                Some(CaptureSubject::OnlyWindow(window)) => Some(window.clone()),
                _ => None,
            },
            region: Rectangle::from_size(output_size),
            draws_cursor: session.draws_cursor,
            waits_for_new_frame: is_a_later_frame,
        });
        self.redraw_requested = true;
    }
}
