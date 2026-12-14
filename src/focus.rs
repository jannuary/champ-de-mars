use std::borrow::Cow;

use smithay::{
    backend::input::KeyState,
    desktop::{PopupKind, Window},
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::{Resource, backend::ObjectId, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
};

use crate::state::Desktop;

#[derive(Debug, Clone, PartialEq)]
pub enum KeyboardFocusTarget {
    Surface(WlSurface),
}

impl KeyboardFocusTarget {
    pub fn for_window(window: &Window) -> Self {
        Self::Surface(
            window
                .toplevel()
                .expect("every window is a Wayland toplevel")
                .wl_surface()
                .clone(),
        )
    }
}

impl From<WlSurface> for KeyboardFocusTarget {
    fn from(surface: WlSurface) -> Self {
        Self::Surface(surface)
    }
}

impl From<KeyboardFocusTarget> for WlSurface {
    fn from(target: KeyboardFocusTarget) -> Self {
        match target {
            KeyboardFocusTarget::Surface(surface) => surface,
        }
    }
}

impl From<PopupKind> for KeyboardFocusTarget {
    fn from(popup: PopupKind) -> Self {
        Self::Surface(popup.wl_surface().clone())
    }
}

impl IsAlive for KeyboardFocusTarget {
    fn alive(&self) -> bool {
        match self {
            Self::Surface(surface) => surface.alive(),
        }
    }
}

impl WaylandFocus for KeyboardFocusTarget {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        match self {
            Self::Surface(surface) => Some(Cow::Borrowed(surface)),
        }
    }

    fn same_client_as(&self, object_id: &ObjectId) -> bool {
        match self {
            Self::Surface(surface) => surface.same_client_as(object_id),
        }
    }
}

impl KeyboardTarget<Desktop> for KeyboardFocusTarget {
    fn enter(
        &self,
        seat: &Seat<Desktop>,
        desktop: &mut Desktop,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        match self {
            Self::Surface(surface) => KeyboardTarget::enter(surface, seat, desktop, keys, serial),
        }
    }

    fn leave(&self, seat: &Seat<Desktop>, desktop: &mut Desktop, serial: Serial) {
        match self {
            Self::Surface(surface) => KeyboardTarget::leave(surface, seat, desktop, serial),
        }
    }

    fn key(
        &self,
        seat: &Seat<Desktop>,
        desktop: &mut Desktop,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: u32,
    ) {
        match self {
            Self::Surface(surface) => {
                KeyboardTarget::key(surface, seat, desktop, key, state, serial, time)
            }
        }
    }

    fn modifiers(
        &self,
        seat: &Seat<Desktop>,
        desktop: &mut Desktop,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        match self {
            Self::Surface(surface) => {
                KeyboardTarget::modifiers(surface, seat, desktop, modifiers, serial)
            }
        }
    }
}
