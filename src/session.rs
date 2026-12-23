use std::{
    cell::RefCell,
    collections::VecDeque,
    error::Error,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{
            Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, VrrSupport,
            compositor::{DrmCompositor, FrameFlags, PrimaryPlaneElement},
            exporter::gbm::GbmFramebufferExporter,
        },
        egl::{EGLContext, EGLDisplay},
        input::{InputEvent, KeyState, KeyboardKeyEvent},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::gles::GlesRenderer,
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu},
    },
    delegate_drm_lease,
    output::{Mode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::{
        calloop::{
            LoopHandle, RegistrationToken,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Device as ControlDevice, ModeTypeFlags, connector, crtc},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::{DeviceFd, Logical, Point, Transform},
    wayland::drm_lease::{
        DrmLease, DrmLeaseBuilder, DrmLeaseHandler, DrmLeaseRequest, DrmLeaseState, LeaseRejected,
    },
};

use crate::{
    frame_stats::FrameStats,
    gamma_control::GammaRamps,
    monitor_config::{
        ModeSetting, MonitorConfiguration, configuration_for, read_gnome_monitor_configurations,
    },
    output_management::{DisplayMode, DisplayUse, KnownDisplay},
    panel::refresh_panel_styles,
    render::{advertise_dmabuf_support, clear_color, desktop_elements, send_frame_callbacks},
    screencopy::{ScreencopyMoment, complete_pending_screencopies},
    screenshot::{freeze_screen_if_requested, save_pending_screenshot},
    state::Desktop,
    workspace_protocol::sync_workspace_protocol,
};

const SCANOUT_COLOR_FORMATS: [Fourcc; 4] = [
    Fourcc::Argb8888,
    Fourcc::Abgr8888,
    Fourcc::Xrgb8888,
    Fourcc::Xbgr8888,
];
const OUTPUT_ORIGIN: (i32, i32) = (0, 0);
const UNSCALED: f64 = 1.0;
const MILLIHERTZ_PER_HERTZ: f64 = 1000.0;
const FALLBACK_REFRESH_MILLIHERTZ: f64 = 60_000.0;
const NO_USER_DATA: () = ();
const NON_DESKTOP_PROPERTY: &[u8] = b"non-desktop";
const NON_DESKTOP_PROPERTY_SET: u64 = 1;
const WAYS_TO_PUT_A_FRAME_ON_SCREEN: FrameFlags = FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT
    .union(FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY)
    .union(FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT)
    .union(FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT);
const MAX_FRAMES_IN_FLIGHT: usize = 2;
const ONLY_KEY_PRESSED_ON_SEAT: u32 = 1;
const NO_KEY_PRESSED_ON_SEAT: u32 = 0;

type ScanoutSurface =
    DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

pub struct SessionBackend {
    drm_device: DrmDevice,
    drm_device_fd: DrmDeviceFd,
    gbm_device: GbmDevice<DrmDeviceFd>,
    renderer: GlesRenderer,
    displays: Vec<SessionDisplay>,
    libinput_context: Libinput,
    loop_handle: LoopHandle<'static, Desktop>,
    session_is_active: bool,
}

struct FramePresentation {
    feedback: smithay::desktop::utils::OutputPresentationFeedback,
    queued_frame_hides_desktop: bool,
}

struct SessionDisplay {
    name: String,
    crtc: crtc::Handle,
    connector: connector::Handle,
    drm_mode: smithay::reexports::drm::control::Mode,
    output_global: GlobalId,
    scanout_surface: ScanoutSurface,
    output: Output,
    needs_redraw: bool,
    page_flip_is_pending: bool,
    frame_is_queued: bool,
    pending_presentations: VecDeque<FramePresentation>,
    idle_frame_callback_is_scheduled: bool,
    frame_stats: FrameStats,
    is_powered_off: bool,
    can_vary_its_refresh_rate: bool,
}

struct ReusableDisplay {
    name: String,
    crtc: crtc::Handle,
    connector: connector::Handle,
    drm_mode: smithay::reexports::drm::control::Mode,
    output_global: GlobalId,
    output: Output,
}

struct ConnectedDisplay {
    name: String,
    connector: connector::Info,
    crtc: crtc::Handle,
    mode: Mode,
    drm_mode: smithay::reexports::drm::control::Mode,
    location: Point<i32, Logical>,
    scale: f64,
    transform: Transform,
}

pub struct SessionRuntime {
    sources: Vec<RegistrationToken>,
}

pub fn start(
    loop_handle: &LoopHandle<'static, Desktop>,
    desktop: &mut Desktop,
) -> Result<SessionRuntime, Box<dyn Error>> {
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

    // libseat hands out its notifier only once, so this source outlives the backend and
    // finds the current one through the desktop.
    loop_handle.insert_source(session_notifier, |session_event, _, desktop| {
        let Some(backend) = desktop.session_backend.clone() else {
            return;
        };
        match session_event {
            SessionEvent::PauseSession => {
                backend.borrow_mut().pause();
                if let Some(leasing) = desktop.headset_leasing.as_mut() {
                    leasing.state.suspend();
                }
            }
            SessionEvent::ActivateSession => {
                backend.borrow_mut().resume();
                if let Some(leasing) = desktop.headset_leasing.as_mut() {
                    leasing.state.resume::<Desktop>();
                }
                rescan_displays(&backend, desktop);
                desktop.redraw_requested = true;
            }
        }
    })?;

    let sources = start_the_backend(loop_handle, desktop, drm_device_fd, None)?;
    Ok(SessionRuntime { sources })
}

fn redraw_the_desktop(desktop: &mut Desktop) {
    let Some(backend) = desktop.session_backend.clone() else {
        return;
    };
    redraw_when_requested(&backend, desktop);
}

fn start_the_backend(
    loop_handle: &LoopHandle<'static, Desktop>,
    desktop: &mut Desktop,
    drm_device_fd: DrmDeviceFd,
    displays_to_reuse: Option<Vec<ReusableDisplay>>,
) -> Result<Vec<RegistrationToken>, Box<dyn Error>> {
    let (mut drm_device, drm_notifier) = DrmDevice::new(drm_device_fd.clone(), true)?;
    let gbm_device = GbmDevice::new(drm_device_fd.clone())?;

    // SAFETY: the GBM device outlives the renderer because both live in the session backend.
    let egl_display = unsafe { EGLDisplay::new(gbm_device.clone())? };
    let egl_context = EGLContext::new(&egl_display)?;
    // SAFETY: the EGL context was created just above and is only used from this thread.
    let renderer = unsafe { GlesRenderer::new(egl_context)? };

    let displays = match displays_to_reuse {
        None => connect_the_connected_displays(&mut drm_device, &gbm_device, &renderer, desktop)?,
        Some(displays) => {
            reuse_displays(&mut drm_device, &gbm_device, &renderer, desktop, displays)?
        }
    };

    let session = desktop
        .session
        .clone()
        .ok_or("there is no seat to take input from")?;
    let mut libinput_context =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput_context
        .udev_assign_seat(&session.seat())
        .map_err(|()| "failed to assign the seat to libinput")?;

    let drm_device_id = drm_device.device_id();
    let backend = Rc::new(RefCell::new(SessionBackend {
        drm_device,
        drm_device_fd,
        gbm_device,
        renderer,
        displays,
        libinput_context: libinput_context.clone(),
        loop_handle: loop_handle.clone(),
        session_is_active: true,
    }));
    desktop.session_backend = Some(backend.clone());

    let mut sources = Vec::new();
    sources.push(loop_handle.insert_source(
        LibinputInputBackend::new(libinput_context),
        |input_event: InputEvent<LibinputInputBackend>, _, desktop| {
            if is_key_change_of_one_device_only(&input_event) {
                return;
            }
            match &input_event {
                InputEvent::DeviceAdded { device } => desktop.input_device_added(device.clone()),
                InputEvent::DeviceRemoved { device } => desktop.input_device_removed(device),
                _ => (),
            }
            desktop.process_input_event(input_event)
        },
    )?);

    sources.push(loop_handle.insert_source(
        drm_notifier,
        move |drm_event, metadata, desktop| {
            let Some(backend) = desktop.session_backend.clone() else {
                return;
            };
            match drm_event {
                DrmEvent::VBlank(crtc) => handle_page_flip(&backend, desktop, crtc, *metadata),
                DrmEvent::Error(drm_error) => tracing::error!("DRM error: {drm_error}"),
            }
        },
    )?);

    sources.push(loop_handle.insert_source(
        UdevBackend::new(session.seat())?,
        move |udev_event, _, desktop| {
            if let UdevEvent::Changed { device_id } = udev_event
                && device_id == drm_device_id
            {
                let Some(backend) = desktop.session_backend.clone() else {
                    return;
                };
                rescan_displays(&backend, desktop);
            }
        },
    )?);

    offer_headsets_for_lease(&backend, desktop);
    Ok(sources)
}

fn connect_the_connected_displays(
    drm_device: &mut DrmDevice,
    gbm_device: &GbmDevice<DrmDeviceFd>,
    renderer: &GlesRenderer,
    desktop: &mut Desktop,
) -> Result<Vec<SessionDisplay>, Box<dyn Error>> {
    advertise_dmabuf_support(desktop, renderer);
    crate::gamma_control::advertise_gamma_control(&desktop.display_handle);
    desktop.offer_explicit_sync_if_the_driver_needs_it(&drm_device.device_fd().clone());

    let (planned_displays, known_displays) =
        find_connected_displays(drm_device.device_fd(), &[], None)?;
    desktop.publish_connected_displays(known_displays);
    if planned_displays.is_empty() {
        return Err("no connected display found".into());
    }
    let mut displays = Vec::new();
    for connected_display in planned_displays {
        displays.push(connect_display(
            drm_device,
            gbm_device,
            renderer,
            desktop,
            connected_display,
        )?);
    }
    Ok(displays)
}

fn reuse_displays(
    drm_device: &mut DrmDevice,
    gbm_device: &GbmDevice<DrmDeviceFd>,
    renderer: &GlesRenderer,
    desktop: &mut Desktop,
    displays_to_reuse: Vec<ReusableDisplay>,
) -> Result<Vec<SessionDisplay>, Box<dyn Error>> {
    let mut reused_displays = Vec::new();
    let mut displays_that_could_not_be_reused = Vec::new();
    for reusable_display in displays_to_reuse {
        match reusable_display.reconnect(drm_device, gbm_device, renderer) {
            Ok(display) => reused_displays.push(display),
            Err(reuse_error) => {
                tracing::warn!(
                    "failed to keep using {}: {reuse_error}",
                    reusable_display.name
                );
                displays_that_could_not_be_reused
                    .push((reusable_display.output, reusable_display.output_global));
            }
        }
    }
    if reused_displays.is_empty() {
        return Err("no display could be used again".into());
    }
    for (output, output_global) in displays_that_could_not_be_reused {
        desktop.remove_monitor(&output);
        desktop
            .display_handle
            .remove_global::<Desktop>(output_global);
    }
    desktop.arrange_layers();
    desktop.retile_every_monitor();
    desktop.resize_lock_surfaces();
    Ok(reused_displays)
}

impl SessionRuntime {
    pub fn after_dispatch(&mut self, desktop: &mut Desktop) {
        redraw_the_desktop(desktop);
    }

    pub fn restart(
        &mut self,
        loop_handle: &LoopHandle<'static, Desktop>,
        desktop: &mut Desktop,
    ) -> Result<(), Box<dyn Error>> {
        for source in self.sources.drain(..) {
            loop_handle.remove(source);
        }
        desktop.forget_what_the_last_backend_made();
        let old_backend = desktop
            .session_backend
            .take()
            .ok_or("there is no display backend to restart")?;
        let (drm_device_fd, displays_to_reuse) = {
            let mut old_backend = old_backend.borrow_mut();
            old_backend.drm_device.pause_without_releasing_master();
            let old_displays = std::mem::take(&mut old_backend.displays);
            (
                old_backend.drm_device_fd.clone(),
                old_displays
                    .into_iter()
                    .map(SessionDisplay::into_reusable)
                    .collect(),
            )
        };
        drop(old_backend);

        self.sources =
            start_the_backend(loop_handle, desktop, drm_device_fd, Some(displays_to_reuse))?;
        if let Some(backend) = desktop.session_backend.clone() {
            rescan_displays(&backend, desktop);
        }
        desktop.redraw_requested = true;
        Ok(())
    }
}

fn connect_display(
    drm_device: &mut DrmDevice,
    gbm_device: &GbmDevice<DrmDeviceFd>,
    renderer: &GlesRenderer,
    desktop: &mut Desktop,
    connected_display: ConnectedDisplay,
) -> Result<SessionDisplay, Box<dyn Error>> {
    let output = new_output(&connected_display);
    let scanout_surface = new_scanout_surface(
        drm_device,
        gbm_device,
        renderer,
        &output,
        connected_display.crtc,
        connected_display.drm_mode,
        &[connected_display.connector.handle()],
    )?;
    let output_global = output.create_global::<Desktop>(&desktop.display_handle);
    desktop.add_monitor(&output, connected_display.location);
    let can_vary_its_refresh_rate = matches!(
        scanout_surface.vrr_supported(connected_display.connector.handle()),
        Ok(VrrSupport::Supported)
    );
    let gamma_ramp_size = drm_device
        .device_fd()
        .get_crtc(connected_display.crtc)
        .map_or(0, |crtc| crtc.gamma_length() as usize);
    desktop
        .gamma_ramp_sizes
        .insert(connected_display.name.clone(), gamma_ramp_size);
    Ok(SessionDisplay {
        name: connected_display.name,
        crtc: connected_display.crtc,
        connector: connected_display.connector.handle(),
        drm_mode: connected_display.drm_mode,
        output_global,
        scanout_surface,
        output,
        needs_redraw: true,
        page_flip_is_pending: false,
        frame_is_queued: false,
        pending_presentations: VecDeque::new(),
        idle_frame_callback_is_scheduled: false,
        frame_stats: FrameStats::default(),
        is_powered_off: false,
        can_vary_its_refresh_rate,
    })
}

fn new_scanout_surface(
    drm_device: &mut DrmDevice,
    gbm_device: &GbmDevice<DrmDeviceFd>,
    renderer: &GlesRenderer,
    output: &Output,
    crtc: crtc::Handle,
    drm_mode: smithay::reexports::drm::control::Mode,
    connectors: &[connector::Handle],
) -> Result<ScanoutSurface, Box<dyn Error>> {
    let drm_surface = drm_device.create_surface(crtc, drm_mode, connectors)?;
    let allocator = GbmAllocator::new(
        gbm_device.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let node_whose_buffers_can_be_scanned_out = DrmNode::from_dev_id(drm_device.device_id()).ok();
    DrmCompositor::new(
        output,
        drm_surface,
        None,
        allocator,
        GbmFramebufferExporter::new(gbm_device.clone(), node_whose_buffers_can_be_scanned_out),
        SCANOUT_COLOR_FORMATS,
        renderer
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .copied(),
        drm_device.cursor_size(),
        Some(gbm_device.clone()),
    )
    .map_err(|compositor_error| format!("{compositor_error:?}").into())
}

fn rescan_displays(backend: &Rc<RefCell<SessionBackend>>, desktop: &mut Desktop) {
    let mut backend_ref = backend.borrow_mut();
    if !backend_ref.session_is_active {
        return;
    }
    let kept: Vec<(String, crtc::Handle)> = backend_ref
        .displays
        .iter()
        .map(|display| (display.name.clone(), display.crtc))
        .collect();
    let scanned = find_connected_displays(
        &backend_ref.drm_device_fd,
        &kept,
        desktop.display_arrangement.as_ref(),
    );
    let planned = match scanned {
        Ok((planned, known_displays)) => {
            desktop.publish_connected_displays(known_displays);
            planned
        }
        Err(scan_error) => {
            tracing::warn!("failed to look for connected displays: {scan_error}");
            return;
        }
    };
    if planned.is_empty() {
        tracing::info!("no display is connected; keeping the last arrangement");
        return;
    }

    let still_planned = |display: &SessionDisplay| {
        planned
            .iter()
            .any(|plan| plan.name == display.name && plan.crtc == display.crtc)
    };
    let (staying, leaving): (Vec<_>, Vec<_>) = std::mem::take(&mut backend_ref.displays)
        .into_iter()
        .partition(|display| still_planned(display));
    backend_ref.displays = staying;
    let leaving_outputs: Vec<(Output, GlobalId)> = leaving
        .into_iter()
        .map(|gone_display| {
            tracing::info!("{} went away", gone_display.name);
            (gone_display.output, gone_display.output_global)
        })
        .collect();

    for plan in planned {
        let existing = backend_ref
            .displays
            .iter_mut()
            .find(|display| display.name == plan.name);
        if let Some(display) = existing {
            let mode_to_switch_to = (plan.drm_mode != display.drm_mode).then_some(plan.mode);
            if mode_to_switch_to.is_some() {
                match display.scanout_surface.use_mode(plan.drm_mode) {
                    Ok(()) => {
                        display.drm_mode = plan.drm_mode;
                        display.page_flip_is_pending = false;
                        display.frame_is_queued = false;
                        display.pending_presentations.clear();
                    }
                    Err(mode_error) => {
                        tracing::warn!("failed to change the mode of {}: {mode_error}", plan.name);
                        continue;
                    }
                }
            }
            display.output.change_current_state(
                mode_to_switch_to,
                Some(plan.transform),
                Some(OutputScale::Fractional(plan.scale)),
                Some(plan.location),
            );
            desktop.space.map_output(&display.output, plan.location);
            display.needs_redraw = true;
            continue;
        }
        tracing::info!("{} appeared", plan.name);
        let SessionBackend {
            drm_device,
            gbm_device,
            renderer,
            displays,
            ..
        } = &mut *backend_ref;
        match connect_display(drm_device, gbm_device, renderer, desktop, plan) {
            Ok(display) => displays.push(display),
            Err(connect_error) => tracing::warn!("failed to use a new display: {connect_error}"),
        }
    }
    drop(backend_ref);

    for (output, output_global) in leaving_outputs {
        desktop.remove_monitor(&output);
        desktop
            .display_handle
            .remove_global::<Desktop>(output_global);
    }
    desktop.arrange_layers();
    desktop.retile_every_monitor();
    desktop.resize_lock_surfaces();
    desktop.redraw_requested = true;
    offer_headsets_for_lease(backend, desktop);
}

#[derive(Clone, PartialEq)]
struct Headset {
    connector: connector::Handle,
    name: String,
    crtc: crtc::Handle,
}

pub struct HeadsetLeasing {
    state: DrmLeaseState,
    backend: Rc<RefCell<SessionBackend>>,
    headsets: Vec<Headset>,
    active_leases: Vec<DrmLease>,
}

impl HeadsetLeasing {
    pub fn stop_offering_headsets(&mut self) {
        self.state.disable_global::<Desktop>();
    }
}

fn is_headset(drm_device_fd: &DrmDeviceFd, connector: connector::Handle) -> bool {
    let Ok(properties) = drm_device_fd.get_properties(connector) else {
        return false;
    };
    let (property_handles, values) = properties.as_props_and_values();
    property_handles
        .iter()
        .zip(values)
        .any(|(property_handle, value)| {
            *value == NON_DESKTOP_PROPERTY_SET
                && drm_device_fd
                    .get_property(*property_handle)
                    .is_ok_and(|property| property.name().to_bytes() == NON_DESKTOP_PROPERTY)
        })
}

fn find_headsets(drm_device_fd: &DrmDeviceFd, crtcs_of_displays: &[crtc::Handle]) -> Vec<Headset> {
    let Ok(resources) = drm_device_fd.resource_handles() else {
        return Vec::new();
    };
    let mut headsets: Vec<Headset> = Vec::new();
    let connected_headsets = resources
        .connectors()
        .iter()
        .filter_map(|handle| drm_device_fd.get_connector(*handle, false).ok())
        .filter(|connector| connector.state() == connector::State::Connected)
        .filter(|connector| is_headset(drm_device_fd, connector.handle()));
    for connector in connected_headsets {
        let free_crtc = connector
            .encoders()
            .iter()
            .filter_map(|encoder| drm_device_fd.get_encoder(*encoder).ok())
            .flat_map(|encoder| resources.filter_crtcs(encoder.possible_crtcs()))
            .find(|crtc| {
                !crtcs_of_displays.contains(crtc)
                    && headsets.iter().all(|headset| headset.crtc != *crtc)
            });
        let Some(crtc) = free_crtc else {
            continue;
        };
        headsets.push(Headset {
            connector: connector.handle(),
            name: connector_name(&connector),
            crtc,
        });
    }
    headsets
}

fn offer_headsets_for_lease(backend: &Rc<RefCell<SessionBackend>>, desktop: &mut Desktop) {
    let (headsets, node) = {
        let backend_ref = backend.borrow();
        let crtcs_of_displays: Vec<crtc::Handle> = backend_ref
            .displays
            .iter()
            .map(|display| display.crtc)
            .collect();
        (
            find_headsets(&backend_ref.drm_device_fd, &crtcs_of_displays),
            DrmNode::from_dev_id(backend_ref.drm_device.device_id()),
        )
    };
    if headsets.is_empty() && desktop.headset_leasing.is_none() {
        return;
    }
    let Ok(node) = node else {
        return;
    };
    if desktop.headset_leasing.is_none() {
        match DrmLeaseState::new::<Desktop>(&desktop.display_handle, &node) {
            Ok(state) => {
                desktop.headset_leasing = Some(HeadsetLeasing {
                    state,
                    backend: backend.clone(),
                    headsets: Vec::new(),
                    active_leases: Vec::new(),
                })
            }
            Err(lease_error) => {
                tracing::warn!("VR headsets can't be leased to apps: {lease_error}");
                return;
            }
        }
    }
    let Some(leasing) = desktop.headset_leasing.as_mut() else {
        return;
    };
    let unplugged = leasing
        .headsets
        .iter()
        .filter(|known| !headsets.contains(known));
    for headset in unplugged {
        leasing.state.withdraw_connector(headset.connector);
    }
    let plugged_in = headsets
        .iter()
        .filter(|headset| !leasing.headsets.contains(headset));
    for headset in plugged_in {
        tracing::info!("offering the headset on {} to VR apps", headset.name);
        leasing.state.add_connector::<Desktop>(
            headset.connector,
            headset.name.clone(),
            headset.name.clone(),
        );
    }
    leasing.headsets = headsets;
}

impl DrmLeaseHandler for Desktop {
    fn drm_lease_state(&mut self, _node: DrmNode) -> &mut DrmLeaseState {
        &mut self
            .headset_leasing
            .as_mut()
            .expect("lease requests only arrive once a headset was offered")
            .state
    }

    fn lease_request(
        &mut self,
        _node: DrmNode,
        request: DrmLeaseRequest,
    ) -> Result<DrmLeaseBuilder, LeaseRejected> {
        let leasing = self
            .headset_leasing
            .as_ref()
            .ok_or_else(LeaseRejected::default)?;
        let backend = leasing.backend.borrow();
        let mut lease = DrmLeaseBuilder::new(&backend.drm_device);
        for connector in request.connectors {
            let headset = leasing
                .headsets
                .iter()
                .find(|headset| headset.connector == connector)
                .ok_or_else(LeaseRejected::default)?;
            lease.add_connector(headset.connector);
            lease.add_crtc(headset.crtc);
            let planes = backend
                .drm_device
                .planes(&headset.crtc)
                .map_err(LeaseRejected::with_cause)?;
            let (primary_plane, claim) = planes
                .primary
                .iter()
                .find_map(|plane| {
                    backend
                        .drm_device
                        .claim_plane(plane.handle, headset.crtc)
                        .map(|claim| (plane.handle, claim))
                })
                .ok_or_else(LeaseRejected::default)?;
            lease.add_plane(primary_plane, claim);
        }
        Ok(lease)
    }

    fn new_active_lease(&mut self, _node: DrmNode, lease: DrmLease) {
        if let Some(leasing) = self.headset_leasing.as_mut() {
            leasing.active_leases.push(lease);
        }
    }

    fn lease_destroyed(&mut self, _node: DrmNode, lease_id: u32) {
        if let Some(leasing) = self.headset_leasing.as_mut() {
            leasing.active_leases.retain(|lease| lease.id() != lease_id);
        }
    }
}

delegate_drm_lease!(Desktop);

fn find_gpu_path(seat_name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let primary_gpu_path = primary_gpu(seat_name)?;
    let first_gpu_path = || all_gpus(seat_name).ok()?.into_iter().next();
    primary_gpu_path
        .or_else(first_gpu_path)
        .ok_or_else(|| "no GPU found on this seat".into())
}

fn connector_name(connector: &connector::Info) -> String {
    format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    )
}

fn mode_matching(
    connector: &connector::Info,
    wanted: Option<&ModeSetting>,
) -> Option<smithay::reexports::drm::control::Mode> {
    let modes = connector.modes();
    let preferred = modes
        .iter()
        .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| modes.first())
        .copied();
    let Some(wanted) = wanted else {
        return preferred;
    };
    let refresh_hertz = |mode: &smithay::reexports::drm::control::Mode| {
        Mode::from(*mode).refresh as f64 / MILLIHERTZ_PER_HERTZ
    };
    modes
        .iter()
        .filter(|mode| {
            let (width, height) = mode.size();
            width as i32 == wanted.width && height as i32 == wanted.height
        })
        .min_by(|first, second| {
            let distance = |mode| (refresh_hertz(mode) - wanted.refresh_hertz).abs();
            distance(first).total_cmp(&distance(second))
        })
        .copied()
        .or(preferred)
}

