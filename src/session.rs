use std::{cell::RefCell, error::Error, path::PathBuf, rc::Rc, time::Duration};

use smithay::{
    backend::{
        allocator::{
            Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, GbmBufferedSurface},
        egl::{EGLContext, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{Bind, damage::OutputDamageTracker, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{all_gpus, primary_gpu},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Device as ControlDevice, ModeTypeFlags, connector, crtc},
        input::Libinput,
        rustix::fs::OFlags,
    },
    utils::{DeviceFd, Transform},
};

use crate::{
    render::{advertise_dmabuf_support, render_desktop, send_frame_callbacks},
    state::{AfterDispatch, Desktop},
};

const SCANOUT_COLOR_FORMATS: [Fourcc; 2] = [Fourcc::Argb8888, Fourcc::Abgr8888];
const OUTPUT_ORIGIN: (i32, i32) = (0, 0);
const MILLIHERTZ_PER_HERTZ: f64 = 1000.0;
const FALLBACK_REFRESH_MILLIHERTZ: f64 = 60_000.0;
const NO_USER_DATA: () = ();

type ScanoutSurface = GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>;

struct SessionBackend {
    drm_device: DrmDevice,
    scanout_surface: ScanoutSurface,
    renderer: GlesRenderer,
    damage_tracker: OutputDamageTracker,
    output: Output,
    libinput_context: Libinput,
    loop_handle: LoopHandle<'static, Desktop>,
    session_is_active: bool,
    page_flip_is_pending: bool,
    idle_frame_callback_is_scheduled: bool,
}

struct ConnectedDisplay {
    connector: connector::Info,
    crtc: crtc::Handle,
    mode: Mode,
    drm_mode: smithay::reexports::drm::control::Mode,
}

pub fn start(
    event_loop: &EventLoop<'static, Desktop>,
    desktop: &mut Desktop,
) -> Result<AfterDispatch, Box<dyn Error>> {
    let (mut session, session_notifier) = LibSeatSession::new()?;
    desktop.session = Some(session.clone());

    let gpu_path = find_gpu_path(&session.seat())?;
    let open_flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
    let gpu_fd = session.open(&gpu_path, open_flags).map_err(|open_error| {
        format!(
            "failed to open {}: {open_error}. Another program such as kmscon may own this virtual terminal's display",
            gpu_path.display()
        )
    })?;
    let drm_device_fd = DrmDeviceFd::new(DeviceFd::from(gpu_fd));
    let (mut drm_device, drm_notifier) = DrmDevice::new(drm_device_fd.clone(), true)?;
    let gbm_device = GbmDevice::new(drm_device_fd.clone())?;

    // SAFETY: the GBM device outlives the renderer because both live in the session backend for the whole run.
    let egl_display = unsafe { EGLDisplay::new(gbm_device.clone())? };
    let egl_context = EGLContext::new(&egl_display)?;
    // SAFETY: the EGL context was created just above and is only used from this thread.
    let renderer = unsafe { GlesRenderer::new(egl_context)? };
    advertise_dmabuf_support(desktop, &renderer);

    let connected_display = find_connected_display(&drm_device_fd)?;
    let drm_surface = drm_device.create_surface(
        connected_display.crtc,
        connected_display.drm_mode,
        &[connected_display.connector.handle()],
    )?;
    let allocator = GbmAllocator::new(
        gbm_device,
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let scanout_surface = GbmBufferedSurface::new(
        drm_surface,
        allocator,
        &SCANOUT_COLOR_FORMATS,
        renderer
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .copied(),
    )?;

    let output = create_output(desktop, &connected_display);
    let damage_tracker = OutputDamageTracker::from_output(&output);

    let mut libinput_context =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput_context
        .udev_assign_seat(&session.seat())
        .map_err(|()| "failed to assign the seat to libinput")?;

    let loop_handle = event_loop.handle();
    let backend = Rc::new(RefCell::new(SessionBackend {
        drm_device,
        scanout_surface,
        renderer,
        damage_tracker,
        output,
        libinput_context: libinput_context.clone(),
        loop_handle: loop_handle.clone(),
        session_is_active: true,
        page_flip_is_pending: false,
        idle_frame_callback_is_scheduled: false,
    }));

    loop_handle.insert_source(
        LibinputInputBackend::new(libinput_context),
        |input_event: InputEvent<LibinputInputBackend>, _, desktop| {
            desktop.process_input_event(input_event)
        },
    )?;

    let backend_for_page_flips = backend.clone();
    loop_handle.insert_source(drm_notifier, move |drm_event, _, desktop| match drm_event {
        DrmEvent::VBlank(_) => handle_page_flip(&backend_for_page_flips, desktop),
        DrmEvent::Error(drm_error) => tracing::error!("DRM error: {drm_error}"),
    })?;

    let backend_for_session_events = backend.clone();
    loop_handle.insert_source(session_notifier, move |session_event, _, desktop| {
        match session_event {
            SessionEvent::PauseSession => backend_for_session_events.borrow_mut().pause(),
            SessionEvent::ActivateSession => {
                backend_for_session_events.borrow_mut().resume();
                desktop.redraw_requested = true;
            }
        }
    })?;

    Ok(Box::new(move |desktop| {
        redraw_when_requested(&backend, desktop)
    }))
}

fn find_gpu_path(seat_name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let primary_gpu_path = primary_gpu(seat_name)?;
    let first_gpu_path = || all_gpus(seat_name).ok()?.into_iter().next();
    primary_gpu_path
        .or_else(first_gpu_path)
        .ok_or_else(|| "no GPU found on this seat".into())
}

fn find_connected_display(drm_device_fd: &DrmDeviceFd) -> Result<ConnectedDisplay, Box<dyn Error>> {
    let resources = drm_device_fd.resource_handles()?;
    let connector = resources
        .connectors()
        .iter()
        .filter_map(|handle| drm_device_fd.get_connector(*handle, true).ok())
        .find(|connector| connector.state() == connector::State::Connected)
        .ok_or("no connected display found")?;

    let drm_mode = *connector
        .modes()
        .iter()
        .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| connector.modes().first())
        .ok_or("the connected display reports no modes")?;

    let crtc = connector
        .encoders()
        .iter()
        .filter_map(|encoder| drm_device_fd.get_encoder(*encoder).ok())
        .flat_map(|encoder| resources.filter_crtcs(encoder.possible_crtcs()))
        .next()
        .ok_or("no CRTC can drive the connected display")?;

    Ok(ConnectedDisplay {
        connector,
        crtc,
        mode: Mode::from(drm_mode),
        drm_mode,
    })
}

fn create_output(desktop: &mut Desktop, connected_display: &ConnectedDisplay) -> Output {
    let connector = &connected_display.connector;
    let (width_millimeters, height_millimeters) = connector.size().unwrap_or((0, 0));
    let output = Output::new(
        format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        ),
        PhysicalProperties {
            size: (width_millimeters as i32, height_millimeters as i32).into(),
            subpixel: Subpixel::Unknown,
            make: "champ-de-mars".to_string(),
            model: "session".to_string(),
        },
    );
    output.create_global::<Desktop>(&desktop.display_handle);
    output.change_current_state(
        Some(connected_display.mode),
        Some(Transform::Normal),
        None,
        Some(OUTPUT_ORIGIN.into()),
    );
    output.set_preferred(connected_display.mode);
    desktop.space.map_output(&output, OUTPUT_ORIGIN);
    output
}

