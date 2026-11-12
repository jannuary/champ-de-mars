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
const SWIPE_DISTANCE_TO_PICK_A_DIRECTION: f64 = 12.0;
const SWIPE_DISTANCE_TO_OPEN_THE_OVERVIEW: f64 = 300.0;
const SWIPE_DISTANCE_TO_CHANGE_WORKSPACE: f64 = 400.0;
const HALFWAY: f64 = 0.5;
const CLOSED: f64 = 0.0;
const OVERVIEW_OPEN: f64 = 1.0;
const APP_GRID_OPEN: f64 = 2.0;
const SWIPE_SPEED_THAT_DECIDES_ON_ITS_OWN: f64 = 4.0;
const SWIPE_PAUSE_THAT_FORGETS_ITS_SPEED_MILLISECONDS: u32 = 100;
const BUILT_IN_PANEL_CONNECTOR_PREFIX: &str = "eDP";

#[derive(Default)]
pub struct DesktopSwipe {
    travelled: Point<f64, Logical>,
    last_delta: Point<f64, Logical>,
    last_moved_at_milliseconds: u32,
    follows: SwipeFollows,
}

impl DesktopSwipe {
    fn delta_when_fingers_lifted(&self, lifted_at_milliseconds: u32) -> Point<f64, Logical> {
        let resting = lifted_at_milliseconds.wrapping_sub(self.last_moved_at_milliseconds);
        match resting > SWIPE_PAUSE_THAT_FORGETS_ITS_SPEED_MILLISECONDS {
            true => Point::default(),
            false => self.last_delta,
        }
    }
}

#[derive(Default, Clone, Copy)]
enum SwipeFollows {
    #[default]
    Undecided,
    Nothing,
    Overview {
        starting_progress: f64,
    },
    Workspace {
        monitor_index: usize,
        original_index: usize,
        direction: f64,
    },
}

fn swiped_fraction(travelled_along_the_swipe: f64, distance_for_all_of_it: f64) -> f64 {
    (travelled_along_the_swipe / distance_for_all_of_it).clamp(0.0, 1.0)
}

fn stop_the_fingers_chose(starting_progress: f64, progress: f64, last_delta: f64) -> f64 {
    let starting_stop = starting_progress.round();
    let nearest_stop = progress.round();
    let stop = match last_delta {
        flick if flick >= SWIPE_SPEED_THAT_DECIDES_ON_ITS_OWN => {
            progress.ceil().min(starting_stop + 1.0).max(nearest_stop)
        }
        flick if flick <= -SWIPE_SPEED_THAT_DECIDES_ON_ITS_OWN => {
            progress.floor().max(starting_stop - 1.0).min(nearest_stop)
        }
        _ => nearest_stop,
    };
    stop.clamp(CLOSED, APP_GRID_OPEN)
}

