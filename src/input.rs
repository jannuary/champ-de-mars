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
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Scale, Serial},
    wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat,
};

use std::time::Duration;

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::{
    custom_shortcuts::media_key_command,
    pointer_constraints::{PointerConstraintEffect, clamp_into},
    state::Desktop,
    tiling::{Direction, Side, miniature_was_just_shown},
    workspaces::{MonitorDirection, WorkspaceTarget},
};

const MAXIMUM_SUPER_TAP_MILLISECONDS: u32 = 250;
const FIRST_VT_KEYSYM: u32 = keysyms::KEY_XF86Switch_VT_1;
const LAST_VT_KEYSYM: u32 = keysyms::KEY_XF86Switch_VT_12;
const LEGACY_SCROLL_STEP_PIXELS: f64 = 15.0;
const V120_UNITS_PER_STEP: f64 = 120.0;
const LAST_PIXEL_OFFSET: f64 = 1.0;
const MICROSECONDS_PER_MILLISECOND: u64 = 1000;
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

#[derive(Clone, Copy, Default)]
pub struct ScrollAmount {
    pub pixels: Option<f64>,
    pub v120: Option<f64>,
}

pub struct Scroll {
    pub time_milliseconds: u32,
    pub source: AxisSource,
    pub horizontal: ScrollAmount,
    pub vertical: ScrollAmount,
}

enum CompositorAction {
    StartRegionScreenshot,
    CancelRegionScreenshot,
    ToggleReplayBuffer,
    SaveReplay,
    CycleKeyboardLayout,
    LockSession,
    RunCustomShortcut(String),
    FocusNextWindow,
    ToggleOverview,
    CloseOverview,
    CycleWindowSwitcher {
        reverse: bool,
        initiator: crate::switcher::SwitcherInitiator,
    },
    CommitWindowSwitcher,
    CancelWindowSwitcher,
    ExpandWindowSwitcherGroup,
    CollapseWindowSwitcherGroup,
    IgnoreSwitcherKey,
    ToggleAppGrid,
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
        Keysym::n => Some(CompositorAction::FocusNextWindow),
        Keysym::o => Some(CompositorAction::ToggleOverview),
        Keysym::a => Some(CompositorAction::ToggleAppGrid),
        Keysym::q => Some(CompositorAction::CloseFocusedWindow),
        Keysym::s if shift_is_held => Some(CompositorAction::StartRegionScreenshot),
        Keysym::b if shift_is_held => Some(CompositorAction::ToggleReplayBuffer),
        Keysym::r if shift_is_held => Some(CompositorAction::SaveReplay),
        Keysym::space if shift_is_held => Some(CompositorAction::CycleKeyboardLayout),
        Keysym::e if shift_is_held => Some(CompositorAction::Quit),
        _ => None,
    }
}

