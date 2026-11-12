use std::{os::fd::OwnedFd, sync::Arc};

use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::utils::on_commit_buffer_handler},
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_dmabuf,
    delegate_ext_data_control, delegate_input_method_manager, delegate_keyboard_shortcuts_inhibit,
    delegate_output, delegate_seat, delegate_security_context, delegate_shm,
    delegate_text_input_manager, delegate_virtual_keyboard_manager, delegate_xdg_decoration,
    delegate_xdg_dialog, delegate_xdg_foreign, delegate_xdg_shell,
    desktop::{
        PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window,
        find_popup_root_surface, get_popup_toplevel_coords,
    },
    input::{
        Seat, SeatHandler, SeatState,
        pointer::{CursorImageStatus, Focus},
    },
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
            shell::server::xdg_toplevel,
        },
        wayland_server::{
            Client, DisplayHandle, Resource,
            protocol::{
                wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface,
            },
        },
    },
    utils::{Logical, Point, Rectangle, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent,
            is_sync_subsurface,
        },
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        input_method::{
            InputMethodHandler, InputMethodManagerState, PopupSurface as InputMethodPopupSurface,
        },
        keyboard_shortcuts_inhibit::{
            KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState,
            KeyboardShortcutsInhibitor, KeyboardShortcutsInhibitorSeat,
        },
        output::OutputHandler,
        seat::WaylandFocus,
        security_context::{
            SecurityContext, SecurityContextHandler, SecurityContextListenerSource,
        },
        selection::{
            SelectionHandler, SelectionSource, SelectionTarget,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
            ext_data_control::{DataControlHandler, DataControlState},
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            decoration::{XdgDecorationHandler, XdgDecorationState},
            dialog::XdgDialogHandler,
        },
        shm::{ShmHandler, ShmState},
        tablet_manager::TabletSeatHandler,
        text_input::{TextInputManagerState, TextInputSeat},
        virtual_keyboard::VirtualKeyboardManagerState,
        xdg_foreign::{XdgForeignHandler, XdgForeignState},
    },
};

use crate::{
    focus::KeyboardFocusTarget,
    state::{ClientState, Desktop, client_compositor_state, client_is_outside_any_sandbox},
    tiling::{TilingMode, set_tiling_mode},
};

impl CompositorHandler for Desktop {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'client>(
        &self,
        client: &'client Client,
    ) -> &'client CompositorClientState {
        client_compositor_state(client)
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        self.hold_commits_until_their_buffers_are_drawn(surface);
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.redraw_requested = true;
        self.popups.commit(surface);
        self.send_initial_popup_configure(surface);
        self.handle_toplevel_commit(surface);
        if self.handle_layer_commit(surface) {
            return;
        }

        if is_sync_subsurface(surface) {
            return;
        }
        let mut root_surface = surface.clone();
        while let Some(parent) = get_parent(&root_surface) {
            root_surface = parent;
        }
        if self.is_lock_surface(&root_surface) {
            self.refresh_pointer_focus();
            return;
        }
        if let Some(window) = self.window_for_surface(&root_surface) {
            window.on_commit();
        }
    }
}

impl Desktop {
    fn window_for_surface(&self, surface: &WlSurface) -> Option<Window> {
        self.placed_windows()
            .chain(&self.unmanaged_windows)
            .find(|window| {
                window
                    .wl_surface()
                    .is_some_and(|window_surface| *window_surface == *surface)
            })
            .cloned()
    }

