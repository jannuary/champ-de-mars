use smithay::{
    backend::{
        input::{
            AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
            KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        session::Session,
    },
    input::{
        keyboard::{FilterResult, Keysym, ModifiersState, keysyms},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::state::Desktop;

const FIRST_VT_KEYSYM: u32 = keysyms::KEY_XF86Switch_VT_1;
const LAST_VT_KEYSYM: u32 = keysyms::KEY_XF86Switch_VT_12;
const LEGACY_SCROLL_STEP_PIXELS: f64 = 15.0;
const V120_UNITS_PER_STEP: f64 = 120.0;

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
}

enum CompositorAction {
    SpawnTerminal,
    FocusNextWindow,
    CloseFocusedWindow,
    Quit,
    SwitchVirtualTerminal(i32),
}

fn virtual_terminal_for_keysym(keysym: Keysym) -> Option<i32> {
    let raw_keysym = keysym.raw();
    (FIRST_VT_KEYSYM..=LAST_VT_KEYSYM)
        .contains(&raw_keysym)
        .then(|| (raw_keysym - FIRST_VT_KEYSYM + 1) as i32)
}

fn compositor_action_for_keysym(keysym: Keysym) -> Option<CompositorAction> {
    match keysym {
        Keysym::Return => Some(CompositorAction::SpawnTerminal),
        Keysym::n => Some(CompositorAction::FocusNextWindow),
        Keysym::q => Some(CompositorAction::CloseFocusedWindow),
        Keysym::E => Some(CompositorAction::Quit),
        _ => None,
    }
}

impl Desktop {
    pub fn process_input_event<Backend: InputBackend>(&mut self, event: InputEvent<Backend>) {
        self.redraw_requested = true;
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
        let compositor_action = keyboard.input::<CompositorAction, _>(
            self,
            event.key_code(),
            event.state(),
            SERIAL_COUNTER.next_serial(),
            event.time_msec(),
            |_, modifiers, keysym_handle| {
                if event.state() != KeyState::Pressed {
                    return FilterResult::Forward;
                }
                let keysym = keysym_handle.modified_sym();
                if let Some(virtual_terminal) = virtual_terminal_for_keysym(keysym) {
                    return FilterResult::Intercept(CompositorAction::SwitchVirtualTerminal(
                        virtual_terminal,
                    ));
                }
                if !compositor_modifier.is_held(modifiers) {
                    return FilterResult::Forward;
                }
                compositor_action_for_keysym(keysym)
                    .map_or(FilterResult::Forward, FilterResult::Intercept)
            },
        );

        if let Some(compositor_action) = compositor_action {
            self.run_compositor_action(compositor_action);
        }
    }

    fn run_compositor_action(&mut self, compositor_action: CompositorAction) {
        match compositor_action {
            CompositorAction::SpawnTerminal => self.spawn_terminal(),
            CompositorAction::FocusNextWindow => self.focus_next_window(),
            CompositorAction::CloseFocusedWindow => self.close_focused_window(),
            CompositorAction::Quit => self.loop_signal.stop(),
            CompositorAction::SwitchVirtualTerminal(virtual_terminal) => {
                self.switch_virtual_terminal(virtual_terminal)
            }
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
        let location = self.clamp_to_output(pointer.current_location() + event.delta());
        let under = self.surface_under(location);

        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: event.time_msec(),
        };
        pointer.motion(self, under.clone(), &motion_event);

        let relative_motion_event = RelativeMotionEvent {
            delta: event.delta(),
            delta_unaccel: event.delta_unaccel(),
            utime: event.time(),
        };
        pointer.relative_motion(self, under, &relative_motion_event);
        pointer.frame(self);
    }

    fn process_absolute_motion<Backend: InputBackend>(
        &mut self,
        event: Backend::PointerMotionAbsoluteEvent,
    ) {
        let Some(output_size) = self.output_size() else {
            return;
        };
        let location = event.position_transformed(output_size);
        let pointer = self.seat.get_pointer().unwrap();

        let motion_event = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: event.time_msec(),
        };
        pointer.motion(self, self.surface_under(location), &motion_event);
        pointer.frame(self);
    }

    fn process_pointer_button<Backend: InputBackend>(
        &mut self,
        event: Backend::PointerButtonEvent,
    ) {
        let pointer = self.seat.get_pointer().unwrap();
        let button_state = event.state();

        if button_state == ButtonState::Pressed && !pointer.is_grabbed() {
            self.focus_window_under_pointer();
        }

        let button_event = ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time: event.time_msec(),
            button: event.button_code(),
            state: button_state,
        };
        pointer.button(self, &button_event);
        pointer.frame(self);
    }

    fn focus_window_under_pointer(&mut self) {
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
        let window_under_pointer = self
            .space
            .element_under(pointer_location)
            .map(|(window, _)| window.clone());
        if window_under_pointer.is_some() {
            self.focus_window(window_under_pointer.as_ref());
        }
    }

    fn process_pointer_axis<Backend: InputBackend>(&mut self, event: Backend::PointerAxisEvent) {
        let mut axis_frame = AxisFrame::new(event.time_msec()).source(event.source());
        for axis in [Axis::Horizontal, Axis::Vertical] {
            axis_frame = append_axis_values::<Backend>(axis_frame, &event, axis);
        }

        let pointer = self.seat.get_pointer().unwrap();
        pointer.axis(self, axis_frame);
        pointer.frame(self);
    }

    fn clamp_to_output(&self, location: Point<f64, Logical>) -> Point<f64, Logical> {
        let Some(output_size) = self.output_size() else {
            return location;
        };
        let output_size = output_size.to_f64();
        (
            location.x.clamp(0.0, output_size.w),
            location.y.clamp(0.0, output_size.h),
        )
            .into()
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