fn logical_width(mode: Mode, transform: Transform, scale: f64) -> i32 {
    (transform.transform_size(mode.size).w as f64 / scale).round() as i32
}

fn find_connected_displays(
    drm_device_fd: &DrmDeviceFd,
    kept: &[(String, crtc::Handle)],
    arrangement_chosen_while_running: Option<&MonitorConfiguration>,
) -> Result<(Vec<ConnectedDisplay>, Vec<KnownDisplay>), Box<dyn Error>> {
    let resources = drm_device_fd.resource_handles()?;
    let mut connectors: Vec<connector::Info> = resources
        .connectors()
        .iter()
        .filter_map(|handle| drm_device_fd.get_connector(*handle, true).ok())
        .filter(|connector| connector.state() == connector::State::Connected)
        .filter(|connector| !is_headset(drm_device_fd, connector.handle()))
        .collect();
    connectors.sort_by_key(connector_name);

    let names: Vec<String> = connectors.iter().map(connector_name).collect();
    let name_references: Vec<&str> = names.iter().map(String::as_str).collect();
    let configurations: Vec<MonitorConfiguration> = arrangement_chosen_while_running
        .cloned()
        .into_iter()
        .chain(read_gnome_monitor_configurations())
        .collect();
    let configuration = configuration_for(&configurations, &name_references);
    match configuration {
        Some(_) => tracing::info!("arranging displays as GNOME saved or a display tool chose them"),
        None => tracing::info!(
            "GNOME saved no arrangement for these displays; placing them left to right"
        ),
    }

    let mut displays: Vec<ConnectedDisplay> = Vec::new();
    let mut known_displays: Vec<KnownDisplay> = Vec::new();
    let mut next_unarranged_x = OUTPUT_ORIGIN.0;
    for connector in connectors {
        let name = connector_name(&connector);
        known_displays.push(known_display_not_in_use(&name, &connector));
        if configuration.is_some_and(|configuration| configuration.disables(&name)) {
            tracing::info!("leaving {name} off, as GNOME's settings say");
            continue;
        }
        let setting = configuration.and_then(|configuration| configuration.setting_for(&name));
        let Some(drm_mode) = mode_matching(
            &connector,
            setting.and_then(|setting| setting.mode.as_ref()),
        ) else {
            tracing::warn!("ignoring {name}: it reports no modes");
            continue;
        };

        let crtc_it_already_has = kept
            .iter()
            .find(|(kept_name, _)| *kept_name == name)
            .map(|(_, crtc)| *crtc);
        let held_by_another_kept_display = |crtc: &crtc::Handle| {
            kept.iter().any(|(kept_name, kept_crtc)| {
                kept_name != &name && kept_crtc == crtc && names.contains(kept_name)
            })
        };
        let free_crtc = crtc_it_already_has.or_else(|| {
            connector
                .encoders()
                .iter()
                .filter_map(|encoder| drm_device_fd.get_encoder(*encoder).ok())
                .flat_map(|encoder| resources.filter_crtcs(encoder.possible_crtcs()))
                .find(|crtc| {
                    displays.iter().all(|display| display.crtc != *crtc)
                        && !held_by_another_kept_display(crtc)
                })
        });
        let Some(crtc) = free_crtc else {
            tracing::warn!("ignoring {name}: no free CRTC can drive it");
            continue;
        };

        let mode = Mode::from(drm_mode);
        let (location, scale, transform) = match setting {
            Some(setting) => (setting.location, setting.scale, setting.transform),
            None => {
                let location = Point::from((next_unarranged_x, OUTPUT_ORIGIN.1));
                next_unarranged_x += logical_width(mode, Transform::Normal, UNSCALED);
                (location, UNSCALED, Transform::Normal)
            }
        };
        if let Some(known_display) = known_displays.last_mut() {
            known_display.in_use = Some(DisplayUse {
                mode_index: connector
                    .modes()
                    .iter()
                    .position(|candidate| *candidate == drm_mode)
                    .unwrap_or_default(),
                location,
                scale,
                transform,
                is_primary: setting.is_some_and(|setting| setting.is_primary),
            });
        }
        displays.push(ConnectedDisplay {
            name,
            connector,
            crtc,
            mode,
            drm_mode,
            location,
            scale,
            transform,
        });
    }

    Ok((displays, known_displays))
}

