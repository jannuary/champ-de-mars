use smithay::{
    backend::input::{
        AbsolutePositionEvent, Device, DeviceCapability, Event, GestureBeginEvent, GestureEndEvent,
        GesturePinchUpdateEvent as BackendPinchUpdate,
        GestureSwipeUpdateEvent as BackendSwipeUpdate, InputBackend, InputEvent, ProximityState,
        TabletToolButtonEvent, TabletToolEvent, TabletToolProximityEvent, TabletToolTipEvent,
        TabletToolTipState, TouchEvent,
    },
    delegate_pointer_gestures, delegate_tablet_manager,
    input::{
        pointer::{
            GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
            GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
            GestureSwipeEndEvent, GestureSwipeUpdateEvent, MotionEvent as PointerMotionEvent,
        },
        touch::{DownEvent, MotionEvent as TouchMotionEvent, UpEvent},
    },
    reexports::wayland_server::DisplayHandle,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        pointer_gestures::PointerGesturesState,
        tablet_manager::{TabletDescriptor, TabletManagerState, TabletSeatTrait},
    },
};

use crate::{state::Desktop, workspaces::WorkspaceTarget};

const FINGERS_OF_A_DESKTOP_SWIPE: u32 = 3;
const SWIPE_DISTANCE_PER_STEP: f64 = 120.0;
const BUILT_IN_PANEL_CONNECTOR_PREFIX: &str = "eDP";

#[derive(Default)]
pub struct DesktopSwipe {
    travelled: Point<f64, Logical>,
}

pub fn advertise_gesture_and_tablet_protocols(display_handle: &DisplayHandle) {
    PointerGesturesState::new::<Desktop>(display_handle);
    TabletManagerState::new::<Desktop>(display_handle);
}

delegate_pointer_gestures!(Desktop);
delegate_tablet_manager!(Desktop);

