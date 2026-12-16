use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    error::Error,
    ffi::OsString,
    path::PathBuf,
    process::{Child, Command},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use smithay::input::{keyboard::KeyboardHandle, pointer::PointerHandle};
use smithay::{
    backend::{
        renderer::{element::solid::SolidColorBuffer, gles::GlesTexProgram},
        session::libseat::LibSeatSession,
    },
    desktop::{PopupManager, Space, Window},
    input::{
        Seat, SeatState,
        pointer::{CursorIcon, CursorImageStatus},
    },
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode as CalloopMode, PostAction,
            generic::Generic,
        },
        wayland_server::{
            Client, Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        cursor_shape::CursorShapeManagerState,
        dmabuf::DmabufState,
        idle_inhibit::IdleInhibitManagerState,
        output::OutputManagerState,
        security_context::{SecurityContext, SecurityContextState},
        selection::data_device::DataDeviceState,
        session_lock::SessionLockManagerState,
        shell::wlr_layer::WlrLayerShellState,
        shell::xdg::{XdgShellState, dialog::XdgDialogState},
        shm::ShmState,
        socket::ListeningSocketSource,
        xdg_foreign::XdgForeignState,
    },
};

use crate::{
    closing::ClosingWindow,
    cursor::CursorTheme,
    custom_shortcuts::{CustomShortcut, load_custom_shortcuts},
    graphical_session,
    idle::IdleSettings,
    input::CompositorModifier,
    input_settings::InputSettings,
    keymap::SystemKeymap,
    output_scale::advertise_output_scale_protocols,
    panel::PanelStyle,
    pointer_highlight::PointerHighlight,
    render::new_fallback_cursor_buffer,
    resize::WindowResize,
    screencopy::{PendingScreencopy, advertise_screencopy},
    screenshot::{FrozenOutput, RegionSelection},
    session_lock::ActiveLock,
    wallpaper::{Wallpaper, WallpaperFade},
    windows::WindowAwaitingFirstBuffer,
    workspace_protocol::{WorkspaceProtocolState, advertise_workspace_protocol},
    workspaces::Monitor,
    xwayland::X11Display,
};

const SEAT_NAME: &str = "seat0";
pub const CLIENT_CURRENT_DESKTOP: &str = "GNOME";
pub const CLIENT_SESSION_TYPE: &str = "wayland";

pub struct PendingStartup {
    pub open_apps_file: Option<PathBuf>,
    pub command: Vec<String>,
    pub starts_graphical_session: bool,
}