fn handle_page_flip(backend: &Rc<RefCell<SessionBackend>>, desktop: &mut Desktop) {
    {
        let mut backend = backend.borrow_mut();
        if let Err(flip_error) = backend.scanout_surface.frame_submitted() {
            tracing::warn!("failed to finish page flip: {flip_error}");
        }
        backend.page_flip_is_pending = false;
        send_frame_callbacks(desktop, &backend.output);
    }
    redraw_when_requested(backend, desktop);
}

fn redraw_when_requested(backend: &Rc<RefCell<SessionBackend>>, desktop: &mut Desktop) {
    let mut backend_ref = backend.borrow_mut();
    let redraw_is_blocked = backend_ref.page_flip_is_pending || !backend_ref.session_is_active;
    if !desktop.redraw_requested || redraw_is_blocked {
        return;
    }
    desktop.redraw_requested = false;

    match backend_ref.render_and_queue_frame(desktop) {
        Ok(true) => backend_ref.page_flip_is_pending = true,
        Ok(false) => schedule_idle_frame_callbacks(backend, &mut backend_ref),
        Err(render_error) => tracing::warn!("failed to render frame: {render_error}"),
    }
}

fn schedule_idle_frame_callbacks(
    backend: &Rc<RefCell<SessionBackend>>,
    backend_ref: &mut SessionBackend,
) {
    if backend_ref.idle_frame_callback_is_scheduled {
        return;
    }
    backend_ref.idle_frame_callback_is_scheduled = true;

    let backend = backend.clone();
    let scheduled = backend_ref.loop_handle.insert_source(
        Timer::from_duration(backend_ref.frame_interval()),
        move |_, _, desktop| {
            let mut backend = backend.borrow_mut();
            backend.idle_frame_callback_is_scheduled = false;
            send_frame_callbacks(desktop, &backend.output);
            TimeoutAction::Drop
        },
    );
    if let Err(schedule_error) = scheduled {
        tracing::warn!("failed to schedule frame callbacks: {schedule_error}");
    }
}

impl SessionBackend {
    fn pause(&mut self) {
        self.session_is_active = false;
        self.page_flip_is_pending = false;
        self.libinput_context.suspend();
        self.drm_device.pause();
    }

    fn resume(&mut self) {
        if let Err(resume_error) = self.libinput_context.resume() {
            tracing::error!("failed to resume libinput: {resume_error:?}");
        }
        if let Err(activate_error) = self.drm_device.activate(false) {
            tracing::error!("failed to reactivate the display: {activate_error}");
        }
        self.scanout_surface.reset_buffers();
        self.session_is_active = true;
    }

    fn frame_interval(&self) -> Duration {
        let refresh_millihertz = self
            .output
            .current_mode()
            .map_or(FALLBACK_REFRESH_MILLIHERTZ, |mode| mode.refresh as f64);
        Duration::from_secs_f64(MILLIHERTZ_PER_HERTZ / refresh_millihertz)
    }

    fn render_and_queue_frame(&mut self, desktop: &mut Desktop) -> Result<bool, Box<dyn Error>> {
        let (mut dmabuf, buffer_age) = self.scanout_surface.next_buffer()?;
        let mut framebuffer = self.renderer.bind(&mut dmabuf)?;
        let render_result = render_desktop(
            desktop,
            &self.output,
            &mut self.renderer,
            &mut framebuffer,
            buffer_age as usize,
            &mut self.damage_tracker,
        )
        .map_err(|render_error| format!("{render_error:?}"))?;

        let Some(damage) = render_result.damage.cloned() else {
            return Ok(false);
        };
        let sync_point = render_result.sync.clone();
        drop(framebuffer);
        self.scanout_surface
            .queue_buffer(Some(sync_point), Some(damage), NO_USER_DATA)?;
        Ok(true)
    }
}