impl Desktop {
    pub fn process_input_event<Backend: InputBackend>(&mut self, event: InputEvent<Backend>) {
        let is_pointer_motion = matches!(
            event,
            InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. }
        );
        if !is_pointer_motion {
            self.redraw_requested = true;
        }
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
            other => self.process_gesture_touch_or_tablet_event(other),
        }
    }

    fn process_key<Backend: InputBackend>(&mut self, event: Backend::KeyboardKeyEvent) {
        let keyboard = self.keyboard.clone();
        let compositor_modifier = self.compositor_modifier;
        let (filter_result, modifiers_changed) = keyboard.input_intercept(
            self,
            event.key_code(),
            event.state(),
            |desktop, modifiers, keysym_handle| {
                let keysym = keysym_handle.modified_sym();
                if desktop.window_switcher.is_some() {
                    let current_initiator = desktop
                        .window_switcher
                        .as_ref()
                        .map_or(crate::switcher::SwitcherInitiator::Alt, |switcher| {
                            switcher.initiator
                        });
                    let initiator_was_released = desktop
                        .window_switcher
                        .as_ref()
                        .is_some_and(|switcher| switcher.initiator.released(keysym));
                    if event.state() == KeyState::Released && initiator_was_released {
                        return FilterResult::Intercept(CompositorAction::CommitWindowSwitcher);
                    }
                    if event.state() != KeyState::Pressed {
                        return FilterResult::Intercept(CompositorAction::IgnoreSwitcherKey);
                    }
                    let is_tab = keysym == Keysym::Tab || keysym.raw() == keysyms::KEY_ISO_Left_Tab;
                    if is_tab {
                        let reverse = keysym.raw() == keysyms::KEY_ISO_Left_Tab || modifiers.shift;
                        let initiator = match (modifiers.alt, modifiers.logo) {
                            (true, _) => crate::switcher::SwitcherInitiator::Alt,
                            (false, true) => crate::switcher::SwitcherInitiator::Super,
                            (false, false) => current_initiator,
                        };
                        let can_cycle =
                            desktop.switcher_is_open() || modifiers.alt || modifiers.logo;
                        return FilterResult::Intercept(match can_cycle {
                            true => CompositorAction::CycleWindowSwitcher { reverse, initiator },
                            false => CompositorAction::IgnoreSwitcherKey,
                        });
                    }
                    if !desktop.switcher_is_open() {
                        return FilterResult::Intercept(CompositorAction::IgnoreSwitcherKey);
                    }
                    return FilterResult::Intercept(match keysym {
                        Keysym::Escape => CompositorAction::CancelWindowSwitcher,
                        Keysym::Down => CompositorAction::ExpandWindowSwitcherGroup,
                        Keysym::Up => CompositorAction::CollapseWindowSwitcherGroup,
                        Keysym::Left => CompositorAction::CycleWindowSwitcher {
                            reverse: true,
                            initiator: current_initiator,
                        },
                        Keysym::Right => CompositorAction::CycleWindowSwitcher {
                            reverse: false,
                            initiator: current_initiator,
                        },
                        _ => CompositorAction::IgnoreSwitcherKey,
                    });
                }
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
                let switcher_initiator = match (modifiers.alt, modifiers.logo) {
                    (true, _) => Some(crate::switcher::SwitcherInitiator::Alt),
                    (false, true) => Some(crate::switcher::SwitcherInitiator::Super),
                    (false, false) => None,
                };
                let is_tab_key = keysym == Keysym::Tab || keysym.raw() == keysyms::KEY_ISO_Left_Tab;
                if is_tab_key
                    && !modifiers.ctrl
                    && !desktop.session_is_locked()
                    && !desktop.overview_is_open
                    && !desktop.capture_picker_open
                    && !desktop.is_selecting_region()
                    && !desktop.pointer.is_grabbed()
                    && desktop.dragged_window.is_none()
                    && desktop.window_resize.is_none()
                    && desktop.switcher_candidate_count() >= 2
                    && let Some(initiator) = switcher_initiator
                {
                    return FilterResult::Intercept(CompositorAction::CycleWindowSwitcher {
                        reverse: keysym.raw() == keysyms::KEY_ISO_Left_Tab || modifiers.shift,
                        initiator,
                    });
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
                let is_lock_shortcut =
                    !modifiers.shift && !has_extra_modifier && unshifted_latin_keysym == Keysym::l;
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
                // Locked keys must go to the lock focus without passing through a grab.
                if self.session_is_locked() && keyboard.is_grabbed() {
                    keyboard.unset_grab(self);
                }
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
            CompositorAction::StartRegionScreenshot => self.open_capture_controls(),
            CompositorAction::CancelRegionScreenshot => self.cancel_region_screenshot(),
            CompositorAction::ToggleReplayBuffer => self.toggle_replay_buffer(),
            CompositorAction::SaveReplay => self.save_replay(),
            CompositorAction::CycleKeyboardLayout => self.cycle_keyboard_layout(),
            CompositorAction::LockSession => {
                self.overview_is_open = false;
                self.overview_transition = None;
                self.window_switcher = None;
                self.forget_overview_window_press();
                self.lock_session();
            }
            CompositorAction::RunCustomShortcut(command) => self.run_custom_shortcut(command),
            CompositorAction::FocusNextWindow => self.focus_next_window(),
            CompositorAction::ToggleOverview => self.set_overview_open(!self.overview_is_open),
            CompositorAction::CycleWindowSwitcher { reverse, initiator } => {
                self.cycle_window_switcher(reverse, initiator)
            }
            CompositorAction::CommitWindowSwitcher => self.commit_window_switcher(),
            CompositorAction::CancelWindowSwitcher => self.cancel_window_switcher(),
            CompositorAction::ExpandWindowSwitcherGroup => self.expand_switcher_group(),
            CompositorAction::CollapseWindowSwitcherGroup => self.collapse_switcher_group(),
            CompositorAction::CloseOverview if self.app_folder_is_open => self.close_app_folder(),
            CompositorAction::CloseOverview if self.app_grid_is_open => {
                self.set_app_grid_open(false)
            }
            CompositorAction::CloseOverview => self.set_overview_open(false),
            CompositorAction::ToggleAppGrid => self.set_app_grid_open(!self.app_grid_is_open),
            CompositorAction::IgnoreOverviewKey
            | CompositorAction::IgnoreMediaKeyRelease
            | CompositorAction::IgnoreReleaseOfInterceptedKey
            | CompositorAction::IgnoreSwitcherKey => {}
            CompositorAction::ReleaseShortcutInhibitor => self.release_shortcut_inhibitor(),
            CompositorAction::CloseFocusedWindow => self.close_focused_window(),
            CompositorAction::Quit => self.stop_requested = true,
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
        self.move_pointer_by(event.delta(), event.delta_unaccel(), event.time());
    }

    pub fn move_pointer_by(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccelerated: Point<f64, Logical>,
        time_microseconds: u64,
    ) {
        let time_milliseconds = (time_microseconds / MICROSECONDS_PER_MILLISECOND) as u32;
        let pointer = self.pointer.clone();
        let previous_location = pointer.current_location();
        let constraint = self.pointer_constraint_effect_at(previous_location);
        let location = match &constraint {
            Some(PointerConstraintEffect::Locked) => previous_location,
            Some(PointerConstraintEffect::ConfinedTo(bounds)) => {
                clamp_into(previous_location + delta, *bounds)
            }
            None => self.keep_pointer_on_a_monitor(previous_location + delta),
        };
        let pointer_is_locked = matches!(constraint, Some(PointerConstraintEffect::Locked));
        if !pointer_is_locked {
            self.redraw_requested = true;
        }
        let location_delta = location - previous_location;
        if delta.x.abs() > 75.0
            || delta.y.abs() > 75.0
            || (location_delta.x - delta.x).abs() > 75.0
            || (location_delta.y - delta.y).abs() > 75.0
        {
            tracing::warn!(
                "large pointer motion: delta=({:.1},{:.1}) unaccel=({:.1},{:.1}) location_delta=({:.1},{:.1}) from=({:.1},{:.1}) to=({:.1},{:.1}) constraint={}",
                delta.x,
                delta.y,
                delta_unaccelerated.x,
                delta_unaccelerated.y,
                location_delta.x,
                location_delta.y,
                previous_location.x,
                previous_location.y,
                location.x,
                location.y,
                match &constraint {
                    Some(PointerConstraintEffect::Locked) => "locked",
                    Some(PointerConstraintEffect::ConfinedTo(_)) => "confined",
                    None => "none",
                },
            );
        }
        if self.dashboard_drag_is_active {
            self.tell_dash_pointer(location, false);
        }
        let under = self.pointer_target_under(location);

        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: time_milliseconds,
        };
        // A confined pointer belongs to its client: the clamped position may sit
        // under a layer (the panel) or outside the game's window entirely — hold
        // the pointer focus on the constrained surface instead of handing it over.
        let (motion_focus, stretch) = match &constraint {
            Some(PointerConstraintEffect::ConfinedTo(_)) => {
                match self.constrained_surface_focus(location) {
                    Some((surface, origin)) => {
                        let stretch = self.fullscreen_fill_for_surface(&surface);
                        (Some((surface, origin)), stretch)
                    }
                    None => self.pointer_motion_focus(location, under.clone()),
                }
            }
            _ => self.pointer_motion_focus(location, under.clone()),
        };
        let relative_under = match &constraint {
            Some(PointerConstraintEffect::ConfinedTo(_)) => motion_focus.clone().or(under),
            _ => under,
        };
        if !pointer_is_locked {
            pointer.motion(self, motion_focus, &motion_event);
        }

        let relative_motion_event = RelativeMotionEvent {
            delta: scale_point_by_inverse(delta, stretch),
            delta_unaccel: scale_point_by_inverse(delta_unaccelerated, stretch),
            utime: time_microseconds,
        };
        pointer.relative_motion(self, relative_under, &relative_motion_event);
        pointer.frame(self);
        self.follow_pointer_motion(location, constraint.is_some());
        if location != previous_location {
            self.record_pointer_movement(location);
        }
    }

    fn record_pointer_movement(&mut self, location: Point<f64, Logical>) {
        self.pointer_highlight.record_movement(location);
        if self.pointer_highlight.is_active() {
            self.redraw_requested = true;
        }
    }

    fn pointer_target_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(
        smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        Point<f64, Logical>,
    )> {
        if self.capture_picker_open && !self.session_is_locked() {
            return self.capture_picker_surface_under(location);
        }
        self.surface_under(location)
    }

    fn follow_pointer_motion(&mut self, location: Point<f64, Logical>, pointer_is_captured: bool) {
        self.refresh_pointer_constraint();
        self.apply_window_resize();
        if self.is_selecting_region() {
            self.redraw_requested = true;
            return;
        }
        match self.capture_picker_open {
            true => self.follow_pointer_in_capture_overlay(location),
            false => {
                self.check_hot_spots(location, pointer_is_captured);
                self.follow_pointer_in_overview(location);
                self.follow_pointer_in_switcher(location);
                self.update_miniature_hover(location);
            }
        }
    }

    fn update_miniature_hover(&mut self, location: Point<f64, Logical>) {
        const MINIATURE_HOVER_REST: Duration = Duration::from_millis(300);
        let hovered = match self.overview_is_open
            || self.switcher_is_active()
            || self.session_is_locked()
            || self.dragged_window.is_some()
            || self.window_resize.is_some()
        {
            true => None,
            false => self
                .miniature_under(location)
                .filter(|window| !miniature_was_just_shown(window)),
        };
        if self
            .miniature_hover
            .as_ref()
            .is_some_and(|(window, _)| hovered.as_ref() == Some(window))
        {
            return;
        }
        self.miniature_hover_generation = self.miniature_hover_generation.wrapping_add(1);
        let generation = self.miniature_hover_generation;
        self.miniature_hover = hovered.clone().map(|window| (window, generation));
        let Some(window) = hovered else {
            return;
        };
        let schedule = self.loop_handle.insert_source(
            Timer::from_duration(MINIATURE_HOVER_REST),
            move |_, _, desktop: &mut Desktop| {
                if desktop
                    .miniature_hover
                    .as_ref()
                    .is_some_and(|(hovered, current)| *hovered == window && *current == generation)
                    && !desktop.overview_is_open
                    && !desktop.session_is_locked()
                    && desktop.dragged_window.is_none()
                    && desktop.window_resize.is_none()
                {
                    desktop.focus_window(Some(&window));
                }
                TimeoutAction::Drop
            },
        );
        if let Err(error) = schedule {
            tracing::warn!("failed to schedule miniature hover restore: {error}");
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
        self.move_pointer_to(host_location, event.time());
    }

    pub fn move_pointer_to(&mut self, host_location: Point<f64, Logical>, time_microseconds: u64) {
        let time_milliseconds = (time_microseconds / MICROSECONDS_PER_MILLISECOND) as u32;
        let previous_host_location = self.last_absolute_pointer_location.replace(host_location);
        let pointer = self.pointer.clone();
        let constraint = self.pointer_constraint_effect_at(pointer.current_location());
        let location = match &constraint {
            Some(PointerConstraintEffect::Locked) => pointer.current_location(),
            Some(PointerConstraintEffect::ConfinedTo(bounds)) => clamp_into(host_location, *bounds),
            None => host_location,
        };
        if matches!(constraint, Some(PointerConstraintEffect::Locked)) {
            let delta = host_location - previous_host_location.unwrap_or(host_location);
            if delta.x.abs() > 75.0 || delta.y.abs() > 75.0 {
                tracing::warn!(
                    "large absolute motion while locked: delta=({:.1},{:.1}) host=({:.1},{:.1})",
                    delta.x,
                    delta.y,
                    host_location.x,
                    host_location.y,
                );
            }
            let under = self.surface_under(location);
            let (_, stretch) = self.pointer_motion_focus(location, under.clone());
            let relative_delta = scale_point_by_inverse(delta, stretch);
            pointer.relative_motion(
                self,
                under,
                &RelativeMotionEvent {
                    delta: relative_delta,
                    delta_unaccel: relative_delta,
                    utime: time_microseconds,
                },
            );
            pointer.frame(self);
            return;
        }

        self.redraw_requested = true;
        if self.dashboard_drag_is_active {
            self.tell_dash_pointer(location, false);
        }
        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: time_milliseconds,
        };
        let under = self.pointer_target_under(location);
        let (motion_focus, _) = match &constraint {
            Some(PointerConstraintEffect::ConfinedTo(_)) => {
                match self.constrained_surface_focus(location) {
                    Some((surface, origin)) => (Some((surface, origin)), None),
                    None => self.pointer_motion_focus(location, under),
                }
            }
            _ => self.pointer_motion_focus(location, under),
        };
        pointer.motion(self, motion_focus, &motion_event);
        pointer.frame(self);
        self.follow_pointer_motion(location, constraint.is_some());
        if location != previous_host_location.unwrap_or(location) {
            self.record_pointer_movement(location);
        }
    }

    fn process_pointer_button<Backend: InputBackend>(
        &mut self,
        event: Backend::PointerButtonEvent,
    ) {
        self.press_or_release_pointer_button(event.button_code(), event.state(), event.time_msec());
    }

    pub fn press_or_release_pointer_button(
        &mut self,
        button: u32,
        button_state: ButtonState,
        time_milliseconds: u32,
    ) {
        let pointer = self.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        if self.dashboard_drag_is_active
            && button_state == ButtonState::Released
            && button == EVDEV_LEFT_BUTTON
        {
            let location = pointer.current_location();
            self.tell_dash_pointer(location, true);
        }

        let is_outside_capture_picker = self
            .capture_picker_surface_under(pointer.current_location())
            .is_none();
        if self.capture_picker_open
            && (is_outside_capture_picker || self.is_dragging_in_capture_overlay())
        {
            self.press_or_release_in_capture_overlay(button, button_state);
            return;
        }
        if self.is_selecting_region() {
            self.handle_region_selection_button(button, button_state);
            return;
        }

        let releases_overview_press = button_state == ButtonState::Released
            && button == EVDEV_LEFT_BUTTON
            && self.is_pressing_in_overview();
        if releases_overview_press {
            self.swallowed_pointer_button = None;
            self.release_in_overview();
            return;
        }
        if button_state == ButtonState::Released && self.swallowed_pointer_button == Some(button) {
            self.swallowed_pointer_button = None;
            return;
        }
        if self.switcher_is_open() && !self.session_is_locked() {
            if button_state == ButtonState::Pressed {
                self.swallowed_pointer_button = Some(button);
                if button == EVDEV_LEFT_BUTTON {
                    self.press_in_switcher(pointer.current_location());
                }
            }
            return;
        }
        let pointer_is_over_the_dash = self
            .overview_layer_surface_under(pointer.current_location())
            .is_some();
        if self.overview_is_open
            && !self.capture_picker_open
            && !self.session_is_locked()
            && !pointer_is_over_the_dash
        {
            if button_state == ButtonState::Pressed {
                self.swallowed_pointer_button = Some(button);
                if button == EVDEV_LEFT_BUTTON {
                    self.press_in_overview(pointer.current_location());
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
            && self.active_pointer_constraint_on_focus().is_none()
        {
            if let Some(miniature) = self.miniature_under(pointer.current_location()) {
                self.swallowed_pointer_button = Some(button);
                self.focus_window(Some(&miniature));
                return;
            }
            if !self.focus_layer_under_pointer() {
                let modifiers = self.keyboard.modifier_state();
                let started_resize = button == EVDEV_LEFT_BUTTON
                    && !self.compositor_modifier.is_held(&modifiers)
                    && self.start_x11_edge_window_resize(
                        button,
                        pointer.current_location(),
                        serial,
                    );
                if !started_resize {
                    self.focus_window_under_pointer();
                    self.start_modifier_window_grab(button, serial);
                }
            }
        }

        let button_event = ButtonEvent {
            serial,
            time: time_milliseconds,
            button,
            state: button_state,
        };
        self.record_activation_input(serial, pointer.current_focus());
        pointer.button(self, &button_event);
        pointer.frame(self);
        self.finish_released_grab();
    }

    fn placed_window_under_pointer(&self) -> Option<Window> {
        let pointer_location = self.pointer.current_location();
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
        let modifiers = self.keyboard.modifier_state();
        if !self.compositor_modifier.is_held(&modifiers) {
            return;
        }
        let Some(window) = self.placed_window_under_pointer() else {
            return;
        };
        let location = self.pointer.current_location();
        match button {
            EVDEV_LEFT_BUTTON => self.start_modifier_window_move(&window, button, location, serial),
            EVDEV_RIGHT_BUTTON => {
                self.start_modifier_window_resize(&window, button, location, serial)
            }
            _ => {}
        }
    }

    fn switch_workspace_by_scrolling(&mut self, scroll: &Scroll) {
        self.workspace_scroll_amount += scroll_steps(scroll);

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

    fn cycle_switcher_by_scrolling(&mut self, scroll: &Scroll) {
        self.workspace_scroll_amount += scroll_steps(scroll);

        if self.workspace_scroll_amount.abs() < SCROLL_AMOUNT_PER_WORKSPACE {
            return;
        }
        let reverse = self.workspace_scroll_amount.is_sign_negative();
        self.workspace_scroll_amount = 0.0;
        self.cycle_switcher_selection(reverse);
    }

    fn process_pointer_axis<Backend: InputBackend>(&mut self, event: Backend::PointerAxisEvent) {
        let amount_along = |axis| ScrollAmount {
            pixels: event.amount(axis),
            v120: event.amount_v120(axis),
        };
        self.scroll(Scroll {
            time_milliseconds: event.time_msec(),
            source: event.source(),
            horizontal: amount_along(Axis::Horizontal),
            vertical: amount_along(Axis::Vertical),
        });
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        if self.switcher_is_open() && !self.session_is_locked() {
            self.cycle_switcher_by_scrolling(&scroll);
            return;
        }
        let modifiers = self.keyboard.modifier_state();
        let scrolls_the_app_grid = self
            .app_grid_surface_under(self.pointer.current_location())
            .is_some();
        let scroll_switches_workspace = (self.overview_is_open && !scrolls_the_app_grid)
            || self.compositor_modifier.is_held(&modifiers)
            || self.dragged_window.is_some();
        if scroll_switches_workspace && !self.session_is_locked() {
            self.switch_workspace_by_scrolling(&scroll);
            return;
        }

        let mut axis_frame = AxisFrame::new(scroll.time_milliseconds).source(scroll.source);
        for (axis, amount) in [
            (Axis::Horizontal, scroll.horizontal),
            (Axis::Vertical, scroll.vertical),
        ] {
            axis_frame = append_axis_values(axis_frame, scroll.source, axis, amount);
        }

        let pointer = self.pointer.clone();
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

    pub fn bounds_of_all_monitors(&self) -> Option<Rectangle<i32, Logical>> {
        self.monitors
            .iter()
            .filter_map(|monitor| self.space.output_geometry(&monitor.output))
            .reduce(|bounds, geometry| bounds.merge(geometry))
    }
}

fn scale_point_by_inverse(
    point: Point<f64, Logical>,
    stretch: Option<Scale<f64>>,
) -> Point<f64, Logical> {
    match stretch {
        Some(stretch) => (point.x / stretch.x, point.y / stretch.y).into(),
        None => point,
    }
}

fn scroll_steps(scroll: &Scroll) -> f64 {
    let scrolled_notches = scroll
        .vertical
        .v120
        .filter(|amount| *amount != 0.0)
        .or(scroll.horizontal.v120)
        .map(|steps| steps / V120_UNITS_PER_STEP);
    let scrolled_touchpad = scroll
        .vertical
        .pixels
        .filter(|amount| *amount != 0.0)
        .or(scroll.horizontal.pixels)
        .map(|pixels| pixels / TOUCHPAD_PIXELS_PER_WORKSPACE);
    scrolled_notches.or(scrolled_touchpad).unwrap_or_default()
}

fn append_axis_values(
    axis_frame: AxisFrame,
    source: AxisSource,
    axis: Axis,
    amount: ScrollAmount,
) -> AxisFrame {
    let discrete_steps = amount.v120;
    let continuous_amount = amount.pixels.or_else(|| {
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
    let finger_lifted = continuous_amount == 0.0 && source == AxisSource::Finger;
    if finger_lifted {
        axis_frame.stop(axis)
    } else {
        axis_frame
    }
}