fn known_display_not_in_use(name: &str, connector: &connector::Info) -> KnownDisplay {
    let (width_millimeters, height_millimeters) = connector.size().unwrap_or((0, 0));
    let modes = connector
        .modes()
        .iter()
        .map(|drm_mode| {
            let mode = Mode::from(*drm_mode);
            DisplayMode {
                width: mode.size.w,
                height: mode.size.h,
                refresh_millihertz: mode.refresh,
                is_preferred: drm_mode.mode_type().contains(ModeTypeFlags::PREFERRED),
            }
        })
        .collect();
    KnownDisplay {
        name: name.to_string(),
        physical_size_millimeters: (width_millimeters as i32, height_millimeters as i32),
        modes,
        in_use: None,
    }
}

// A keyboard can appear as several devices, and each reports its own presses and
// releases of the same key. Only the first press and last release across the seat
// are real, otherwise one device's release ends a key the user is still holding.
fn is_key_change_of_one_device_only(input_event: &InputEvent<LibinputInputBackend>) -> bool {
    let InputEvent::Keyboard { event } = input_event else {
        return false;
    };
    match event.state() {
        KeyState::Pressed => event.count() != ONLY_KEY_PRESSED_ON_SEAT,
        KeyState::Released => event.count() != NO_KEY_PRESSED_ON_SEAT,
    }
}