pub struct Desktop {
    pub start_time: Instant,
    pub activation: crate::activation::ActivationState,
    pub presentation_state: smithay::wayland::presentation::PresentationState,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub stop_requested: bool,
    pub loop_signal: LoopSignal,
    pub loop_handle: LoopHandle<'static, Desktop>,
    pub space: Space<Window>,
    pub monitors: Vec<Monitor>,
    pub focused_window: Option<Window>,
    pub miniature_hover: Option<(Window, u64)>,
    pub miniature_hover_generation: u64,
    pub overview_is_open: bool,
    pub foreign_toplevel: crate::foreign_toplevel::ForeignToplevelState,
    pub foreign_toplevel_list_state:
        smithay::wayland::foreign_toplevel_list::ForeignToplevelListState,
    pub listed_windows: Vec<crate::foreign_toplevel_list::ListedWindow>,
    pub hot_spots_are_armed: bool,
    pub pointer_trail: VecDeque<(Instant, Point<f64, Logical>)>,
    pub overview_transition: Option<crate::overview::OverviewTransition>,
    pub overview_window_press: Option<crate::overview_drag::OverviewWindowPress>,
    pub window_switcher: Option<crate::switcher::WindowSwitcher>,
    pub workspaces_fit: Option<crate::overview::OverviewTransition>,
    pub app_grid_is_open: bool,
    pub app_folder_is_open: bool,
    pub dashboard_drag_is_active: bool,
    pub app_grid_transition: Option<crate::overview::OverviewTransition>,
    pub overview_super_pressed_at: Option<u32>,
    pub overview_icon_requests:
        HashMap<String, std::sync::mpsc::Receiver<Option<crate::overview::IconPixels>>>,
    pub overview_icons:
        HashMap<String, Option<smithay::backend::renderer::element::memory::MemoryRenderBuffer>>,
    pub dragged_window: Option<Window>,
    pub window_dropped_by_grab: Option<Window>,
    pub window_resize: Option<WindowResize>,
    pub swallowed_pointer_button: Option<u32>,
    pub desktop_swipe: Option<crate::touch_and_tablet::DesktopSwipe>,
    pub intercepted_key_codes: HashSet<u32>,
    pub workspace_scroll_amount: f64,
    pub windows_awaiting_first_buffer: Vec<WindowAwaitingFirstBuffer>,
    pub popups: PopupManager,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_foreign_state: XdgForeignState,
    pub xdg_dialog_state: XdgDialogState,
    pub layer_shell_state: WlrLayerShellState,
    pub x11_display: Option<String>,
    pub x11_client_pid: Option<u32>,
    pub x11_sockets: Option<X11Display>,
    pub pending_startup: Option<PendingStartup>,
    pub rounded_corners: Option<Option<GlesTexProgram>>,
    pub foreground_program: Option<Option<GlesTexProgram>>,
    pub published_keyboard_layout: Option<u32>,
    pub published_replay_buffer_state: Option<bool>,
    pub last_absolute_pointer_location: Option<Point<f64, Logical>>,
    pub workspace_protocol: WorkspaceProtocolState,
    pub panel_styles: HashMap<String, PanelStyle>,
    pub last_panel_sample: Option<Instant>,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub seat_state: SeatState<Desktop>,
    pub data_device_state: DataDeviceState,
    pub data_control_state: smithay::wayland::selection::ext_data_control::DataControlState,
    pub keyboard_shortcuts_inhibit_state:
        smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState,
    pub shortcut_inhibited_surface: Option<WlSurface>,
    pub idle_notifier_state: smithay::wayland::idle_notify::IdleNotifierState<Desktop>,
    pub seat: Seat<Desktop>,
    pub keyboard: KeyboardHandle<Desktop>,
    pub pointer: PointerHandle<Desktop>,
    pub cursor_status: CursorImageStatus,
    pub grab_cursor_icon: Option<CursorIcon>,
    pub cursor_theme: CursorTheme,
    pub custom_shortcuts: Vec<CustomShortcut>,
    pub fallback_cursor_buffer: SolidColorBuffer,
    pub wallpaper: Option<Wallpaper>,
    pub wallpaper_fade: Option<WallpaperFade>,
    pub wallpaper_picture_path: Option<PathBuf>,
    pub session: Option<LibSeatSession>,
    pub compositor_modifier: CompositorModifier,
    pub redraw_requested: bool,
    pub pointer_highlight: PointerHighlight,
    pub pending_screencopies: Vec<PendingScreencopy>,
    pub closing_windows: Vec<ClosingWindow>,
    pub capture_picker_requested: bool,
    pub capture_picker_open: bool,
    pub capture_picker_generation: u64,
    pub capture_picker_pid: Option<u32>,
    pub capture_picker_input: Option<std::process::ChildStdin>,
    pub capture: crate::capture_overlay::CaptureOverlay,
    pub region_selection: Option<RegionSelection>,
    pub pending_screenshot: Option<Rectangle<i32, Logical>>,
    pub region_freeze_requested: bool,
    pub frozen_outputs: Vec<FrozenOutput>,
    pub replay: Option<crate::replay::ReplayBuffer>,
    pub session_lock_state: SessionLockManagerState,
    pub active_lock: Option<ActiveLock>,
    pub idle_settings: IdleSettings,
    pub input_settings: InputSettings,
    pub input_devices: Vec<smithay::reexports::input::Device>,
    pub last_user_activity: Instant,
    pub screen_is_blanked_by_idle: bool,
    pub displays_should_be_powered_off: bool,
    pub connected_displays: Vec<crate::output_management::KnownDisplay>,
    pub output_management: crate::output_management::OutputManagementState,
    pub display_arrangement: Option<crate::monitor_config::MonitorConfiguration>,
    pub display_arrangement_changed: bool,
    pub dash: Option<crate::dash::Dash>,
    pub open_apps_record: Option<crate::crash_recovery::OpenAppsRecord>,
    pub gnome_display_settings: Option<crate::gnome_display_settings::GnomeDisplaySettings>,
    pub headset_leasing: Option<crate::session::HeadsetLeasing>,
    pub(crate) acquire_waits: Vec<crate::explicit_sync::AcquireWait>,
    pub explicit_sync_state: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    pub gamma_ramp_sizes: HashMap<String, usize>,
    pub outputs_with_gamma_control: Vec<smithay::output::Output>,
    pub gamma_changes: Vec<crate::gamma_control::GammaChange>,
    pub idle_lock_was_attempted: bool,
    pub idle_sleep_was_attempted: bool,
    pub idle_inhibiting_surfaces: Vec<WlSurface>,
    pub idle_is_inhibited_over_dbus: bool,
    pub sleep_inhibitor: Option<Child>,
    pub is_preparing_for_sleep: bool,
    pub restart_requested: bool,
    pub session_backend: Option<Rc<RefCell<crate::session::SessionBackend>>>,
}

