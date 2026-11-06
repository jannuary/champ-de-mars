use std::{os::fd::OwnedFd, process::Stdio};

use smithay::{
    delegate_xwayland_shell,
    desktop::Window,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, Size},
    wayland::{
        selection::{
            SelectionTarget,
            data_device::{
                clear_data_device_selection, current_data_device_selection_userdata,
                request_data_device_client_selection, set_data_device_selection,
            },
        },
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
        xwm::{Reorder, ResizeEdge, WmWindowType, XwmId},
    },
};

use crate::{
    focus::KeyboardFocusTarget,
    state::Desktop,
    tiling::{TilingMode, mark_recently_used, remember_preferred_size, set_tiling_mode},
};

impl Desktop {
    pub fn start_xwayland(&mut self) {
        let spawned = XWayland::spawn(
            &self.display_handle,
            None,
            std::iter::empty::<(String, String)>(),
            true,
            Stdio::null(),
            Stdio::null(),
            |_| (),
        );
        let (xwayland, client) = match spawned {
            Ok(spawned) => spawned,
            Err(spawn_error) => {
                tracing::warn!("X11 apps won't run: failed to start Xwayland: {spawn_error}");
                self.finish_startup();
                return;
            }
        };

        let inserted = self
            .loop_handle
            .insert_source(xwayland, move |event, _, desktop| {
                match event {
                    XWaylandEvent::Ready {
                        x11_socket,
                        display_number,
                    } => {
                        let wm = X11Wm::start_wm(
                            desktop.loop_handle.clone(),
                            x11_socket,
                            client.clone(),
                        );
                        match wm {
                            Ok(mut wm) => {
                                desktop.set_x11_root_cursor(&mut wm);
                                desktop.xwm = Some(wm);
                                desktop.x_display = Some(display_number);
                                tracing::info!("Xwayland is ready on DISPLAY=:{display_number}");
                            }
                            Err(wm_error) => {
                                tracing::warn!("failed to start the X11 window manager: {wm_error}")
                            }
                        }
                    }
                    XWaylandEvent::Error => tracing::warn!("Xwayland exited during startup"),
                }
                desktop.finish_startup();
            });
        if let Err(insert_error) = inserted {
            tracing::warn!("X11 apps won't run: failed to watch Xwayland: {insert_error}");
            self.finish_startup();
        }
    }

    fn set_x11_root_cursor(&self, wm: &mut X11Wm) {
        let Some(image) = self.cursor_theme.default_image() else {
            return;
        };
        let set_cursor = wm.set_cursor(
            &image.pixels_rgba,
            Size::from((image.width as u16, image.height as u16)),
            Point::from((image.xhot as u16, image.yhot as u16)),
        );
        if let Err(cursor_error) = set_cursor {
            tracing::warn!("failed to set the X11 cursor: {cursor_error}");
        }
    }

    fn managed_x11_window(&self, surface: &X11Surface) -> Option<Window> {
        self.placed_windows()
            .find(|window| window.x11_surface() == Some(surface))
            .cloned()
    }

    fn unmanaged_x11_window(&self, surface: &X11Surface) -> Option<Window> {
        self.unmanaged_windows
            .iter()
            .find(|window| window.x11_surface() == Some(surface))
            .cloned()
    }

    fn manage_x11_window(&mut self, surface: X11Surface) {
        let mode = if surface.is_fullscreen() {
            TilingMode::Fullscreen
        } else if surface.is_maximized() {
            TilingMode::Maximized
        } else {
            TilingMode::Mosaic
        };
        let transient_parent_id = surface.is_transient_for();
        let is_x11_dialog =
            transient_parent_id.is_some() || surface.window_type() == Some(WmWindowType::Dialog);
        let window = Window::new_x11_window(surface);
        set_tiling_mode(&window, mode);
        remember_preferred_size(&window);
        mark_recently_used(&window);
        let mut monitor_index = self.monitor_index_under_pointer();
        if is_x11_dialog {
            let parent = transient_parent_id.and_then(|parent_id| {
                self.placed_windows()
                    .find(|candidate| {
                        candidate
                            .x11_surface()
                            .is_some_and(|surface| surface.window_id() == parent_id)
                    })
                    .cloned()
            });
            monitor_index = self.adopt_dialog(&window, parent, monitor_index);
        }
        let activate = self.should_focus_new_window(&window);
        self.place_window_with_activation(window.clone(), monitor_index, activate);
        if activate {
            if self.overview_is_open {
                self.set_overview_open(false);
            }
            self.focus_window(Some(&window));
        }
    }