fn new_output(connected_display: &ConnectedDisplay) -> Output {
    let connector = &connected_display.connector;
    let (width_millimeters, height_millimeters) = connector.size().unwrap_or((0, 0));
    let output = Output::new(
        connected_display.name.clone(),
        PhysicalProperties {
            size: (width_millimeters as i32, height_millimeters as i32).into(),
            subpixel: Subpixel::Unknown,
            make: "champ-de-mars".to_string(),
            model: "session".to_string(),
        },
    );
    output.change_current_state(
        Some(connected_display.mode),
        Some(connected_display.transform),
        Some(OutputScale::Fractional(connected_display.scale)),
        Some(connected_display.location),
    );
    output.set_preferred(connected_display.mode);
    output
}

fn handle_page_flip(
    backend: &Rc<RefCell<SessionBackend>>,
    desktop: &mut Desktop,
    crtc: crtc::Handle,
    metadata: Option<smithay::backend::drm::DrmEventMetadata>,
) {
    {
        let mut backend = backend.borrow_mut();
        let flipped_display = backend
            .displays
            .iter_mut()
            .find(|display| display.crtc == crtc);
        let Some(display) = flipped_display else {
            return;
        };
        let flip_time = match &metadata {
            Some(metadata) => match metadata.time {
                smithay::backend::drm::DrmEventTime::Monotonic(time) => Some(time),
                _ => None,
            },
            None => None,
        };
        let submitted = match display.scanout_surface.frame_submitted() {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!("failed to finish page flip: {error}");
                false
            }
        };
        let mut presented_frame = display.pending_presentations.pop_front();
        if let Some(presentation) = presented_frame.as_mut() {
            if submitted {
                crate::presentation::finish_drm_feedback(
                    &mut presentation.feedback,
                    metadata,
                    display.frame_interval(),
                );
            } else {
                presentation.feedback.discarded();
            }
        }
        let frame_was_queued = display.frame_is_queued;
        display.frame_is_queued = false;
        display.page_flip_is_pending = submitted && frame_was_queued;
        if !submitted {
            for mut presentation in display.pending_presentations.drain(..) {
                presentation.feedback.discarded();
            }
        }
        if submitted {
            let output_name = display.name.clone();
            display
                .frame_stats
                .note_presented(&output_name, Instant::now(), flip_time);
        }
        if presented_frame.is_some_and(|presentation| presentation.queued_frame_hides_desktop) {
            desktop.note_blank_frame_shown(&display.output);
        }
        send_frame_callbacks(desktop, &display.output);
        desktop.release_commits_waiting_for_a_frame(display.frame_interval());
        complete_pending_screencopies(
            desktop,
            &mut backend.renderer,
            ScreencopyMoment::DisplayShowedNewFrame,
        );
    }
    redraw_when_requested(backend, desktop);
}

