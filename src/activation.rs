use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use smithay::{
    delegate_xdg_activation,
    desktop::Window,
    input::Seat,
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::{
        seat::WaylandFocus,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};

use crate::state::Desktop;

const MAXIMUM_RECENT_INPUT_EVENTS: usize = 32;
const ACTIVATION_LIFETIME: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct Authorization {
    focus_generation: u64,
    input_time: Instant,
    application_id: Option<String>,
}

struct ActivationInput {
    serial: Serial,
    surface: WlSurface,
    timestamp: Instant,
    focus_generation: u64,
}

pub struct ActivationState {
    pub protocol: XdgActivationState,
    pub focus_generation: u64,
    recent_input: VecDeque<ActivationInput>,
    pending_surfaces: HashMap<WlSurface, Authorization>,
    launched_processes: HashMap<u32, (XdgActivationToken, Authorization)>,
}

impl ActivationState {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            protocol: XdgActivationState::new::<Desktop>(display),
            focus_generation: 0,
            recent_input: VecDeque::new(),
            pending_surfaces: HashMap::new(),
            launched_processes: HashMap::new(),
        }
    }

    pub fn revoke(&mut self) {
        self.focus_generation = self.focus_generation.wrapping_add(1);
        self.recent_input.clear();
        self.pending_surfaces.clear();
        self.launched_processes.clear();
        self.protocol.retain_tokens(|_, _| false);
    }
}

impl Desktop {
    pub fn record_activation_input(&mut self, serial: Serial, surface: Option<WlSurface>) {
        if self.session_is_locked() {
            return;
        }
        self.activation.recent_input.retain(|input| {
            input.timestamp.elapsed() <= ACTIVATION_LIFETIME
                && input.focus_generation == self.activation.focus_generation
        });
        let Some(surface) = surface else {
            return;
        };
        if self.activation.recent_input.len() >= MAXIMUM_RECENT_INPUT_EVENTS {
            self.activation.recent_input.pop_front();
        }
        self.activation.recent_input.push_back(ActivationInput {
            serial,
            surface,
            timestamp: Instant::now(),
            focus_generation: self.activation.focus_generation,
        });
    }

    pub fn authorize_management_activation(
        &mut self,
        client: &smithay::reexports::wayland_server::Client,
    ) -> bool {
        let permitted = self.activation.recent_input.back().is_some_and(|input| {
            input.timestamp.elapsed() <= ACTIVATION_LIFETIME
                && input.focus_generation == self.activation.focus_generation
                && input.surface.client().as_ref() == Some(client)
        }) && !self.session_is_locked();
        if permitted {
            self.activation.recent_input.clear();
        }
        permitted
    }

    fn authorization_is_current(&self, authorization: &Authorization) -> bool {
        !self.session_is_locked()
            && authorization.input_time.elapsed() <= ACTIVATION_LIFETIME
            && authorization.focus_generation == self.activation.focus_generation
    }

    fn authorization_matches_window(&self, authorization: &Authorization, window: &Window) -> bool {
        self.authorization_is_current(authorization)
            && authorization
                .application_id
                .as_ref()
                .is_none_or(|application_id| {
                    crate::overview::application_id(window).as_ref() == Some(application_id)
                })
    }

    pub fn create_launch_activation_token(&mut self) -> Option<String> {
        if self.session_is_locked() {
            return None;
        }
        let authorization = Authorization {
            focus_generation: self.activation.focus_generation,
            input_time: Instant::now(),
            application_id: None,
        };
        self.activation
            .protocol
            .retain_tokens(|_, data| data.timestamp.elapsed() <= ACTIVATION_LIFETIME);
        let data = XdgActivationTokenData::default();
        data.user_data.insert_if_missing(|| authorization);
        let (token, _) = self.activation.protocol.create_external_token(data);
        Some(token.as_str().to_owned())
    }

    pub fn register_launched_process(&mut self, process_id: u32, token: Option<&str>) {
        self.activation
            .launched_processes
            .retain(|_, (_, authorization)| {
                authorization.input_time.elapsed() <= ACTIVATION_LIFETIME
            });
        let Some(token) = token else {
            return;
        };
        let token: XdgActivationToken = token.to_owned().into();
        let authorization = self
            .activation
            .protocol
            .data_for_token(&token)
            .and_then(|data| data.user_data.get::<Authorization>())
            .cloned();
        if let Some(authorization) = authorization {
            self.activation
                .launched_processes
                .insert(process_id, (token, authorization));
        }
    }