impl Desktop {
    pub fn new(
        display: Display<Desktop>,
        event_loop: &EventLoop<'static, Desktop>,
        compositor_modifier: CompositorModifier,
    ) -> Result<Self, Box<dyn Error>> {
        let display_handle = display.handle();

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&display_handle, SEAT_NAME);
        let system_keymap = SystemKeymap::load();
        let input_settings = InputSettings::default();
        let (repeat_rate, repeat_delay) = input_settings.keyboard.repeat_rate_and_delay();
        let keyboard =
            seat.add_keyboard(system_keymap.as_xkb_config(), repeat_delay, repeat_rate)?;
        let pointer = seat.add_pointer();

        OutputManagerState::new_with_xdg_output::<Desktop>(&display_handle);
        CursorShapeManagerState::new::<Desktop>(&display_handle);
        advertise_screencopy(&display_handle);
        crate::image_copy_capture::advertise_image_copy_capture(&display_handle);
        advertise_workspace_protocol(&display_handle);
        crate::foreign_toplevel::advertise_foreign_toplevel_protocol(&display_handle);
        SecurityContextState::new::<Desktop, _>(&display_handle, client_is_outside_any_sandbox);
        IdleInhibitManagerState::new::<Desktop>(&display_handle);
        advertise_output_scale_protocols(&display_handle);
        crate::protocols::advertise_input_method_protocols(&display_handle);
        crate::surface_protocols::advertise_surface_protocols(&display_handle);
        crate::protocols::advertise_bell_and_icon_protocols(&display_handle);
        crate::virtual_pointer::advertise_virtual_pointer(&display_handle);
        crate::output_management::advertise_output_management(&display_handle);
        crate::touch_and_tablet::advertise_gesture_and_tablet_protocols(&display_handle);
        crate::pointer_constraints::advertise_pointer_constraint_protocols(&display_handle);

        let socket_name = listen_for_clients(display, event_loop)?;

