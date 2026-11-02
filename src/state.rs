use std::{error::Error, ffi::OsString, process::Command, sync::Arc, time::Instant};

use smithay::{
    backend::{renderer::element::solid::SolidColorBuffer, session::libseat::LibSeatSession},
    desktop::{PopupManager, Space, Window},
    input::{Seat, SeatState, pointer::CursorImageStatus},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopSignal, Mode as CalloopMode, PostAction, generic::Generic,
        },
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
        },
    },
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        dmabuf::DmabufState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::XdgShellState,
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};

use crate::{
    input::CompositorModifier, keymap::SystemKeymap, render::new_fallback_cursor_buffer,
    wallpaper::Wallpaper, windows::WindowAwaitingFirstBuffer, workspaces::Monitor,
};

const SEAT_NAME: &str = "seat0";
const KEY_REPEAT_DELAY_MILLISECONDS: i32 = 300;
const KEY_REPEAT_RATE_PER_SECOND: i32 = 30;
const DEFAULT_TERMINAL_COMMAND: &str = "ptyxis --standalone";
pub const CLIENT_CURRENT_DESKTOP: &str = "GNOME";
pub const CLIENT_SESSION_TYPE: &str = "wayland";

pub type AfterDispatch = Box<dyn FnMut(&mut Desktop)>;

pub struct Desktop {
    pub start_time: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,
    pub space: Space<Window>,
    pub monitors: Vec<Monitor>,
    pub focused_window: Option<Window>,
    pub window_dropped_by_grab: Option<Window>,
    pub swallowed_pointer_button: Option<u32>,
    pub workspace_scroll_amount: f64,
    pub windows_awaiting_first_buffer: Vec<WindowAwaitingFirstBuffer>,
    pub popups: PopupManager,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub seat_state: SeatState<Desktop>,
    pub data_device_state: DataDeviceState,
    pub seat: Seat<Desktop>,
    pub cursor_status: CursorImageStatus,
    pub fallback_cursor_buffer: SolidColorBuffer,
    pub wallpaper: Option<Wallpaper>,
    pub session: Option<LibSeatSession>,
    pub compositor_modifier: CompositorModifier,
    pub redraw_requested: bool,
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
        seat.add_keyboard(
            system_keymap.as_xkb_config(),
            KEY_REPEAT_DELAY_MILLISECONDS,
            KEY_REPEAT_RATE_PER_SECOND,
        )?;
        seat.add_pointer();

        OutputManagerState::new_with_xdg_output::<Desktop>(&display_handle);

        let socket_name = listen_for_clients(display, event_loop)?;

        Ok(Self {
            start_time: Instant::now(),
            socket_name,
            loop_signal: event_loop.get_signal(),
            space: Space::default(),
            monitors: Vec::new(),
            focused_window: None,
            window_dropped_by_grab: None,
            swallowed_pointer_button: None,
            workspace_scroll_amount: 0.0,
            windows_awaiting_first_buffer: Vec::new(),
            popups: PopupManager::default(),
            compositor_state: CompositorState::new::<Desktop>(&display_handle),
            xdg_shell_state: XdgShellState::new::<Desktop>(&display_handle),
            shm_state: ShmState::new::<Desktop>(&display_handle, Vec::new()),
            dmabuf_state: DmabufState::new(),
            seat_state,
            data_device_state: DataDeviceState::new::<Desktop>(&display_handle),
            seat,
            cursor_status: CursorImageStatus::default_named(),
            fallback_cursor_buffer: new_fallback_cursor_buffer(),
            wallpaper: Wallpaper::load_from_gnome_settings(),
            session: None,
            compositor_modifier,
            redraw_requested: true,
            display_handle,
        })
    }

    pub fn spawn_command(&self, command: &[String]) {
        let Some((program, arguments)) = command.split_first() else {
            return;
        };
        self.spawn_client(program, arguments);
    }

    pub fn spawn_terminal(&self) {
        let terminal_command =
            std::env::var("TERMINAL").unwrap_or_else(|_| DEFAULT_TERMINAL_COMMAND.to_string());
        let words: Vec<String> = terminal_command
            .split_whitespace()
            .map(str::to_string)
            .collect();
        self.spawn_command(&words);
    }

    fn spawn_client(&self, program: &str, arguments: &[String]) {
        let spawn_result = Command::new(program)
            .args(arguments)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_CURRENT_DESKTOP", CLIENT_CURRENT_DESKTOP)
            .env("XDG_SESSION_TYPE", CLIENT_SESSION_TYPE)
            .env_remove("DISPLAY")
            .spawn();

        match spawn_result {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(spawn_error) => tracing::error!("failed to start {program}: {spawn_error}"),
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
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