    fn send_initial_popup_configure(&self, surface: &WlSurface) {
        let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) else {
            return;
        };
        if popup.is_initial_configure_sent() {
            return;
        }
        if let Err(configure_error) = popup.send_configure() {
            tracing::warn!("failed to configure popup: {configure_error}");
        }
    }

    fn keep_popup_inside_output(&self, popup: &PopupSurface) {
        let popup_kind = PopupKind::Xdg(popup.clone());
        let Ok(root_surface) = find_popup_root_surface(&popup_kind) else {
            return;
        };
        let Some(window) = self.window_for_surface(&root_surface) else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(&window) else {
            return;
        };
        let Some(monitor_size) = self.monitor_size(monitor_index) else {
            return;
        };

        let output_origin = self
            .space
            .output_geometry(&self.monitors[monitor_index].output)
            .map_or_else(Point::default, |geometry| geometry.loc);
        let window_location = self
            .space
            .element_location(&window)
            .unwrap_or(output_origin);
        let popup_offset = get_popup_toplevel_coords(&popup_kind);
        let output_location_relative_to_popup_parent =
            output_origin - window_location - popup_offset;
        let output_relative_to_popup_parent =
            Rectangle::new(output_location_relative_to_popup_parent, monitor_size);

        popup.with_pending_state(|pending_state| {
            pending_state.geometry = pending_state
                .positioner
                .get_unconstrained_geometry(output_relative_to_popup_parent);
        });
    }
}

impl Desktop {
    fn request_whole_workspace(&mut self, surface: &ToplevelSurface, mode: TilingMode) {
        let awaiting_window = self
            .windows_awaiting_first_buffer
            .iter()
            .find(|awaiting| awaiting.window.toplevel() == Some(surface))
            .map(|awaiting| awaiting.window.clone());
        if let Some(awaiting_window) = awaiting_window {
            set_tiling_mode(&awaiting_window, mode);
        }
        if let Some(window) = self.window_for_toplevel(surface) {
            self.give_window_whole_workspace(&window, mode);
        }
        surface.send_configure();
    }

    fn request_return_to_mosaic(&mut self, surface: &ToplevelSurface) {
        if let Some(window) = self.window_for_toplevel(surface) {
            self.return_window_to_mosaic(&window);
        }
        surface.send_configure();
    }
}

impl BufferHandler for Desktop {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Desktop {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl DmabufHandler for Desktop {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        _dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        let _ = notifier.successful::<Desktop>();
    }
}

impl XdgShellHandler for Desktop {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.add_window(surface);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.remove_window(&surface);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.keep_popup_inside_output(&surface);
        if let Err(track_error) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            tracing::warn!("failed to track popup: {track_error}");
        }
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.redraw_requested = true;
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|pending_state| {
            pending_state.positioner = positioner;
        });
        self.keep_popup_inside_output(&surface);
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        if self.session_is_locked() {
            return;
        }
        let Some(seat) = Seat::<Desktop>::from_resource(&seat) else {
            return;
        };
        let popup_kind = PopupKind::Xdg(surface);
        let Ok(root_surface) = find_popup_root_surface(&popup_kind) else {
            return;
        };
        let Ok(mut popup_grab) =
            self.popups
                .grab_popup(root_surface.into(), popup_kind, &seat, serial)
        else {
            return;
        };

        let keyboard = seat.get_keyboard().unwrap();
        let pointer = seat.get_pointer().unwrap();
        let grab_serial = popup_grab.previous_serial().unwrap_or(serial);
        let keyboard_grabbed_by_other =
            keyboard.is_grabbed() && !keyboard.has_grab(serial) && !keyboard.has_grab(grab_serial);
        let pointer_grabbed_by_other =
            pointer.is_grabbed() && !pointer.has_grab(serial) && !pointer.has_grab(grab_serial);
        if keyboard_grabbed_by_other || pointer_grabbed_by_other {
            let _ = popup_grab.ungrab(PopupUngrabStrategy::All);
            return;
        }

        keyboard.set_focus(self, popup_grab.current_grab(), serial);
        keyboard.set_grab(self, PopupKeyboardGrab::new(&popup_grab), serial);
        pointer.set_grab(
            self,
            PopupPointerGrab::new(&popup_grab),
            serial,
            Focus::Keep,
        );
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: WlSeat, serial: Serial) {
        if self.session_is_locked() {
            return;
        }
        if let Some(seat) = Seat::<Desktop>::from_resource(&seat) {
            self.start_window_move(&surface, &seat, serial);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if self.session_is_locked() {
            return;
        }
        if let Some(seat) = Seat::<Desktop>::from_resource(&seat) {
            self.start_window_resize(&surface, &seat, serial, edges.into());
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.request_whole_workspace(&surface, TilingMode::Maximized);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.request_return_to_mosaic(&surface);
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        self.request_whole_workspace(&surface, TilingMode::Fullscreen);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.request_return_to_mosaic(&surface);
    }
}

impl SeatHandler for Desktop {
    type KeyboardFocus = KeyboardFocusTarget;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&KeyboardFocusTarget>) {
        let focused_client = focused
            .and_then(WaylandFocus::wl_surface)
            .and_then(|surface| self.display_handle.get_client(surface.id()).ok());
        set_data_device_focus(&self.display_handle, seat, focused_client);
        self.move_shortcut_inhibitor_to(seat, focused);
        let text_input = seat.text_input();
        text_input.leave();
        let focused_surface = focused
            .and_then(WaylandFocus::wl_surface)
            .map(|surface| surface.into_owned());
        text_input.set_focus(focused_surface);
        text_input.enter();
        // Smithay announces a focus change while it holds the keyboard's lock, and the pointer's
        // too when a popup grab ends, so asking either for its focus here would wait forever.
        self.loop_handle
            .insert_idle(Desktop::refresh_pointer_constraint);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
        self.redraw_requested = true;
    }
}