impl Desktop {
    pub fn process_gesture_touch_or_tablet_event<Backend: InputBackend>(
        &mut self,
        event: InputEvent<Backend>,
    ) {
        match event {
            InputEvent::DeviceAdded { device } => self.announce_touch_or_tablet(&device),
            InputEvent::DeviceRemoved { device } => self.forget_tablet(&device),
            InputEvent::GestureSwipeBegin { event } => {
                self.begin_swipe(event.fingers(), event.time_msec())
            }
            InputEvent::GestureSwipeUpdate { event } => {
                self.continue_swipe(BackendSwipeUpdate::delta(&event), event.time_msec())
            }
            InputEvent::GestureSwipeEnd { event } => {
                self.end_swipe(event.cancelled(), event.time_msec())
            }
            InputEvent::GesturePinchBegin { event } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_pinch_begin(
                    self,
                    &GesturePinchBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GesturePinchUpdate { event } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_pinch_update(
                    self,
                    &GesturePinchUpdateEvent {
                        time: event.time_msec(),
                        delta: BackendPinchUpdate::delta(&event),
                        scale: event.scale(),
                        rotation: event.rotation(),
                    },
                );
            }
            InputEvent::GesturePinchEnd { event } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_pinch_end(
                    self,
                    &GesturePinchEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::GestureHoldBegin { event } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_hold_begin(
                    self,
                    &GestureHoldBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GestureHoldEnd { event } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_hold_end(
                    self,
                    &GestureHoldEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::TouchDown { event } => {
                let Some(location) = self.location_on_touch_display(&event) else {
                    return;
                };
                self.touch_down(event.slot(), location, event.time_msec());
            }
            InputEvent::TouchMotion { event } => {
                let Some(location) = self.location_on_touch_display(&event) else {
                    return;
                };
                let Some(touch) = self.seat.get_touch() else {
                    return;
                };
                let under = self.surface_under(location);
                touch.motion(
                    self,
                    under,
                    &TouchMotionEvent {
                        slot: event.slot(),
                        location,
                        time: event.time_msec(),
                    },
                );
            }
            InputEvent::TouchUp { event } => {
                let Some(touch) = self.seat.get_touch() else {
                    return;
                };
                touch.up(
                    self,
                    &UpEvent {
                        slot: event.slot(),
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                    },
                );
            }
            InputEvent::TouchCancel { .. } => {
                if let Some(touch) = self.seat.get_touch() {
                    touch.cancel(self);
                }
            }
            InputEvent::TouchFrame { .. } => {
                if let Some(touch) = self.seat.get_touch() {
                    touch.frame(self);
                }
            }
            InputEvent::TabletToolAxis { event } => self.move_tablet_tool::<Backend, _>(&event),
            InputEvent::TabletToolProximity { event } => {
                self.tablet_tool_changed_proximity::<Backend>(&event)
            }
            InputEvent::TabletToolTip { event } => self.tablet_tool_tip_changed::<Backend>(&event),
            InputEvent::TabletToolButton { event } => {
                let tool = self.seat.tablet_seat().get_tool(&event.tool());
                if let Some(tool) = tool {
                    tool.button(
                        event.button(),
                        event.button_state(),
                        SERIAL_COUNTER.next_serial(),
                        event.time_msec(),
                    );
                }
            }
            _ => {}
        }
    }

    fn begin_swipe(&mut self, fingers: u32, time_milliseconds: u32) {
        let belongs_to_the_desktop =
            fingers == FINGERS_OF_A_DESKTOP_SWIPE && !self.session_is_locked();
        if belongs_to_the_desktop {
            self.desktop_swipe = Some(DesktopSwipe::default());
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        pointer.gesture_swipe_begin(
            self,
            &GestureSwipeBeginEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: time_milliseconds,
                fingers,
            },
        );
    }

    fn continue_swipe(&mut self, delta: Point<f64, Logical>, time_milliseconds: u32) {
        let Some(swipe) = self.desktop_swipe.as_mut() else {
            let pointer = self.seat.get_pointer().unwrap();
            pointer.gesture_swipe_update(
                self,
                &GestureSwipeUpdateEvent {
                    time: time_milliseconds,
                    delta,
                },
            );
            return;
        };
        swipe.travelled += delta;
        let travelled = swipe.travelled;
        let moved_mostly_sideways = travelled.x.abs() > travelled.y.abs();
        let farthest = travelled.x.abs().max(travelled.y.abs());
        if farthest < SWIPE_DISTANCE_PER_STEP {
            return;
        }
        swipe.travelled = Point::default();
        match (moved_mostly_sideways, travelled.x < 0.0, travelled.y < 0.0) {
            (true, true, _) => self.switch_workspace(WorkspaceTarget::Next),
            (true, false, _) => self.switch_workspace(WorkspaceTarget::Previous),
            (false, _, true) => self.set_overview_open(true),
            (false, _, false) => self.set_overview_open(false),
        }
    }

    fn end_swipe(&mut self, cancelled: bool, time_milliseconds: u32) {
        if self.desktop_swipe.take().is_some() {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        pointer.gesture_swipe_end(
            self,
            &GestureSwipeEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: time_milliseconds,
                cancelled,
            },
        );
    }

    fn touch_display_geometry(&self) -> Option<Rectangle<i32, Logical>> {
        let built_in_panel = self.monitors.iter().find(|monitor| {
            monitor
                .output
                .name()
                .starts_with(BUILT_IN_PANEL_CONNECTOR_PREFIX)
        });
        let monitor = built_in_panel.or(self.monitors.first())?;
        self.space.output_geometry(&monitor.output)
    }

    fn location_on_touch_display<Backend: InputBackend>(
        &self,
        event: &impl AbsolutePositionEvent<Backend>,
    ) -> Option<Point<f64, Logical>> {
        let geometry = self.touch_display_geometry()?;
        Some(geometry.loc.to_f64() + event.position_transformed(geometry.size))
    }

    fn focus_window_at(&mut self, location: Point<f64, Logical>) {
        if self.session_is_locked() || self.overview_is_open {
            return;
        }
        let window = self
            .space
            .element_under(location)
            .map(|(window, _)| window.clone())
            .filter(|window| self.monitor_index_holding(window).is_some());
        if window.is_some() {
            self.focus_window(window.as_ref());
        }
    }

    fn touch_down(
        &mut self,
        slot: smithay::backend::input::TouchSlot,
        location: Point<f64, Logical>,
        time_milliseconds: u32,
    ) {
        let Some(touch) = self.seat.get_touch() else {
            return;
        };
        self.focus_window_at(location);
        let under = self.surface_under(location);
        let serial = SERIAL_COUNTER.next_serial();
        self.record_activation_input(serial, under.as_ref().map(|(surface, _)| surface.clone()));
        touch.down(
            self,
            under,
            &DownEvent {
                slot,
                location,
                serial,
                time: time_milliseconds,
            },
        );
    }

    fn announce_touch_or_tablet(&mut self, device: &impl Device) {
        if device.has_capability(DeviceCapability::Touch) && self.seat.get_touch().is_none() {
            self.seat.add_touch();
        }
        if device.has_capability(DeviceCapability::TabletTool) {
            self.seat
                .tablet_seat()
                .add_tablet::<Desktop>(&self.display_handle, &TabletDescriptor::from(device));
        }
    }

    fn forget_tablet(&mut self, device: &impl Device) {
        if !device.has_capability(DeviceCapability::TabletTool) {
            return;
        }
        let tablet_seat = self.seat.tablet_seat();
        tablet_seat.remove_tablet(&TabletDescriptor::from(device));
        if tablet_seat.count_tablets() == 0 {
            tablet_seat.clear_tools();
        }
    }

    fn move_pointer_with_tablet_tool(&mut self, location: Point<f64, Logical>, time: u32) {
        let pointer = self.seat.get_pointer().unwrap();
        let under = self.surface_under(location);
        pointer.motion(
            self,
            under,
            &PointerMotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
    }

    fn move_tablet_tool<Backend, ToolEvent>(&mut self, event: &ToolEvent)
    where
        Backend: InputBackend,
        ToolEvent: TabletToolEvent<Backend> + Event<Backend>,
    {
        let Some(location) = self.location_on_touch_display(event) else {
            return;
        };
        self.move_pointer_with_tablet_tool(location, event.time_msec());
        let tablet_seat = self.seat.tablet_seat();
        let tablet = tablet_seat.get_tablet(&TabletDescriptor::from(&event.device()));
        let tool = tablet_seat.get_tool(&event.tool());
        let (Some(tablet), Some(tool)) = (tablet, tool) else {
            return;
        };
        if event.pressure_has_changed() {
            tool.pressure(event.pressure());
        }
        if event.distance_has_changed() {
            tool.distance(event.distance());
        }
        if event.tilt_has_changed() {
            tool.tilt(event.tilt());
        }
        if event.slider_has_changed() {
            tool.slider_position(event.slider_position());
        }
        if event.rotation_has_changed() {
            tool.rotation(event.rotation());
        }
        if event.wheel_has_changed() {
            tool.wheel(event.wheel_delta(), event.wheel_delta_discrete());
        }
        tool.motion(
            location,
            self.surface_under(location),
            &tablet,
            SERIAL_COUNTER.next_serial(),
            event.time_msec(),
        );
    }

    fn tablet_tool_changed_proximity<Backend: InputBackend>(
        &mut self,
        event: &Backend::TabletToolProximityEvent,
    ) {
        let Some(location) = self.location_on_touch_display(event) else {
            return;
        };
        let display_handle = self.display_handle.clone();
        let tablet_seat = self.seat.tablet_seat();
        let tool = tablet_seat.add_tool::<Desktop>(self, &display_handle, &event.tool());
        let Some(tablet) = tablet_seat.get_tablet(&TabletDescriptor::from(&event.device())) else {
            return;
        };
        self.move_pointer_with_tablet_tool(location, event.time_msec());
        match (event.state(), self.surface_under(location)) {
            (ProximityState::In, Some(under)) => tool.proximity_in(
                location,
                under,
                &tablet,
                SERIAL_COUNTER.next_serial(),
                event.time_msec(),
            ),
            (ProximityState::In, None) => {}
            (ProximityState::Out, _) => tool.proximity_out(event.time_msec()),
        }
    }

    fn tablet_tool_tip_changed<Backend: InputBackend>(
        &mut self,
        event: &Backend::TabletToolTipEvent,
    ) {
        let Some(tool) = self.seat.tablet_seat().get_tool(&event.tool()) else {
            return;
        };
        match event.tip_state() {
            TabletToolTipState::Down => {
                let location = self.seat.get_pointer().unwrap().current_location();
                self.focus_window_at(location);
                tool.tip_down(SERIAL_COUNTER.next_serial(), event.time_msec());
            }
            TabletToolTipState::Up => tool.tip_up(event.time_msec()),
        }
    }
}