fn redraw_when_requested(backend: &Rc<RefCell<SessionBackend>>, desktop: &mut Desktop) {
    if std::mem::take(&mut desktop.display_arrangement_changed) {
        rescan_displays(backend, desktop);
    }
    let mut backend_ref = backend.borrow_mut();
    let desktop_changed = desktop.redraw_requested;
    if desktop.redraw_requested {
        desktop.redraw_requested = false;
        for display in &mut backend_ref.displays {
            display.needs_redraw = true;
        }
    }
    if !backend_ref.session_is_active {
        desktop.note_every_output_is_blank();
        return;
    }
    backend_ref.apply_gamma_changes(desktop);
    complete_pending_screencopies(
        desktop,
        &mut backend_ref.renderer,
        ScreencopyMoment::ClientAsked,
    );
    freeze_screen_if_requested(desktop, &mut backend_ref.renderer);
    save_pending_screenshot(desktop, &mut backend_ref.renderer);
    crate::replay::record_replay_frame(desktop, &mut backend_ref.renderer, desktop_changed);
    refresh_panel_styles(desktop, &mut backend_ref.renderer);
    if desktop_changed {
        sync_workspace_protocol(desktop);
        desktop.tell_dash_which_apps_run();
        desktop.record_open_apps();
    }

    for display_index in 0..backend_ref.displays.len() {
        let display = &mut backend_ref.displays[display_index];
        if display.is_powered_off && !desktop.displays_should_be_powered_off {
            display.power_on();
        }
        if display.is_powered_off {
            let output = display.output.clone();
            desktop.note_blank_frame_shown(&output);
            continue;
        }
        if display.page_flip_is_pending && display.frame_is_queued {
            continue;
        }
        let shows_its_latest_frame = !display.needs_redraw;
        if shows_its_latest_frame && desktop.displays_should_be_powered_off {
            display.power_off();
        }
        if shows_its_latest_frame {
            continue;
        }
        display.needs_redraw = false;

        match backend_ref.render_and_queue_frame(display_index, desktop) {
            Ok(true) => {
                let display = &mut backend_ref.displays[display_index];
                if display.page_flip_is_pending {
                    display.frame_is_queued = true;
                } else {
                    display.page_flip_is_pending = true;
                }
            }
            Ok(false) => {
                if desktop.session_is_locked() {
                    let output = backend_ref.displays[display_index].output.clone();
                    desktop.note_blank_frame_shown(&output);
                }
                schedule_idle_frame_callbacks(&mut backend_ref, display_index)
            }
            Err(render_error) => {
                tracing::warn!("failed to render frame: {render_error}");
                backend_ref.displays[display_index].needs_redraw = true;
                schedule_idle_frame_callbacks(&mut backend_ref, display_index)
            }
        }
    }
}

