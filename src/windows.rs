use std::time::Duration;

use smithay::{
    desktop::{Window, WindowSurfaceType},
    input::pointer::MotionEvent,
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Physical, Point, Rectangle, SERIAL_COUNTER, Scale, Size},
    wayland::{
        compositor::{get_parent, with_states},
        seat::WaylandFocus,
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};

use crate::{
    focus::KeyboardFocusTarget,
    output_scale::tell_window_its_scale,
    pointer_constraints::ActivePointerConstraint,
    state::Desktop,
    tiling::{
        TilingMode, dialog_parent, is_dialog, make_dialog, mark_recently_used, miniature_region,
        remember_preferred_size, rubber_band_is_moving, set_tiling_mode,
        spawn_animation_is_running, start_spawn_animation, tiling_mode,
    },
};

pub(crate) type PointerMotionFocus = (Option<(WlSurface, Point<f64, Logical>)>, Option<Scale<f64>>);

pub struct WindowAwaitingFirstBuffer {
    pub window: Window,
    pub monitor_index: usize,
}

fn toplevel_is_modal(toplevel: &ToplevelSurface) -> bool {
    with_states(toplevel.wl_surface(), |surface_states| {
        surface_states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .is_some_and(|toplevel_data| toplevel_data.lock().unwrap().modal)
    })
}

fn toplevel_is_dialog(toplevel: &ToplevelSurface) -> bool {
    toplevel.parent().is_some() || toplevel_is_modal(toplevel)
}

fn initial_configure_was_sent(surface: &WlSurface) -> bool {
    with_states(surface, |surface_states| {
        surface_states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .is_some_and(|toplevel_data| toplevel_data.lock().unwrap().initial_configure_sent)
    })
}

impl Desktop {
    pub fn monitor_size(&self, monitor_index: usize) -> Option<Size<i32, Logical>> {
        let monitor = self.monitors.get(monitor_index)?;
        Some(self.space.output_geometry(&monitor.output)?.size)
    }

    pub fn output_size(&self, output: &Output) -> Option<Size<i32, Physical>> {
        let geometry = self.space.output_geometry(output)?;
        let scale = output.current_scale().fractional_scale();
        Some(geometry.size.to_f64().to_physical(scale).to_i32_round())
    }

    pub fn placed_windows(&self) -> impl Iterator<Item = &Window> {
        self.monitors
            .iter()
            .flat_map(|monitor| monitor.all_windows())
    }

    pub fn add_window(&mut self, toplevel: ToplevelSurface) {
        let monitor_index = self
            .focused_window
            .as_ref()
            .and_then(|focused| self.monitor_index_holding(focused))
            .unwrap_or_else(|| self.monitor_index_under_pointer());
        let window = Window::new_wayland_window(toplevel);
        tell_window_its_scale(&window, &self.monitors[monitor_index].output);
        self.windows_awaiting_first_buffer
            .push(WindowAwaitingFirstBuffer {
                window,
                monitor_index,
            });
    }

    pub fn remove_window(&mut self, toplevel: &ToplevelSurface) {
        self.windows_awaiting_first_buffer
            .retain(|awaiting| awaiting.window.toplevel() != Some(toplevel));

        let closed_window = self
            .placed_windows()
            .find(|window| window.toplevel() == Some(toplevel))
            .cloned();
        if let Some(closed_window) = closed_window {
            self.remove_placed_window(&closed_window);
        }
    }

    pub fn remove_placed_window(&mut self, closed_window: &Window) {
        let closed_window = closed_window.clone();
        self.forget_window_in_switcher(&closed_window);
        self.start_closing_animation(&closed_window);
        self.space.unmap_elem(&closed_window);
        if self.dragged_window.as_ref() == Some(&closed_window) {
            self.dragged_window = None;
        }
        if self
            .window_resize
            .as_ref()
            .is_some_and(|resize| resize.window == closed_window)
        {
            self.window_resize = None;
        }
        let owning_monitor_index = self.monitor_index_holding(&closed_window);
        if let Some(monitor_index) = owning_monitor_index {
            self.clear_mosaic_drag_preview(monitor_index);
        }
        let shown_before = owning_monitor_index.map(|monitor_index| {
            (
                monitor_index,
                self.shown_window_positions(monitor_index, &closed_window),
            )
        });
        for monitor in &mut self.monitors {
            monitor.forget_window(&closed_window);
        }
        if let Some((monitor_index, shown_before)) = shown_before {
            self.retile_monitor(monitor_index);
            self.glide_aside_from_shown_positions(monitor_index, shown_before, Duration::ZERO);
        }

        if self.focused_window.as_ref() != Some(&closed_window) {
            return;
        }
        let window_to_focus = dialog_parent(&closed_window)
            .filter(|parent| self.space.element_location(parent).is_some())
            .or_else(|| self.topmost_placed_window());
        self.focus_window_after_focused_surface_left(window_to_focus.as_ref());
    }