fn fingers_chose_to_finish(progress: f64, last_delta_along_the_swipe: f64) -> bool {
    if last_delta_along_the_swipe.abs() >= SWIPE_SPEED_THAT_DECIDES_ON_ITS_OWN {
        return last_delta_along_the_swipe > 0.0;
    }
    progress > HALFWAY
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
            InputEvent::GestureSwipeUpdate { event } => self.continue_swipe(
                BackendSwipeUpdate::delta(&event),
                BackendSwipeUpdate::delta_unaccelerated(&event),
                event.time_msec(),
            ),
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

    fn continue_swipe(
        &mut self,
        delta: Point<f64, Logical>,
        finger_travel: Point<f64, Logical>,
        time_milliseconds: u32,
    ) {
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
        swipe.travelled += finger_travel;
        swipe.last_delta = finger_travel;
        swipe.last_moved_at_milliseconds = time_milliseconds;
        if matches!(swipe.follows, SwipeFollows::Undecided) {
            self.pick_what_the_swipe_follows();
        }
        self.follow_swipe();
    }

    fn pick_what_the_swipe_follows(&mut self) {
        let Some(swipe) = self.desktop_swipe.as_ref() else {
            return;
        };
        let travelled = swipe.travelled;
        if travelled.x.abs().max(travelled.y.abs()) < SWIPE_DISTANCE_TO_PICK_A_DIRECTION {
            return;
        }
        let follows = match travelled.x.abs() > travelled.y.abs() {
            true => self.start_following_workspace_swipe(travelled.x),
            false => SwipeFollows::Overview {
                starting_progress: self.overview_and_app_grid_progress(),
            },
        };
        if let Some(swipe) = self.desktop_swipe.as_mut() {
            swipe.follows = follows;
        }
    }

    fn start_following_workspace_swipe(&mut self, travelled_sideways: f64) -> SwipeFollows {
        let target = match travelled_sideways < 0.0 {
            true => WorkspaceTarget::Next,
            false => WorkspaceTarget::Previous,
        };
        let monitor_index = self.monitor_index_under_pointer();
        let original_index = self.monitors[monitor_index].active_workspace_index;
        self.switch_workspace(target);
        let monitor = &mut self.monitors[monitor_index];
        let Some(slide) = monitor.workspace_slide.as_mut() else {
            return SwipeFollows::Nothing;
        };
        if monitor.active_workspace_index == original_index {
            return SwipeFollows::Nothing;
        }
        slide.held_by_fingers_at = Some(0.0);
        SwipeFollows::Workspace {
            monitor_index,
            original_index,
            direction: travelled_sideways.signum(),
        }
    }

    fn follow_swipe(&mut self) {
        let Some(swipe) = self.desktop_swipe.as_ref() else {
            return;
        };
        let travelled = swipe.travelled;
        match swipe.follows {
            SwipeFollows::Undecided | SwipeFollows::Nothing => {}
            SwipeFollows::Overview { starting_progress } => {
                let opened_by_fingers = -travelled.y / SWIPE_DISTANCE_TO_OPEN_THE_OVERVIEW;
                let progress = (starting_progress + opened_by_fingers).clamp(CLOSED, APP_GRID_OPEN);
                self.hold_overview_and_app_grid_at(progress);
            }
            SwipeFollows::Workspace {
                monitor_index,
                direction,
                ..
            } => {
                let progress =
                    swiped_fraction(travelled.x * direction, SWIPE_DISTANCE_TO_CHANGE_WORKSPACE);
                if let Some(slide) = self.monitors[monitor_index].workspace_slide.as_mut() {
                    slide.held_by_fingers_at = Some(progress);
                }
            }
        }
        self.redraw_requested = true;
    }

    fn let_go_of_desktop_swipe(
        &mut self,
        swipe: DesktopSwipe,
        cancelled: bool,
        lifted_at_milliseconds: u32,
    ) {
        let last_delta = swipe.delta_when_fingers_lifted(lifted_at_milliseconds);
        match swipe.follows {
            SwipeFollows::Undecided | SwipeFollows::Nothing => {}
            SwipeFollows::Overview { starting_progress } => {
                let progress = self.overview_and_app_grid_progress();
                let stop = match cancelled {
                    true => starting_progress.round(),
                    false => stop_the_fingers_chose(starting_progress, progress, -last_delta.y),
                };
                self.settle_overview_and_app_grid_at(stop);
            }
            SwipeFollows::Workspace {
                monitor_index,
                original_index,
                direction,
            } => {
                let Some(slide) = self.monitors[monitor_index].workspace_slide.as_mut() else {
                    return;
                };
                let progress = slide.progress();
                let changes = fingers_chose_to_finish(progress, last_delta.x * direction);
                if changes && !cancelled {
                    slide.let_go_from(progress);
                    self.redraw_requested = true;
                    return;
                }
                self.show_workspace(monitor_index, original_index);
                if let Some(slide) = self.monitors[monitor_index].workspace_slide.as_mut() {
                    slide.let_go_from(1.0 - progress);
                }
                self.redraw_requested = true;
            }
        }
    }

    fn end_swipe(&mut self, cancelled: bool, time_milliseconds: u32) {
        if let Some(swipe) = self.desktop_swipe.take() {
            self.let_go_of_desktop_swipe(swipe, cancelled, time_milliseconds);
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

impl Desktop {
    fn overview_and_app_grid_progress(&self) -> f64 {
        self.overview_progress().clamp(CLOSED, OVERVIEW_OPEN)
            + self.app_grid_progress().clamp(CLOSED, OVERVIEW_OPEN)
    }

    fn hold_overview_and_app_grid_at(&mut self, progress: f64) {
        let overview = progress.min(OVERVIEW_OPEN);
        let app_grid = (progress - OVERVIEW_OPEN).max(CLOSED);
        self.overview_transition = Some(crate::overview::OverviewTransition::held_by_fingers_at(
            overview,
        ));
        self.app_grid_transition = Some(crate::overview::OverviewTransition::held_by_fingers_at(
            app_grid,
        ));
    }

    fn settle_overview_and_app_grid_at(&mut self, stop: f64) {
        if stop == CLOSED {
            self.set_app_grid_open(false);
            self.set_overview_open(false);
            return;
        }
        self.set_overview_open(true);
        self.set_app_grid_open(stop == APP_GRID_OPEN);
    }
}