fn schedule_idle_frame_callbacks(backend_ref: &mut SessionBackend, display_index: usize) {
    let display = &mut backend_ref.displays[display_index];
    if display.idle_frame_callback_is_scheduled {
        return;
    }
    display.idle_frame_callback_is_scheduled = true;
    let frame_interval = display.frame_interval();
    let crtc = display.crtc;

    let scheduled = backend_ref.loop_handle.insert_source(
        Timer::from_duration(frame_interval),
        move |_, _, desktop| {
            let Some(backend) = desktop.session_backend.clone() else {
                return TimeoutAction::Drop;
            };
            let mut backend = backend.borrow_mut();
            if let Some(display) = backend
                .displays
                .iter_mut()
                .find(|display| display.crtc == crtc)
            {
                display.idle_frame_callback_is_scheduled = false;
                send_frame_callbacks(desktop, &display.output);
                desktop.release_commits_waiting_for_a_frame(display.frame_interval());
            }
            TimeoutAction::Drop
        },
    );
    if let Err(schedule_error) = scheduled {
        tracing::warn!("failed to schedule frame callbacks: {schedule_error}");
    }
}

impl SessionDisplay {
    fn into_reusable(self) -> ReusableDisplay {
        let SessionDisplay {
            name,
            crtc,
            connector,
            drm_mode,
            output_global,
            output,
            scanout_surface,
            ..
        } = self;
        drop(scanout_surface);
        ReusableDisplay {
            name,
            crtc,
            connector,
            drm_mode,
            output_global,
            output,
        }
    }