impl SelectionHandler for Desktop {
    type SelectionUserData = ();

    fn new_selection(
        &mut self,
        target: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        let Some(xwm) = self.xwm.as_mut() else {
            return;
        };
        let mime_types = source.map(|source| source.mime_types());
        if let Err(selection_error) = xwm.new_selection(target, mime_types) {
            tracing::warn!("failed to offer the clipboard to X11 apps: {selection_error}");
        }
    }

    fn send_selection(
        &mut self,
        target: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        _user_data: &(),
    ) {
        let Some(xwm) = self.xwm.as_mut() else {
            return;
        };
        if let Err(selection_error) =
            xwm.send_selection(target, mime_type, fd, self.loop_handle.clone())
        {
            tracing::warn!("failed to pass an X11 app's clipboard on: {selection_error}");
        }
    }
}

impl DataDeviceHandler for Desktop {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Desktop {}

impl ServerDndGrabHandler for Desktop {}

impl OutputHandler for Desktop {}

impl SecurityContextHandler for Desktop {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        let inserted = self
            .loop_handle
            .insert_source(source, move |client_stream, _, desktop| {
                let client_state = ClientState {
                    security_context: Some(context.clone()),
                    ..ClientState::default()
                };
                let insert_result = desktop
                    .display_handle
                    .insert_client(client_stream, Arc::new(client_state));
                if let Err(insert_error) = insert_result {
                    tracing::warn!("failed to accept a sandboxed client: {insert_error}");
                }
            });
        if let Err(insert_error) = inserted {
            tracing::warn!("failed to listen for sandboxed clients: {insert_error}");
        }
    }
}

impl TabletSeatHandler for Desktop {}

delegate_compositor!(Desktop);
delegate_shm!(Desktop);
delegate_dmabuf!(Desktop);
delegate_xdg_shell!(Desktop);
delegate_xdg_foreign!(Desktop);
delegate_xdg_dialog!(Desktop);

impl XdgForeignHandler for Desktop {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.xdg_foreign_state
    }
}

impl XdgDialogHandler for Desktop {}
delegate_seat!(Desktop);
delegate_cursor_shape!(Desktop);
delegate_data_device!(Desktop);
delegate_output!(Desktop);
delegate_security_context!(Desktop);
delegate_text_input_manager!(Desktop);
delegate_input_method_manager!(Desktop);
delegate_virtual_keyboard_manager!(Desktop);
delegate_ext_data_control!(Desktop);
delegate_keyboard_shortcuts_inhibit!(Desktop);
delegate_xdg_decoration!(Desktop);

impl DataControlHandler for Desktop {
    fn data_control_state(&self) -> &DataControlState {
        &self.data_control_state
    }
}

impl KeyboardShortcutsInhibitHandler for Desktop {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.keyboard_shortcuts_inhibit_state
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let inhibitor_has_focus = keyboard
            .current_focus()
            .and_then(|focus| focus.wl_surface().map(|surface| surface.into_owned()))
            .is_some_and(|focused_surface| focused_surface == *inhibitor.wl_surface());
        if inhibitor_has_focus {
            inhibitor.activate();
            self.shortcut_inhibited_surface = Some(inhibitor.wl_surface().clone());
        }
    }

    fn inhibitor_destroyed(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        if self.shortcut_inhibited_surface.as_ref() == Some(inhibitor.wl_surface()) {
            self.shortcut_inhibited_surface = None;
        }
    }
}