    pub fn should_focus_new_window(&mut self, window: &Window) -> bool {
        if self.session_is_locked() {
            return false;
        }
        if let Some(surface) = window.wl_surface()
            && let Some(authorization) = self.activation.pending_surfaces.remove(surface.as_ref())
        {
            return self.authorization_matches_window(&authorization, window);
        }
        let process_id = match window.x11_surface() {
            Some(surface) => surface.get_client_pid().ok(),
            None => window
                .wl_surface()
                .and_then(|surface| surface.client())
                .and_then(|client| client.get_credentials(&self.display_handle).ok())
                .map(|credentials| credentials.pid as u32),
        };
        if let Some(process_id) = process_id
            && let Some((token, authorization)) =
                self.activation.launched_processes.remove(&process_id)
        {
            self.activation.protocol.remove_token(&token);
            return self.authorization_matches_window(&authorization, window);
        }
        if let Some(surface) = window.x11_surface()
            && let Some(startup_id) = surface.startup_id()
        {
            let token: XdgActivationToken = startup_id.into();
            let authorization = self
                .activation
                .protocol
                .data_for_token(&token)
                .and_then(|data| data.user_data.get::<Authorization>())
                .cloned();
            self.activation.protocol.remove_token(&token);
            if let Some(authorization) = authorization {
                return self.authorization_matches_window(&authorization, window);
            }
        }
        let Some(focused) = &self.focused_window else {
            return true;
        };
        if let Some(surface) = window.x11_surface() {
            return focused.x11_surface().is_some_and(|focused| {
                match (focused.get_client_pid(), surface.get_client_pid()) {
                    (Ok(focused), Ok(opened)) => focused != 0 && focused == opened,
                    _ => false,
                }
            });
        }
        if focused.x11_surface().is_some() {
            return false;
        }
        match (focused.wl_surface(), window.wl_surface()) {
            (Some(focused), Some(opened)) => focused.id().same_client_as(&opened.id()),
            _ => false,
        }
    }
}

impl XdgActivationHandler for Desktop {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation.protocol
    }

    fn token_created(&mut self, _: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let Some((serial, seat)) = data.serial.as_ref() else {
            return false;
        };
        if Seat::<Desktop>::from_resource(seat).as_ref() != Some(&self.seat) {
            return false;
        }
        let Some(input_index) = self
            .activation
            .recent_input
            .iter()
            .position(|input| input.serial == *serial)
        else {
            return false;
        };
        let Some(input) = self.activation.recent_input.get(input_index) else {
            return false;
        };
        if input.serial != *serial
            || input.timestamp.elapsed() > ACTIVATION_LIFETIME
            || input.focus_generation != self.activation.focus_generation
            || input.surface.client().map(|client| client.id()) != data.client_id
            || data
                .surface
                .as_ref()
                .is_some_and(|surface| *surface != input.surface)
            || self.session_is_locked()
        {
            return false;
        }
        let authorization = Authorization {
            focus_generation: input.focus_generation,
            input_time: input.timestamp,
            application_id: data.app_id.clone(),
        };
        data.user_data.insert_if_missing(|| authorization);
        self.activation.recent_input.remove(input_index);
        self.activation
            .protocol
            .retain_tokens(|_, token| token.timestamp.elapsed() <= ACTIVATION_LIFETIME);
        true
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.activation
            .launched_processes
            .retain(|_, (candidate, _)| *candidate != token);
        self.activation.protocol.remove_token(&token);
        let Some(authorization) = data.user_data.get::<Authorization>().cloned() else {
            return;
        };
        if !self.authorization_is_current(&authorization) {
            return;
        }
        let window = self
            .placed_windows()
            .find(|window| window.wl_surface().as_deref() == Some(&surface))
            .cloned();
        if let Some(window) = window {
            if self.authorization_matches_window(&authorization, &window) {
                self.activate_window(&window);
            }
            return;
        }
        self.activation
            .pending_surfaces
            .retain(|surface, authorization| {
                surface.is_alive() && authorization.input_time.elapsed() <= ACTIVATION_LIFETIME
            });
        self.activation
            .pending_surfaces
            .insert(surface, authorization);
    }
}

delegate_xdg_activation!(Desktop);