    fn vary_refresh_rate_only_for_fullscreen(&mut self, shows_fullscreen_window: bool) {
        let should_vary = shows_fullscreen_window && self.can_vary_its_refresh_rate;
        if self.scanout_surface.vrr_enabled() == should_vary {
            return;
        }
        if let Err(vrr_error) = self.scanout_surface.use_vrr(should_vary) {
            tracing::warn!(
                "failed to switch variable refresh rate on {}: {vrr_error:?}",
                self.name
            );
            self.can_vary_its_refresh_rate = false;
        }
    }

    fn power_off(&mut self) {
        match self.scanout_surface.clear() {
            Ok(()) => tracing::info!("powered {} off while idle", self.name),
            Err(power_error) => tracing::warn!("failed to power {} off: {power_error}", self.name),
        }
        self.is_powered_off = true;
    }

    fn power_on(&mut self) {
        tracing::info!("powering {} back on", self.name);
        self.is_powered_off = false;
        self.needs_redraw = true;
        self.scanout_surface.reset_buffers();
    }

    fn frame_interval(&self) -> Duration {
        let refresh_millihertz = self
            .output
            .current_mode()
            .map_or(FALLBACK_REFRESH_MILLIHERTZ, |mode| mode.refresh as f64);
        Duration::from_secs_f64(MILLIHERTZ_PER_HERTZ / refresh_millihertz)
    }
}