    pub fn topmost_placed_window(&self) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|window| self.monitor_index_holding(window).is_some())
            .cloned()
    }

    pub fn topmost_placed_window_except(&self, excluded: &Window) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|window| *window != excluded && self.monitor_index_holding(window).is_some())
            .cloned()
    }

    pub fn retile_every_monitor(&mut self) {
        for monitor_index in 0..self.monitors.len() {
            self.retile_monitor(monitor_index);
        }
    }

    pub fn handle_toplevel_commit(&mut self, surface: &WlSurface) {
        let awaiting_index = self
            .windows_awaiting_first_buffer
            .iter()
            .position(|awaiting| {
                awaiting
                    .window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == surface)
            });
        let Some(awaiting_index) = awaiting_index else {
            return;
        };

        if !initial_configure_was_sent(surface) {
            self.windows_awaiting_first_buffer[awaiting_index]
                .window
                .toplevel()
                .unwrap()
                .send_configure();
            return;
        }

        let window = &self.windows_awaiting_first_buffer[awaiting_index].window;
        window.on_commit();
        let has_buffer = !window.bbox().is_empty();
        if !has_buffer {
            return;
        }

        let awaiting = self.windows_awaiting_first_buffer.remove(awaiting_index);
        // A client may be born fullscreen (Wine sets _NET_WM_STATE_FULLSCREEN before
        // mapping, which arrives in the initial configure rather than as a
        // set_fullscreen request): adopt the requested state at placement time.
        if let Some(toplevel) = awaiting.window.toplevel() {
            let requested = toplevel.current_state().states;
            if tiling_mode(&awaiting.window) != TilingMode::Fullscreen
                && requested.contains(xdg_toplevel::State::Fullscreen)
            {
                tracing::info!("a new window was born fullscreen");
                set_tiling_mode(&awaiting.window, TilingMode::Fullscreen);
            } else if tiling_mode(&awaiting.window) != TilingMode::Maximized
                && requested.contains(xdg_toplevel::State::Maximized)
            {
                set_tiling_mode(&awaiting.window, TilingMode::Maximized);
            }
        }
        let mut monitor_index = awaiting.monitor_index;
        // A window too big for its monitor (a game whose saved resolution exceeds
        // the small screen) lands on a monitor that fits it instead of spawning
        // cropped; dialogs stay with their parent regardless.
        let requested_size = awaiting.window.geometry().size;
        let fits = |desktop: &Self, monitor_index: usize| {
            desktop.monitor_areas(monitor_index).is_some_and(|areas| {
                requested_size.w <= areas.whole.size.w && requested_size.h <= areas.whole.size.h
            })
        };
        if !awaiting.window.toplevel().is_some_and(toplevel_is_dialog)
            && !fits(self, monitor_index)
            && let Some(fitting_index) = (0..self.monitors.len()).find(|index| fits(self, *index))
        {
            tracing::info!(
                "a {}x{} window does not fit monitor {}, spawning it on monitor {} instead",
                requested_size.w,
                requested_size.h,
                monitor_index,
                fitting_index,
            );
            monitor_index = fitting_index;
        }
        if let Some(toplevel) = awaiting
            .window
            .toplevel()
            .filter(|toplevel| toplevel_is_dialog(toplevel))
        {
            let parent = toplevel.parent().and_then(|parent_surface| {
                self.placed_windows()
                    .find(|window| {
                        window
                            .toplevel()
                            .is_some_and(|candidate| *candidate.wl_surface() == parent_surface)
                    })
                    .cloned()
            });
            monitor_index = self.adopt_dialog(&awaiting.window, parent, monitor_index);
        }
        remember_preferred_size(&awaiting.window);
        mark_recently_used(&awaiting.window);
        start_spawn_animation(&awaiting.window);
        let activate = self.should_focus_new_window(&awaiting.window);
        self.place_window_with_activation(awaiting.window.clone(), monitor_index, activate);
        if activate {
            if self.switcher_is_open() {
                self.cancel_window_switcher();
            }
            if self.overview_is_open {
                self.set_overview_open(false);
            }
            self.focus_window(Some(&awaiting.window));
        }
    }

    pub fn adopt_dialog(
        &mut self,
        dialog: &Window,
        parent: Option<Window>,
        fallback_monitor_index: usize,
    ) -> usize {
        let monitor_index = parent
            .as_ref()
            .and_then(|parent| self.monitor_index_holding(parent))
            .unwrap_or(fallback_monitor_index);
        make_dialog(dialog, parent);
        self.center_dialog_over_parent(dialog, monitor_index);
        monitor_index
    }

    fn shown_dialogs_of(&self, parent: &Window) -> Vec<Window> {
        self.placed_windows()
            .filter(|window| {
                is_dialog(window)
                    && dialog_parent(window).as_ref() == Some(parent)
                    && self.space.element_location(window).is_some()
            })
            .cloned()
            .collect()
    }

    fn raise_window(&mut self, window: &Window) {
        self.space.raise_element(window, true);
        self.move_window_to_top_of_its_workspace(window);
    }

    pub fn focus_window(&mut self, window: Option<&Window>) {
        let modal_dialog = window.and_then(|window| {
            self.shown_dialogs_of(window)
                .into_iter()
                .find(|dialog| dialog.toplevel().is_some_and(toplevel_is_modal))
        });
        let window = modal_dialog.as_ref().or(window);
        let serial = SERIAL_COUNTER.next_serial();
        let keyboard = self.keyboard.clone();
        let focus_target = self.keyboard_focus_target_for(window);
        if keyboard.current_focus() != focus_target {
            self.activation.focus_generation = self.activation.focus_generation.wrapping_add(1);
        }
        keyboard.set_focus(self, focus_target, serial);
        self.focused_window = window.cloned();
        self.miniature_hover = None;

        if let Some(window) = window {
            mark_recently_used(window);
            let restoring_miniature = miniature_region(window).is_some();
            if restoring_miniature && let Some(monitor_index) = self.monitor_index_holding(window) {
                self.retile_monitor(monitor_index);
            }
            let family_root = dialog_parent(window).unwrap_or_else(|| window.clone());
            self.raise_window(&family_root);
            for dialog in self.shown_dialogs_of(&family_root) {
                self.raise_window(&dialog);
            }
            self.raise_window(window);
        }
        for toplevel in self.space.elements().filter_map(Window::toplevel) {
            toplevel.send_pending_configure();
        }
        self.refresh_pointer_focus();
    }

    pub fn focus_window_after_focused_surface_left(&mut self, window: Option<&Window>) {
        let focus_generation_of_the_surface_that_left = self.activation.focus_generation;
        self.focus_window(window);
        self.activation.focus_generation = focus_generation_of_the_surface_that_left;
    }

    fn keyboard_focus_target_for(&self, window: Option<&Window>) -> Option<KeyboardFocusTarget> {
        if self.session_is_locked() {
            return self.lock_surface_for_keyboard();
        }
        if let Some(layer) = self.layer_wanting_keyboard_exclusively() {
            return Some(KeyboardFocusTarget::Surface(layer.wl_surface().clone()));
        }
        window.map(KeyboardFocusTarget::for_window)
    }

    fn move_window_to_top_of_its_workspace(&mut self, window: &Window) {
        for workspace in self
            .monitors
            .iter_mut()
            .flat_map(|monitor| &mut monitor.workspaces)
        {
            let windows = &mut workspace.windows_bottom_to_top;
            if let Some(position) = windows.iter().position(|held| held == window) {
                let raised_window = windows.remove(position);
                windows.push(raised_window);
            }
        }
    }

    pub fn focus_next_window(&mut self) {
        let monitor = &self.monitors[self.monitor_index_under_pointer()];
        let bottom_window = monitor.active_workspace().windows_bottom_to_top.first();
        let bottom_window = bottom_window.cloned();
        self.focus_window(bottom_window.as_ref());
    }

    pub fn close_focused_window(&self) {
        let Some(window) = self.focused_window.as_ref() else {
            return;
        };
        close_window(window);
    }

    pub fn surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.session_is_locked() {
            return self.lock_surface_under(location);
        }
        if self.overview_is_open {
            return self.overview_layer_surface_under(location);
        }
        if self.switcher_is_active() {
            return None;
        }
        self.surface_under_layers_above_windows(location)
            .or_else(|| self.window_surface_under(location))
            .or_else(|| self.surface_under_layers_below_windows(location))
    }

    pub(crate) fn fullscreen_fill(
        &self,
        window: &Window,
    ) -> Option<(Rectangle<i32, Logical>, Scale<f64>)> {
        if tiling_mode(window) != TilingMode::Fullscreen {
            return None;
        }
        let monitor_index = self.monitor_index_holding(window)?;
        let rect = self.monitor_areas(monitor_index)?.whole;
        let geometry = window.geometry();
        if geometry.size.w <= 0 || geometry.size.h <= 0 || geometry.size == rect.size {
            return None;
        }
        Some((
            rect,
            Scale {
                x: rect.size.w as f64 / geometry.size.w as f64,
                y: rect.size.h as f64 / geometry.size.h as f64,
            },
        ))
    }

    /// True when the topmost window on this output's active workspace is fullscreen and its
    /// rendered geometry covers the whole output (natively or via the fill stretch), with no
    /// monitor transition animations in progress. Everything below such a window is invisible,
    /// so renderers may cull it, and Smithay can give the window a clear shot at direct
    /// scan-out on the primary plane.
    pub(crate) fn fullscreen_window_covers_output(&self, output: &Output) -> bool {
        let Some(monitor) = self
            .monitors
            .iter()
            .find(|monitor| monitor.output == *output)
        else {
            return false;
        };
        if monitor.workspace_slide.is_some() || monitor.window_swap_animation.is_some() {
            return false;
        }
        let Some(window) = monitor.active_workspace().windows_bottom_to_top.last() else {
            return false;
        };
        if tiling_mode(window) != TilingMode::Fullscreen
            || spawn_animation_is_running(window)
            || rubber_band_is_moving(window)
        {
            return false;
        }
        if self.fullscreen_fill(window).is_some() {
            return true; // fill-stretched over the whole monitor rect
        }
        self.monitor_index_holding(window)
            .and_then(|monitor_index| self.monitor_areas(monitor_index))
            .is_some_and(|areas| window.geometry().size == areas.whole.size)
    }

    pub(crate) fn fullscreen_fill_for_surface(&self, surface: &WlSurface) -> Option<Scale<f64>> {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let window = self.placed_windows().find(|window| {
            window
                .wl_surface()
                .is_some_and(|window_root| window_root.as_ref() == &root)
        })?;
        self.fullscreen_fill(window).map(|(_, stretch)| stretch)
    }

    pub(crate) fn pointer_motion_focus(
        &self,
        location: Point<f64, Logical>,
        under: Option<(WlSurface, Point<f64, Logical>)>,
    ) -> PointerMotionFocus {
        let Some((surface, origin)) = under else {
            return (None, None);
        };
        let Some(stretch) = self.fullscreen_fill_for_surface(&surface) else {
            return (Some((surface, origin)), None);
        };
        let in_surface = Point::from((
            (location.x - origin.x) / stretch.x,
            (location.y - origin.y) / stretch.y,
        ));
        (Some((surface, location - in_surface)), Some(stretch))
    }

    fn window_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if let Some((window, window_location)) = self.space.element_under(location) {
            if let Some((rect, stretch)) = self.fullscreen_fill(window) {
                let geometry = window.geometry();
                let point_in_window = Point::from((
                    geometry.loc.x as f64 + (location.x - rect.loc.x as f64) / stretch.x,
                    geometry.loc.y as f64 + (location.y - rect.loc.y as f64) / stretch.y,
                ));
                let (surface, surface_location) =
                    window.surface_under(point_in_window, WindowSurfaceType::ALL)?;
                let origin = Point::from((
                    rect.loc.x as f64 + (surface_location.x - geometry.loc.x) as f64 * stretch.x,
                    rect.loc.y as f64 + (surface_location.y - geometry.loc.y) as f64 * stretch.y,
                ));
                return Some((surface, origin));
            }
            let location_in_window = location - window_location.to_f64();
            let (surface, surface_location) =
                window.surface_under(location_in_window, WindowSurfaceType::ALL)?;
            return Some((surface, (surface_location + window_location).to_f64()));
        }
        for window in self.space.elements() {
            let Some((rect, stretch)) = self.fullscreen_fill(window) else {
                continue;
            };
            if !rect.to_f64().contains(location) {
                continue;
            }
            let geometry = window.geometry();
            let point_in_window = Point::from((
                geometry.loc.x as f64 + (location.x - rect.loc.x as f64) / stretch.x,
                geometry.loc.y as f64 + (location.y - rect.loc.y as f64) / stretch.y,
            ));
            let (surface, surface_location) =
                window.surface_under(point_in_window, WindowSurfaceType::ALL)?;
            let origin = Point::from((
                rect.loc.x as f64 + (surface_location.x - geometry.loc.x) as f64 * stretch.x,
                rect.loc.y as f64 + (surface_location.y - geometry.loc.y) as f64 * stretch.y,
            ));
            return Some((surface, origin));
        }
        None
    }

    pub fn refresh_pointer_focus(&mut self) {
        let constraint = self.active_pointer_constraint_on_focus();
        if matches!(constraint, Some(ActivePointerConstraint::Locked)) {
            return;
        }
        let pointer = self.pointer.clone();
        let location = pointer.current_location();
        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: self.start_time.elapsed().as_millis() as u32,
        };
        let under = match constraint {
            Some(ActivePointerConstraint::Confined) => self
                .constrained_surface_focus(location)
                .or_else(|| self.surface_under(location)),
            _ => self.surface_under(location),
        };
        let (focus, _) = self.pointer_motion_focus(location, under);
        pointer.motion(self, focus, &motion_event);
        pointer.frame(self);
    }
}

pub fn close_window(window: &Window) {
    if let Some(toplevel) = window.toplevel() {
        toplevel.send_close();
    }
}