    fn show_unmanaged_x11_window(&mut self, surface: X11Surface) {
        let location = surface.geometry().loc;
        let window = Window::new_x11_window(surface);
        self.space.map_element(window.clone(), location, false);
        self.unmanaged_windows.push(window);
        self.redraw_requested = true;
    }

    fn forget_x11_window(&mut self, surface: &X11Surface) {
        if let Some(window) = self.unmanaged_x11_window(surface) {
            self.space.unmap_elem(&window);
            self.unmanaged_windows
                .retain(|unmanaged| *unmanaged != window);
            self.redraw_requested = true;
        }
        if let Some(window) = self.managed_x11_window(surface) {
            self.remove_placed_window(&window);
        }
    }

    fn x11_window_is_focused(&self, xwm: XwmId) -> bool {
        let focus = self.seat.get_keyboard().unwrap().current_focus();
        matches!(focus, Some(KeyboardFocusTarget::X11(surface)) if surface.xwm_id() == Some(xwm))
    }
}

impl XWaylandShellHandler for Desktop {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _xwm: XwmId, _wl_surface: WlSurface, surface: X11Surface) {
        let Some(window) = self.managed_x11_window(&surface) else {
            return;
        };
        if self.focused_window.as_ref() == Some(&window) {
            let keyboard = self.seat.get_keyboard().unwrap();
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            keyboard.set_focus(self, None, serial);
            self.focus_window(Some(&window));
        }
    }
}

impl XwmHandler for Desktop {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm
            .as_mut()
            .expect("X11 events only arrive while the window manager runs")
    }

    fn new_window(&mut self, _xwm: XwmId, _surface: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _surface: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Err(map_error) = surface.set_mapped(true) {
            tracing::warn!("failed to map an X11 window: {map_error}");
            return;
        }
        match surface.is_popup() {
            true => self.show_unmanaged_x11_window(surface),
            false => self.manage_x11_window(surface),
        }
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.show_unmanaged_x11_window(surface);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.forget_x11_window(&surface);
        if !surface.is_override_redirect() {
            let _ = surface.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.forget_x11_window(&surface);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        _x: Option<i32>,
        _y: Option<i32>,
        width: Option<u32>,
        height: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        if self.managed_x11_window(&surface).is_some() {
            let _ = surface.configure(None);
            return;
        }
        let mut geometry = surface.geometry();
        if let Some(width) = width {
            geometry.size.w = width as i32;
        }
        if let Some(height) = height {
            geometry.size.h = height as i32;
        }
        let _ = surface.configure(geometry);
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        if let Some(window) = self.unmanaged_x11_window(&surface) {
            self.space.map_element(window, geometry.loc, false);
            self.redraw_requested = true;
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.managed_x11_window(&surface) {
            self.give_window_whole_workspace(&window, TilingMode::Maximized);
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.managed_x11_window(&surface) {
            self.return_window_to_mosaic(&window);
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.managed_x11_window(&surface) {
            self.give_window_whole_workspace(&window, TilingMode::Fullscreen);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.managed_x11_window(&surface) {
            self.return_window_to_mosaic(&window);
        }
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        _button: u32,
        resize_edge: ResizeEdge,
    ) {
        if let Some(window) = self.managed_x11_window(&surface) {
            self.start_x11_window_resize(&window, resize_edge.into());
        }
    }

    fn move_request(&mut self, _xwm: XwmId, surface: X11Surface, _button: u32) {
        if let Some(window) = self.managed_x11_window(&surface) {
            self.start_x11_window_move(&window);
        }
    }

    fn allow_selection_access(&mut self, xwm: XwmId, _selection: SelectionTarget) -> bool {
        self.x11_window_is_focused(xwm)
    }

    fn send_selection(
        &mut self,
        _xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
    ) {
        if selection != SelectionTarget::Clipboard {
            return;
        }
        if let Err(request_error) = request_data_device_client_selection(&self.seat, mime_type, fd)
        {
            tracing::warn!("failed to hand the clipboard to an X11 app: {request_error}");
        }
    }

    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        if selection == SelectionTarget::Clipboard {
            set_data_device_selection(&self.display_handle, &self.seat, mime_types, ());
        }
    }

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        let clipboard_came_from_x11 = current_data_device_selection_userdata(&self.seat).is_some();
        if selection == SelectionTarget::Clipboard && clipboard_came_from_x11 {
            clear_data_device_selection(&self.display_handle, &self.seat);
        }
    }

    fn disconnected(&mut self, _xwm: XwmId) {
        tracing::warn!("Xwayland disconnected, so X11 apps won't run any more");
        self.xwm = None;
        self.x_display = None;
    }
}

delegate_xwayland_shell!(Desktop);