impl ReusableDisplay {
    fn reconnect(
        &self,
        drm_device: &mut DrmDevice,
        gbm_device: &GbmDevice<DrmDeviceFd>,
        renderer: &GlesRenderer,
    ) -> Result<SessionDisplay, Box<dyn Error>> {
        let scanout_surface = new_scanout_surface(
            drm_device,
            gbm_device,
            renderer,
            &self.output,
            self.crtc,
            self.drm_mode,
            &[self.connector],
        )?;
        let can_vary_its_refresh_rate = matches!(
            scanout_surface.vrr_supported(self.connector),
            Ok(VrrSupport::Supported)
        );
        Ok(SessionDisplay {
            name: self.name.clone(),
            crtc: self.crtc,
            connector: self.connector,
            drm_mode: self.drm_mode,
            output_global: self.output_global.clone(),
            scanout_surface,
            output: self.output.clone(),
            needs_redraw: true,
            page_flip_is_pending: false,
            frame_is_queued: false,
            pending_presentations: VecDeque::new(),
            idle_frame_callback_is_scheduled: false,
            frame_stats: FrameStats::default(),
            is_powered_off: false,
            can_vary_its_refresh_rate,
        })
    }
}

impl SessionBackend {
    pub fn is_active(&self) -> bool {
        self.session_is_active
    }

    fn apply_gamma_changes(&mut self, desktop: &mut Desktop) {
        for change in std::mem::take(&mut desktop.gamma_changes) {
            let Some(controlled_display) = self
                .displays
                .iter()
                .find(|candidate| candidate.name == change.display_name)
            else {
                continue;
            };
            let ramp_size = desktop
                .gamma_ramp_sizes
                .get(&controlled_display.name)
                .copied()
                .unwrap_or(0);
            let ramps = change
                .ramps
                .unwrap_or_else(|| GammaRamps::unchanged_colors(ramp_size));
            let applied = self.drm_device_fd.set_gamma(
                controlled_display.crtc,
                &ramps.red,
                &ramps.green,
                &ramps.blue,
            );
            if let Err(gamma_error) = applied {
                tracing::warn!(
                    "failed to set the colors of {}: {gamma_error}",
                    controlled_display.name
                );
            }
        }
    }

    fn pause(&mut self) {
        self.session_is_active = false;
        for display in &mut self.displays {
            display.page_flip_is_pending = false;
            display.frame_is_queued = false;
            display.pending_presentations.clear();
        }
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
        for display in &mut self.displays {
            display.scanout_surface.reset_buffers();
            display.is_powered_off = false;
        }
        self.session_is_active = true;
    }

    fn render_and_queue_frame(
        &mut self,
        display_index: usize,
        desktop: &mut Desktop,
    ) -> Result<bool, Box<dyn Error>> {
        let render_started = Instant::now();
        let display = &mut self.displays[display_index];
        let shows_fullscreen_window = desktop.monitors.iter().any(|monitor| {
            monitor.output == display.output && monitor.active_workspace().is_fullscreen()
        });
        display.vary_refresh_rate_only_for_fullscreen(shows_fullscreen_window);
        let elements_front_to_back =
            desktop_elements(desktop, &display.output, &mut self.renderer, true)
                .map_err(|render_error| format!("{render_error:?}"))?;
        let render_result = display
            .scanout_surface
            .render_frame(
                &mut self.renderer,
                &elements_front_to_back,
                clear_color(desktop, &display.output),
                WAYS_TO_PUT_A_FRAME_ON_SCREEN,
            )
            .map_err(|render_error| format!("{render_error:?}"))?;

        let mut feedback =
            crate::presentation::take_feedback(desktop, &display.output, &render_result.states);
        if render_result.is_empty {
            feedback.discarded();
            display.frame_stats.note_render(render_started.elapsed());
            display.frame_stats.note_empty_render();
            return Ok(false);
        }
        if render_result.needs_sync()
            && let PrimaryPlaneElement::Swapchain(composited) = &render_result.primary_element
        {
            composited.sync.wait()?;
        }
        display.frame_stats.note_scanout(!matches!(
            render_result.primary_element,
            PrimaryPlaneElement::Swapchain(_)
        ));
        display.frame_stats.note_queued(Instant::now());
        display
            .scanout_surface
            .queue_frame(NO_USER_DATA)
            .map_err(|queue_error| format!("{queue_error:?}"))?;
        display.frame_stats.note_render(render_started.elapsed());
        if display.pending_presentations.len() >= MAX_FRAMES_IN_FLIGHT {
            let mut discarded = display.pending_presentations.pop_front();
            if let Some(presentation) = discarded.as_mut() {
                presentation.feedback.discarded();
            }
        }
        display.pending_presentations.push_back(FramePresentation {
            feedback,
            queued_frame_hides_desktop: desktop.session_is_locked(),
        });
        Ok(true)
    }
}
