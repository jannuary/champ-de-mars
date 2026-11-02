use std::borrow::Cow;

use smithay::{
    backend::input::KeyState,
    desktop::{PopupKind, Window, WindowSurface},
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::{Resource, backend::ObjectId, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
    xwayland::X11Surface,
};

use crate::state::Desktop;

#[derive(Debug, Clone, PartialEq)]
pub enum KeyboardFocusTarget {
    Surface(WlSurface),
    X11(X11Surface),
}

impl KeyboardFocusTarget {
    pub fn for_window(window: &Window) -> Self {
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => Self::Surface(toplevel.wl_surface().clone()),
            WindowSurface::X11(surface) => Self::X11(surface.clone()),
        }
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
            KeyboardFocusTarget::X11(surface) => surface
                .wl_surface()
                .expect("popup grabs only ever hold Wayland surfaces"),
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
            Self::X11(surface) => surface.alive(),
        }
    }
}

impl WaylandFocus for KeyboardFocusTarget {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        match self {
            Self::Surface(surface) => Some(Cow::Borrowed(surface)),
            Self::X11(surface) => surface.wl_surface().map(Cow::Owned),
        }
    }

    fn same_client_as(&self, object_id: &ObjectId) -> bool {
        match self {
            Self::Surface(surface) => surface.same_client_as(object_id),
            Self::X11(surface) => surface
                .wl_surface()
                .is_some_and(|wl_surface| wl_surface.id().same_client_as(object_id)),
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
            Self::X11(surface) => KeyboardTarget::enter(surface, seat, desktop, keys, serial),
        }
    }

    fn leave(&self, seat: &Seat<Desktop>, desktop: &mut Desktop, serial: Serial) {
        match self {
            Self::Surface(surface) => KeyboardTarget::leave(surface, seat, desktop, serial),
            Self::X11(surface) => KeyboardTarget::leave(surface, seat, desktop, serial),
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
            Self::X11(surface) => {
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
            Self::X11(surface) => {
                KeyboardTarget::modifiers(surface, seat, desktop, modifiers, serial)
            }
        }
    }
}