        Ok(Self {
            start_time: Instant::now(),
            socket_name,
            stop_requested: false,
            loop_signal: event_loop.get_signal(),
            loop_handle: event_loop.handle(),
            space: Space::default(),
            monitors: Vec::new(),
            focused_window: None,
            miniature_hover: None,
            miniature_hover_generation: 0,
            overview_is_open: false,
            foreign_toplevel: crate::foreign_toplevel::ForeignToplevelState::default(),
            foreign_toplevel_list_state:
                smithay::wayland::foreign_toplevel_list::ForeignToplevelListState::new_with_filter::<
                    Desktop,
                >(&display_handle, client_is_outside_any_sandbox),
            listed_windows: Vec::new(),
            activation: crate::activation::ActivationState::new(&display_handle),
            presentation_state: smithay::wayland::presentation::PresentationState::new::<Desktop>(
                &display_handle,
                libc::CLOCK_MONOTONIC as u32,
            ),
            hot_spots_are_armed: true,
            pointer_trail: VecDeque::new(),
            overview_transition: None,
            overview_window_press: None,
            window_switcher: None,
            workspaces_fit: None,
            app_grid_is_open: false,
            app_folder_is_open: false,
            dashboard_drag_is_active: false,
            app_grid_transition: None,
            overview_super_pressed_at: None,
            overview_icons: HashMap::new(),
            overview_icon_requests: HashMap::new(),
            dragged_window: None,
            window_dropped_by_grab: None,
            window_resize: None,
            swallowed_pointer_button: None,
            desktop_swipe: None,
            intercepted_key_codes: HashSet::new(),
            workspace_scroll_amount: 0.0,
            windows_awaiting_first_buffer: Vec::new(),
            popups: PopupManager::default(),
            compositor_state: CompositorState::new::<Desktop>(&display_handle),
            xdg_shell_state: XdgShellState::new::<Desktop>(&display_handle),
            xdg_foreign_state: XdgForeignState::new::<Desktop>(&display_handle),
            xdg_dialog_state: XdgDialogState::new::<Desktop>(&display_handle),
            layer_shell_state: WlrLayerShellState::new_with_filter::<Desktop, _>(
                &display_handle,
                client_is_outside_any_sandbox,
            ),
            x11_display: None,
            x11_client_pid: None,
            x11_sockets: None,
            pending_startup: None,
            rounded_corners: None,
            foreground_program: None,
            published_keyboard_layout: None,
            published_replay_buffer_state: None,
            last_absolute_pointer_location: None,
            workspace_protocol: WorkspaceProtocolState::default(),
            panel_styles: HashMap::new(),
            last_panel_sample: None,
            shm_state: ShmState::new::<Desktop>(&display_handle, Vec::new()),
            dmabuf_state: DmabufState::new(),
            seat_state,
            data_device_state: DataDeviceState::new::<Desktop>(&display_handle),
            data_control_state:
                smithay::wayland::selection::ext_data_control::DataControlState::new::<Desktop, _>(
                    &display_handle,
                    None,
                    client_is_outside_any_sandbox,
                ),
            keyboard_shortcuts_inhibit_state:
                smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState::new::<
                    Desktop,
                >(&display_handle),
            shortcut_inhibited_surface: None,
            idle_notifier_state: smithay::wayland::idle_notify::IdleNotifierState::new(
                &display_handle,
                event_loop.handle(),
            ),
            seat,
            keyboard,
            pointer,
            cursor_status: CursorImageStatus::default_named(),
            grab_cursor_icon: None,
            cursor_theme: CursorTheme::load_from_settings(),
            custom_shortcuts: load_custom_shortcuts(),
            fallback_cursor_buffer: new_fallback_cursor_buffer(),
            wallpaper: None,
            wallpaper_fade: None,
            wallpaper_picture_path: None,
            session: None,
            compositor_modifier,
            redraw_requested: true,
            pointer_highlight: PointerHighlight::new(),
            pending_screencopies: Vec::new(),
            closing_windows: Vec::new(),
            capture_picker_requested: false,
            capture_picker_open: false,
            capture_picker_generation: 0,
            capture_picker_pid: None,
            capture_picker_input: None,
            capture: crate::capture_overlay::CaptureOverlay::default(),
            region_selection: None,
            pending_screenshot: None,
            region_freeze_requested: false,
            frozen_outputs: Vec::new(),
            replay: None,
            session_lock_state: SessionLockManagerState::new::<Desktop, _>(
                &display_handle,
                client_is_outside_any_sandbox,
            ),
            active_lock: None,
            idle_settings: IdleSettings::default(),
            input_settings,
            input_devices: Vec::new(),
            last_user_activity: Instant::now(),
            screen_is_blanked_by_idle: false,
            displays_should_be_powered_off: false,
            connected_displays: Vec::new(),
            output_management: crate::output_management::OutputManagementState::default(),
            display_arrangement: None,
            display_arrangement_changed: false,
            dash: None,
            open_apps_record: None,
            gnome_display_settings: None,
            headset_leasing: None,
            acquire_waits: Vec::new(),
            explicit_sync_state: None,
            gamma_ramp_sizes: HashMap::new(),
            outputs_with_gamma_control: Vec::new(),
            gamma_changes: Vec::new(),
            idle_lock_was_attempted: false,
            idle_sleep_was_attempted: false,
            idle_inhibiting_surfaces: Vec::new(),
            idle_is_inhibited_over_dbus: false,
            sleep_inhibitor: None,
            is_preparing_for_sleep: false,
            restart_requested: false,
            session_backend: None,
            display_handle,
        })
    }

    pub fn runtime_state_path(&self, suffix: &str) -> Option<PathBuf> {
        let runtime_directory = std::env::var_os("XDG_RUNTIME_DIR")?;
        let socket_name = self.socket_name.to_string_lossy();
        Some(PathBuf::from(runtime_directory).join(format!("champ-de-mars-{socket_name}.{suffix}")))
    }

    pub fn finish_startup(&mut self) {
        self.publish_keyboard_layout();
        let Some(startup) = self.pending_startup.take() else {
            return;
        };
        self.start_dash();
        if startup.starts_graphical_session {
            graphical_session::start(
                &self.socket_name,
                self.x11_display.as_deref(),
                &self.cursor_theme,
            );
        }
        self.spawn_command(&startup.command);
        if let Some(open_apps_file) = startup.open_apps_file {
            self.reopen_apps_open_before_crash(open_apps_file);
        }
    }

    pub fn spawn_command(&mut self, command: &[String]) -> bool {
        let Some((program, arguments)) = command.split_first() else {
            return false;
        };
        let token = self.create_launch_activation_token();
        self.spawn_client(program, arguments, token)
    }

    fn spawn_client(
        &mut self,
        program: &str,
        arguments: &[String],
        activation_token: Option<String>,
    ) -> bool {
        let mut command = Command::new(program);
        command
            .env_remove("XDG_ACTIVATION_TOKEN")
            .env_remove("DESKTOP_STARTUP_ID");
        if let Some(token) = &activation_token {
            command
                .env("XDG_ACTIVATION_TOKEN", token)
                .env("DESKTOP_STARTUP_ID", token);
        }
        command
            .args(arguments)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_CURRENT_DESKTOP", CLIENT_CURRENT_DESKTOP)
            .env("XDG_SESSION_TYPE", CLIENT_SESSION_TYPE)
            .env("XCURSOR_THEME", &self.cursor_theme.name)
            .env("XCURSOR_SIZE", self.cursor_theme.size.to_string());
        match self.x11_display.as_deref() {
            Some(display) => command.env("DISPLAY", display),
            None => command.env_remove("DISPLAY"),
        };
        let spawn_result = command.spawn();

        match spawn_result {
            Ok(mut child) => {
                self.register_launched_process(child.id(), activation_token.as_deref());
                std::thread::spawn(move || child.wait());
                true
            }
            Err(spawn_error) => {
                tracing::error!("failed to start {program}: {spawn_error}");
                false
            }
        }
    }
}