impl XdgDecorationHandler for Desktop {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        ask_for_client_side_decorations(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        ask_for_client_side_decorations(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        ask_for_client_side_decorations(&toplevel);
    }
}

fn ask_for_client_side_decorations(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| state.decoration_mode = Some(DecorationMode::ClientSide));
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

impl Desktop {
    pub fn release_shortcut_inhibitor(&mut self) {
        let Some(surface) = self.shortcut_inhibited_surface.take() else {
            return;
        };
        if let Some(inhibitor) = self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface) {
            inhibitor.inactivate();
        }
    }

    // Takes the new focus rather than reading it, as Smithay holds the keyboard
    // locked while announcing a focus change.
    fn move_shortcut_inhibitor_to(
        &mut self,
        seat: &Seat<Self>,
        focused: Option<&KeyboardFocusTarget>,
    ) {
        self.release_shortcut_inhibitor();
        let Some(surface) = focused.and_then(WaylandFocus::wl_surface) else {
            return;
        };
        let Some(inhibitor) = seat.keyboard_shortcuts_inhibitor_for_surface(&surface) else {
            return;
        };
        inhibitor.activate();
        self.shortcut_inhibited_surface = Some(surface.into_owned());
    }
}

const BELL_COMMAND: [&str; 3] = ["canberra-gtk-play", "-i", "bell"];
const LARGEST_ICON_SIZE_SHOWN: i32 = 48;

pub fn advertise_bell_and_icon_protocols(display_handle: &DisplayHandle) {
    smithay::wayland::xdg_system_bell::XdgSystemBellState::new::<Desktop>(display_handle);
    smithay::wayland::xdg_toplevel_icon::XdgToplevelIconManager::new::<Desktop>(display_handle)
        .add_icon_size(LARGEST_ICON_SIZE_SHOWN);
}

impl smithay::wayland::xdg_system_bell::XdgSystemBellHandler for Desktop {
    fn ring(&mut self, _surface: Option<WlSurface>) {
        if self.session_is_locked() {
            return;
        }
        self.spawn_command(&BELL_COMMAND.map(str::to_string));
    }
}

impl smithay::wayland::xdg_toplevel_icon::XdgToplevelIconHandler for Desktop {}

smithay::delegate_xdg_system_bell!(Desktop);
smithay::delegate_xdg_toplevel_icon!(Desktop);

pub fn advertise_input_method_protocols(display_handle: &DisplayHandle) {
    TextInputManagerState::new::<Desktop>(display_handle);
    InputMethodManagerState::new::<Desktop, _>(display_handle, client_is_outside_any_sandbox);
    VirtualKeyboardManagerState::new::<Desktop, _>(display_handle, client_is_outside_any_sandbox);
    XdgDecorationState::new::<Desktop>(display_handle);
}

impl InputMethodHandler for Desktop {
    fn new_popup(&mut self, surface: InputMethodPopupSurface) {
        place_below_the_text_cursor(&surface);
        if let Err(track_error) = self.popups.track_popup(PopupKind::InputMethod(surface)) {
            tracing::warn!("failed to track the input method popup: {track_error}");
        }
        self.redraw_requested = true;
    }

    fn dismiss_popup(&mut self, _surface: InputMethodPopupSurface) {
        self.redraw_requested = true;
    }

    fn popup_repositioned(&mut self, surface: InputMethodPopupSurface) {
        place_below_the_text_cursor(&surface);
        self.redraw_requested = true;
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.window_for_surface(parent)
            .map(|window| window.geometry())
            .unwrap_or_default()
    }
}

fn place_below_the_text_cursor(popup: &InputMethodPopupSurface) {
    let text_cursor = popup.text_input_rectangle();
    popup.set_location(text_cursor.loc + Point::from((0, text_cursor.size.h)));
}
