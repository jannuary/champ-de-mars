use smithay::{
    backend::{
        input::{
            AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
            KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        session::Session,
    },
    desktop::Window,
    input::{
        keyboard::{FilterResult, Keysym, ModifiersState, keysyms},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial},
    wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat,
};

use crate::{
    custom_shortcuts::media_key_command,
    pointer_constraints::{PointerConstraintEffect, clamp_into},
    state::Desktop,
    tiling::{Direction, Side},
    workspaces::{MonitorDirection, WorkspaceTarget},
};

const MAXIMUM_SUPER_TAP_MILLISECONDS: u32 = 250;
const FIRST_VT_KEYSYM: u32 = keysyms::KEY_XF86Switch_VT_1;
const LAST_VT_KEYSYM: u32 = keysyms::KEY_XF86Switch_VT_12;
const LEGACY_SCROLL_STEP_PIXELS: f64 = 15.0;
const V120_UNITS_PER_STEP: f64 = 120.0;
const LAST_PIXEL_OFFSET: f64 = 1.0;
const TOUCHPAD_PIXELS_PER_WORKSPACE: f64 = 60.0;
const SCROLL_AMOUNT_PER_WORKSPACE: f64 = 1.0;
pub const EVDEV_LEFT_BUTTON: u32 = 0x110;
const EVDEV_RIGHT_BUTTON: u32 = 0x111;

#[derive(Clone, Copy)]
pub enum CompositorModifier {
    Super,
    Alt,
}

impl CompositorModifier {
    fn is_held(self, modifiers: &ModifiersState) -> bool {
        match self {
            Self::Super => modifiers.logo,
            Self::Alt => modifiers.alt,
        }
    }

    fn swap_modifier_is_held(self, modifiers: &ModifiersState) -> bool {
        match self {
            Self::Super => modifiers.alt,
            Self::Alt => modifiers.ctrl,
        }
    }
}

enum CompositorAction {
    SpawnTerminal,
    StartRegionScreenshot,
    CancelRegionScreenshot,
    CycleKeyboardLayout,
    LockSession,
    RunCustomShortcut(String),
    FocusNextWindow,
    ToggleOverview,
    CloseOverview,
    IgnoreOverviewKey,
    IgnoreMediaKeyRelease,
    IgnoreReleaseOfInterceptedKey,
    ReleaseShortcutInhibitor,
    CloseFocusedWindow,
    Quit,
    SwitchVirtualTerminal(i32),
    SwitchWorkspace(WorkspaceTarget),
    MoveWindowToWorkspace(WorkspaceTarget),
    MoveWindowToMonitor(MonitorDirection),
    MaximizeWindow,
    RestoreWindow,
    TileWindowToward(Side),
    SwapWindow(Direction),
}

fn virtual_terminal_for_keysym(keysym: Keysym) -> Option<i32> {
    let raw_keysym = keysym.raw();
    (FIRST_VT_KEYSYM..=LAST_VT_KEYSYM)
        .contains(&raw_keysym)
        .then(|| (raw_keysym - FIRST_VT_KEYSYM + 1) as i32)
}

fn workspace_target_for_keysym(keysym: Keysym) -> Option<WorkspaceTarget> {
    match keysym {
        Keysym::Page_Up => Some(WorkspaceTarget::Previous),
        Keysym::Page_Down => Some(WorkspaceTarget::Next),
        Keysym::Home => Some(WorkspaceTarget::First),
        Keysym::End => Some(WorkspaceTarget::Last),
        _ => None,
    }
}

fn direction_for_keysym(keysym: Keysym) -> Option<Direction> {
    match keysym {
        Keysym::Left => Some(Direction::Left),
        Keysym::Right => Some(Direction::Right),
        Keysym::Up => Some(Direction::Up),
        Keysym::Down => Some(Direction::Down),
        _ => None,
    }
}

fn compositor_action_for_keysym(
    keysym: Keysym,
    shift_is_held: bool,
    swap_modifier_is_held: bool,
) -> Option<CompositorAction> {
    if swap_modifier_is_held && let Some(direction) = direction_for_keysym(keysym) {
        return Some(CompositorAction::SwapWindow(direction));
    }
    if let Some(target) = workspace_target_for_keysym(keysym) {
        return Some(match shift_is_held {
            true => CompositorAction::MoveWindowToWorkspace(target),
            false => CompositorAction::SwitchWorkspace(target),
        });
    }
    match keysym {
        Keysym::Left if shift_is_held => Some(CompositorAction::MoveWindowToMonitor(
            MonitorDirection::Left,
        )),
        Keysym::Right if shift_is_held => Some(CompositorAction::MoveWindowToMonitor(
            MonitorDirection::Right,
        )),
        Keysym::Left => Some(CompositorAction::TileWindowToward(Side::Left)),
        Keysym::Right => Some(CompositorAction::TileWindowToward(Side::Right)),
        Keysym::Up => Some(CompositorAction::MaximizeWindow),
        Keysym::Down => Some(CompositorAction::RestoreWindow),
        Keysym::Return => Some(CompositorAction::SpawnTerminal),
        Keysym::n => Some(CompositorAction::FocusNextWindow),
        Keysym::o => Some(CompositorAction::ToggleOverview),
        Keysym::q => Some(CompositorAction::CloseFocusedWindow),
        Keysym::s if shift_is_held => Some(CompositorAction::StartRegionScreenshot),
        Keysym::space if shift_is_held => Some(CompositorAction::CycleKeyboardLayout),
        Keysym::e if shift_is_held => Some(CompositorAction::Quit),
        _ => None,
    }
}

impl Desktop {
    pub fn process_input_event<Backend: InputBackend>(&mut self, event: InputEvent<Backend>) {
        self.redraw_requested = true;
        let comes_from_the_user = !matches!(
            event,
            InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }
        );
        if comes_from_the_user {
            self.note_user_activity();
        }
        match event {
            InputEvent::Keyboard { event } => self.process_key::<Backend>(event),
            InputEvent::PointerMotion { event } => self.process_relative_motion::<Backend>(event),
            InputEvent::PointerMotionAbsolute { event } => {
                self.process_absolute_motion::<Backend>(event)
            }
            InputEvent::PointerButton { event } => self.process_pointer_button::<Backend>(event),
            InputEvent::PointerAxis { event } => self.process_pointer_axis::<Backend>(event),
            _ => {}
        }
    }

    fn process_key<Backend: InputBackend>(&mut self, event: Backend::KeyboardKeyEvent) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let compositor_modifier = self.compositor_modifier;
        let (filter_result, modifiers_changed) = keyboard.input_intercept(
            self,
            event.key_code(),
            event.state(),
            |desktop, modifiers, keysym_handle| {
                let keysym = keysym_handle.modified_sym();
                let is_super = matches!(keysym, Keysym::Super_L | Keysym::Super_R);
                let shortcuts_are_inhibited =
                    desktop.seat.keyboard_shortcuts_inhibited() && !desktop.session_is_locked();
                if is_super && !desktop.session_is_locked() && !shortcuts_are_inhibited {
                    if event.state() == KeyState::Pressed {
                        desktop.overview_super_pressed_at = Some(event.time_msec());
                        return FilterResult::Intercept(CompositorAction::IgnoreOverviewKey);
                    }
                    if desktop
                        .overview_super_pressed_at
                        .take()
                        .is_some_and(|pressed_at| {
                            event.time_msec().wrapping_sub(pressed_at)
                                <= MAXIMUM_SUPER_TAP_MILLISECONDS
                        })
                    {
                        return FilterResult::Intercept(CompositorAction::ToggleOverview);
                    }
                    return FilterResult::Intercept(CompositorAction::IgnoreOverviewKey);
                } else if event.state() == KeyState::Pressed {
                    desktop.overview_super_pressed_at = None;
                }
                if let Some(media_key_command) = media_key_command(keysym) {
                    return FilterResult::Intercept(match event.state() {
                        KeyState::Pressed => CompositorAction::RunCustomShortcut(media_key_command),
                        KeyState::Released => CompositorAction::IgnoreMediaKeyRelease,
                    });
                }
                if event.state() != KeyState::Pressed {
                    return FilterResult::Forward;
                }
                if desktop.overview_is_open
                    && !desktop.capture_picker_open
                    && !desktop.is_selecting_region()
                    && !desktop.session_is_locked()
                    && keysym == Keysym::Escape
                {
                    return FilterResult::Intercept(CompositorAction::CloseOverview);
                }
                if desktop.overview_is_open
                    && !desktop.capture_picker_open
                    && !desktop.is_selecting_region()
                    && !desktop.session_is_locked()
                    && !is_super
                    && !compositor_modifier.is_held(modifiers)
                {
                    return FilterResult::Intercept(CompositorAction::IgnoreOverviewKey);
                }
                if desktop.is_selecting_region() && keysym == Keysym::Escape {
                    return FilterResult::Intercept(CompositorAction::CancelRegionScreenshot);
                }
                if let Some(virtual_terminal) = virtual_terminal_for_keysym(keysym) {
                    return FilterResult::Intercept(CompositorAction::SwitchVirtualTerminal(
                        virtual_terminal,
                    ));
                }
                if shortcuts_are_inhibited {
                    let releases_the_inhibitor =
                        keysym == Keysym::Escape && compositor_modifier.is_held(modifiers);
                    return match releases_the_inhibitor {
                        true => FilterResult::Intercept(CompositorAction::ReleaseShortcutInhibitor),
                        false => FilterResult::Forward,
                    };
                }
                if !compositor_modifier.is_held(modifiers) {
                    return FilterResult::Forward;
                }
                let swap_modifier_is_held = compositor_modifier.swap_modifier_is_held(modifiers);
                let has_extra_modifier = modifiers.ctrl || swap_modifier_is_held;
                if desktop.session_is_locked() {
                    return match keysym == Keysym::space && modifiers.shift {
                        true => FilterResult::Intercept(CompositorAction::CycleKeyboardLayout),
                        false => FilterResult::Forward,
                    };
                }
                let unshifted_latin_keysym = keysym_handle
                    .raw_latin_sym_or_raw_current_sym()
                    .unwrap_or(keysym);
                let is_lock_shortcut = !modifiers.shift
                    && !has_extra_modifier
                    && unshifted_latin_keysym == Keysym::l;
                if is_lock_shortcut {
                    return FilterResult::Intercept(CompositorAction::LockSession);
                }
                compositor_action_for_keysym(
                    unshifted_latin_keysym,
                    modifiers.shift,
                    swap_modifier_is_held,
                )
                    .or_else(|| {
                        desktop
                            .custom_shortcut_command(&keysym_handle, modifiers.shift)
                            .filter(|_| !has_extra_modifier)
                            .map(CompositorAction::RunCustomShortcut)
                    })
                    .map_or(FilterResult::Forward, FilterResult::Intercept)
            },
        );

        let key_code = event.key_code().raw();
        let releases_an_intercepted_key =
            event.state() == KeyState::Released && self.intercepted_key_codes.remove(&key_code);
        let filter_result = match filter_result {
            FilterResult::Forward if releases_an_intercepted_key => {
                FilterResult::Intercept(CompositorAction::IgnoreReleaseOfInterceptedKey)
            }
            FilterResult::Intercept(compositor_action) if event.state() == KeyState::Pressed => {
                self.intercepted_key_codes.insert(key_code);
                FilterResult::Intercept(compositor_action)
            }
            other => other,
        };

        let compositor_action = match filter_result {
            FilterResult::Forward => {
                let serial = SERIAL_COUNTER.next_serial();
                let surface = keyboard.current_focus().and_then(|focus| {
                    smithay::wayland::seat::WaylandFocus::wl_surface(&focus)
                        .map(|surface| surface.into_owned())
                });
                self.record_activation_input(serial, surface);
                keyboard.input_forward(
                    self,
                    event.key_code(),
                    event.state(),
                    serial,
                    event.time_msec(),
                    modifiers_changed,
                );
                None
            }
            FilterResult::Intercept(compositor_action) => {
                if modifiers_changed {
                    self.send_modifiers_to_keyboard_focus();
                }
                Some(compositor_action)
            }
        };

        if let Some(compositor_action) = compositor_action {
            self.run_compositor_action(compositor_action);
        }
        self.publish_keyboard_layout();
    }

    fn run_compositor_action(&mut self, compositor_action: CompositorAction) {
        match compositor_action {
            CompositorAction::SpawnTerminal => self.spawn_terminal(),
            CompositorAction::StartRegionScreenshot => self.open_capture_controls(),
            CompositorAction::CancelRegionScreenshot => self.cancel_region_screenshot(),
            CompositorAction::CycleKeyboardLayout => self.cycle_keyboard_layout(),
            CompositorAction::LockSession => {
                self.overview_is_open = false;
                self.overview_transition = None;
                self.lock_session();
            }
            CompositorAction::RunCustomShortcut(command) => self.run_custom_shortcut(command),
            CompositorAction::FocusNextWindow => self.focus_next_window(),
            CompositorAction::ToggleOverview => self.set_overview_open(!self.overview_is_open),
            CompositorAction::CloseOverview => self.set_overview_open(false),
            CompositorAction::IgnoreOverviewKey
            | CompositorAction::IgnoreMediaKeyRelease
            | CompositorAction::IgnoreReleaseOfInterceptedKey => {}
            CompositorAction::ReleaseShortcutInhibitor => self.release_shortcut_inhibitor(),
            CompositorAction::CloseFocusedWindow => self.close_focused_window(),
            CompositorAction::Quit => self.loop_signal.stop(),
            CompositorAction::SwitchVirtualTerminal(virtual_terminal) => {
                self.switch_virtual_terminal(virtual_terminal)
            }
            CompositorAction::SwitchWorkspace(target) => self.switch_workspace(target),
            CompositorAction::MoveWindowToWorkspace(target) => {
                self.move_focused_window_to_workspace(target)
            }
            CompositorAction::MoveWindowToMonitor(direction) => {
                self.move_focused_window_to_monitor(direction)
            }
            CompositorAction::MaximizeWindow => self.maximize_focused_window(),
            CompositorAction::RestoreWindow => self.restore_focused_window(),
            CompositorAction::TileWindowToward(side) => self.tile_focused_window_toward(side),
            CompositorAction::SwapWindow(direction) => self.swap_focused_window(direction),
        }
    }

    fn switch_virtual_terminal(&mut self, virtual_terminal: i32) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(switch_error) = session.change_vt(virtual_terminal) {
            tracing::error!(
                "failed to switch to virtual terminal {virtual_terminal}: {switch_error}"
            );
        }
    }

    fn process_relative_motion<Backend: InputBackend>(
        &mut self,
        event: Backend::PointerMotionEvent,
    ) {
        let pointer = self.seat.get_pointer().unwrap();
        let previous_location = pointer.current_location();
        let constraint = self.pointer_constraint_effect_at(previous_location);
        let location = match &constraint {
            Some(PointerConstraintEffect::Locked) => previous_location,
            Some(PointerConstraintEffect::ConfinedTo(bounds)) => {
                clamp_into(previous_location + event.delta(), *bounds)
            }
            None => self.keep_pointer_on_a_monitor(previous_location + event.delta()),
        };
        let pointer_is_locked = matches!(constraint, Some(PointerConstraintEffect::Locked));
        let under = if self.capture_picker_open && !self.session_is_locked() {
            self.capture_picker_surface_under(location)
        } else if self.overview_is_open && !self.session_is_locked() {
            None
        } else {
            self.surface_under(location)
        };

        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: event.time_msec(),
        };
        if !pointer_is_locked {
            pointer.motion(self, under.clone(), &motion_event);
        }

        let relative_motion_event = RelativeMotionEvent {
            delta: event.delta(),
            delta_unaccel: event.delta_unaccel(),
            utime: event.time(),
        };
        pointer.relative_motion(self, under, &relative_motion_event);
        pointer.frame(self);
        self.refresh_pointer_constraint();
        self.apply_window_resize();
        if !self.capture_picker_open && !self.is_selecting_region() {
            self.check_hot_spots(location);
        }
        if self.is_selecting_region() {
            self.redraw_requested = true;
        }
    }

    fn process_absolute_motion<Backend: InputBackend>(
        &mut self,
        event: Backend::PointerMotionAbsoluteEvent,
    ) {
        let Some(all_monitors) = self.bounds_of_all_monitors() else {
            return;
        };
        let host_location = event.position_transformed(all_monitors.size);
        let previous_host_location = self.last_absolute_pointer_location.replace(host_location);
        let pointer = self.seat.get_pointer().unwrap();
        let constraint = self.pointer_constraint_effect_at(pointer.current_location());
        let location = match &constraint {
            Some(PointerConstraintEffect::Locked) => pointer.current_location(),
            Some(PointerConstraintEffect::ConfinedTo(bounds)) => clamp_into(host_location, *bounds),
            None => host_location,
        };
        if matches!(constraint, Some(PointerConstraintEffect::Locked)) {
            let delta = host_location - previous_host_location.unwrap_or(host_location);
            let under = self.surface_under(location);
            pointer.relative_motion(
                self,
                under,
                &RelativeMotionEvent {
                    delta,
                    delta_unaccel: delta,
                    utime: event.time(),
                },
            );
            pointer.frame(self);
            return;
        }

        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: event.time_msec(),
        };
        let under = if self.capture_picker_open && !self.session_is_locked() {
            self.capture_picker_surface_under(location)
        } else if self.overview_is_open && !self.session_is_locked() {
            None
        } else {
            self.surface_under(location)
        };
        pointer.motion(self, under, &motion_event);
        pointer.frame(self);
        self.refresh_pointer_constraint();
        self.apply_window_resize();
        if !self.capture_picker_open && !self.is_selecting_region() {
            self.check_hot_spots(location);
        }
        if self.is_selecting_region() {
            self.redraw_requested = true;
        }
    }

    fn process_pointer_button<Backend: InputBackend>(
        &mut self,
        event: Backend::PointerButtonEvent,
    ) {
        let pointer = self.seat.get_pointer().unwrap();
        let button_state = event.state();
        let button = event.button_code();
        let serial = SERIAL_COUNTER.next_serial();

        if self.capture_picker_open
            && self
                .capture_picker_surface_under(pointer.current_location())
                .is_none()
        {
            return;
        }
        if self.is_selecting_region() {
            self.handle_region_selection_button(button, button_state);
            return;
        }

        if button_state == ButtonState::Released && self.swallowed_pointer_button == Some(button) {
            self.swallowed_pointer_button = None;
            return;
        }
        if self.overview_is_open && !self.capture_picker_open && !self.session_is_locked() {
            if button_state == ButtonState::Pressed {
                self.swallowed_pointer_button = Some(button);
                if button == EVDEV_LEFT_BUTTON {
                    let location = pointer.current_location();
                    let window = crate::overview::window_at(self, location);
                    let workspace = crate::overview::workspace_at(self, location);
                    if let Some((monitor, index)) = workspace {
                        self.show_workspace(monitor, index);
                    }
                    if let Some(window) = window {
                        self.set_overview_open(false);
                        self.focus_window(Some(&window));
                    } else if workspace.is_none() {
                        self.set_overview_open(false);
                    }
                }
            }
            return;
        }
        if button_state == ButtonState::Pressed && self.session_is_locked() {
            self.focus_lock_surface_under_pointer();
        }
        if button_state == ButtonState::Pressed
            && !pointer.is_grabbed()
            && !self.session_is_locked()
        {
            if let Some(miniature) = self.miniature_under(pointer.current_location()) {
                self.swallowed_pointer_button = Some(button);
                self.focus_window(Some(&miniature));
                return;
            }
            if !self.focus_layer_under_pointer() {
                self.focus_window_under_pointer();
                self.start_modifier_window_grab(button, serial);
            }
        }

        let button_event = ButtonEvent {
            serial,
            time: event.time_msec(),
            button,
            state: button_state,
        };
        self.record_activation_input(serial, pointer.current_focus());
        pointer.button(self, &button_event);
        pointer.frame(self);
        self.finish_released_grab();
    }

    fn placed_window_under_pointer(&self) -> Option<Window> {
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
        self.space
            .element_under(pointer_location)
            .map(|(window, _)| window.clone())
            .filter(|window| self.monitor_index_holding(window).is_some())
    }

    fn focus_window_under_pointer(&mut self) {
        let window_under_pointer = self.placed_window_under_pointer();
        if window_under_pointer.is_some() {
            self.focus_window(window_under_pointer.as_ref());
        }
    }

    fn start_modifier_window_grab(&mut self, button: u32, serial: Serial) {
        let modifiers = self.seat.get_keyboard().unwrap().modifier_state();
        if !self.compositor_modifier.is_held(&modifiers) {
            return;
        }
        let Some(window) = self.placed_window_under_pointer() else {
            return;
        };
        let location = self.seat.get_pointer().unwrap().current_location();
        match button {
            EVDEV_LEFT_BUTTON => self.start_modifier_window_move(&window, button, location, serial),
            EVDEV_RIGHT_BUTTON => {
                self.start_modifier_window_resize(&window, button, location, serial)
            }
            _ => {}
        }
    }

    fn switch_workspace_by_scrolling<Backend: InputBackend>(
        &mut self,
        event: &Backend::PointerAxisEvent,
    ) {
        let scrolled_notches = event
            .amount_v120(Axis::Vertical)
            .filter(|amount| *amount != 0.0)
            .or_else(|| event.amount_v120(Axis::Horizontal))
            .map(|steps| steps / V120_UNITS_PER_STEP);
        let scrolled_touchpad = event
            .amount(Axis::Vertical)
            .filter(|amount| *amount != 0.0)
            .or_else(|| event.amount(Axis::Horizontal))
            .map(|pixels| pixels / TOUCHPAD_PIXELS_PER_WORKSPACE);
        self.workspace_scroll_amount += scrolled_notches.or(scrolled_touchpad).unwrap_or_default();

        if self.workspace_scroll_amount.abs() < SCROLL_AMOUNT_PER_WORKSPACE {
            return;
        }
        let target = match self.workspace_scroll_amount.is_sign_positive() {
            true => WorkspaceTarget::Next,
            false => WorkspaceTarget::Previous,
        };
        self.workspace_scroll_amount = 0.0;
        self.switch_workspace(target);
    }

    fn process_pointer_axis<Backend: InputBackend>(&mut self, event: Backend::PointerAxisEvent) {
        let modifiers = self.seat.get_keyboard().unwrap().modifier_state();
        let scroll_switches_workspace = self.overview_is_open
            || self.compositor_modifier.is_held(&modifiers)
            || self.dragged_window.is_some();
        if scroll_switches_workspace && !self.session_is_locked() {
            self.switch_workspace_by_scrolling::<Backend>(&event);
            return;
        }

        let mut axis_frame = AxisFrame::new(event.time_msec()).source(event.source());
        for axis in [Axis::Horizontal, Axis::Vertical] {
            axis_frame = append_axis_values::<Backend>(axis_frame, &event, axis);
        }

        let pointer = self.seat.get_pointer().unwrap();
        pointer.axis(self, axis_frame);
        pointer.frame(self);
    }

    fn keep_pointer_on_a_monitor(&self, location: Point<f64, Logical>) -> Point<f64, Logical> {
        if self.space.output_under(location).next().is_some() {
            return location;
        }
        let current_monitor = &self.monitors[self.monitor_index_under_pointer()];
        let Some(geometry) = self.space.output_geometry(&current_monitor.output) else {
            return location;
        };
        let geometry = geometry.to_f64();
        (
            location.x.clamp(
                geometry.loc.x,
                geometry.loc.x + geometry.size.w - LAST_PIXEL_OFFSET,
            ),
            location.y.clamp(
                geometry.loc.y,
                geometry.loc.y + geometry.size.h - LAST_PIXEL_OFFSET,
            ),
        )
            .into()
    }

    fn bounds_of_all_monitors(&self) -> Option<Rectangle<i32, Logical>> {
        self.monitors
            .iter()
            .filter_map(|monitor| self.space.output_geometry(&monitor.output))
            .reduce(|bounds, geometry| bounds.merge(geometry))
    }
}

fn append_axis_values<Backend: InputBackend>(
    axis_frame: AxisFrame,
    event: &Backend::PointerAxisEvent,
    axis: Axis,
) -> AxisFrame {
    let discrete_steps = event.amount_v120(axis);
    let continuous_amount = event.amount(axis).or_else(|| {
        discrete_steps.map(|steps| steps * LEGACY_SCROLL_STEP_PIXELS / V120_UNITS_PER_STEP)
    });
    let Some(continuous_amount) = continuous_amount else {
        return axis_frame;
    };

    let axis_frame = axis_frame.value(axis, continuous_amount);
    let axis_frame = match discrete_steps {
        Some(discrete_steps) => axis_frame.v120(axis, discrete_steps as i32),
        None => axis_frame,
    };
    let finger_lifted = continuous_amount == 0.0 && event.source() == AxisSource::Finger;
    if finger_lifted {
        axis_frame.stop(axis)
    } else {
        axis_frame
    }
}