fn listen_for_clients(
    display: Display<Desktop>,
    event_loop: &EventLoop<'static, Desktop>,
) -> Result<OsString, Box<dyn Error>> {
    let listening_socket = ListeningSocketSource::new_auto()?;
    let socket_name = listening_socket.socket_name().to_os_string();
    let loop_handle = event_loop.handle();

    loop_handle.insert_source(listening_socket, |client_stream, _, desktop| {
        let insert_result = desktop
            .display_handle
            .insert_client(client_stream, Arc::new(ClientState::default()));
        if let Err(insert_error) = insert_result {
            tracing::warn!("failed to accept client: {insert_error}");
        }
    })?;

    loop_handle.insert_source(
        Generic::new(display, Interest::READ, CalloopMode::Level),
        |_, display, desktop| {
            // SAFETY: the display is owned by this event source and is never dropped while dispatching.
            unsafe { display.get_mut().dispatch_clients(desktop)? };
            Ok(PostAction::Continue)
        },
    )?;

    Ok(socket_name)
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    pub security_context: Option<SecurityContext>,
}

pub fn client_is_outside_any_sandbox(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_some_and(|client_state| client_state.security_context.is_none())
}

pub fn client_compositor_state(client: &Client) -> &CompositorClientState {
    &client.get_data::<ClientState>().unwrap().compositor_state
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
