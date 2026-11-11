use std::sync::Mutex;

use smithay::{
    backend::input::{Axis, AxisSource, ButtonState},
    output::Output,
    reexports::{
        wayland_protocols_wlr::virtual_pointer::v1::server::{
            zwlr_virtual_pointer_manager_v1::{self, ZwlrVirtualPointerManagerV1},
            zwlr_virtual_pointer_v1::{self, ZwlrVirtualPointerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
            protocol::wl_pointer,
        },
    },
    utils::{Logical, Point, Rectangle},
};

use crate::{
    input::{Scroll, ScrollAmount},
    state::{Desktop, client_is_outside_any_sandbox},
};

const MANAGER_VERSION: u32 = 2;
const MICROSECONDS_PER_MILLISECOND: u64 = 1000;
const V120_UNITS_PER_STEP: f64 = 120.0;

pub struct VirtualPointer {
    output: Option<Output>,
    scroll_of_this_frame: Mutex<Option<Scroll>>,
}

pub fn advertise_virtual_pointer(display_handle: &DisplayHandle) {
    display_handle.create_global::<Desktop, ZwlrVirtualPointerManagerV1, _>(MANAGER_VERSION, ());
}

impl GlobalDispatch<ZwlrVirtualPointerManagerV1, ()> for Desktop {
    fn bind(
        _desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ZwlrVirtualPointerManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        data_init.init(manager, ());
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _manager: &ZwlrVirtualPointerManagerV1,
        request: zwlr_virtual_pointer_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let (pointer, output) = match request {
            zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointer { id, .. } => (id, None),
            zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointerWithOutput {
                id,
                output,
                ..
            } => (id, output.as_ref().and_then(Output::from_resource)),
            _ => return,
        };
        data_init.init(
            pointer,
            VirtualPointer {
                output,
                scroll_of_this_frame: Mutex::new(None),
            },
        );
    }
}

fn axis_from_wire(axis: WEnum<wl_pointer::Axis>) -> Option<Axis> {
    match axis.into_result().ok()? {
        wl_pointer::Axis::VerticalScroll => Some(Axis::Vertical),
        wl_pointer::Axis::HorizontalScroll => Some(Axis::Horizontal),
        _ => None,
    }
}

fn axis_or_protocol_error(
    resource: &ZwlrVirtualPointerV1,
    axis: WEnum<wl_pointer::Axis>,
) -> Option<Axis> {
    let known_axis = axis_from_wire(axis);
    if known_axis.is_none() {
        resource.post_error(
            zwlr_virtual_pointer_v1::Error::InvalidAxis,
            "there is no such scroll axis",
        );
    }
    known_axis
}

fn source_from_wire(source: WEnum<wl_pointer::AxisSource>) -> Option<AxisSource> {
    match source.into_result().ok()? {
        wl_pointer::AxisSource::Wheel => Some(AxisSource::Wheel),
        wl_pointer::AxisSource::Finger => Some(AxisSource::Finger),
        wl_pointer::AxisSource::Continuous => Some(AxisSource::Continuous),
        wl_pointer::AxisSource::WheelTilt => Some(AxisSource::WheelTilt),
        _ => None,
    }
}

impl VirtualPointer {
    fn add_scroll(&self, time_milliseconds: u32, axis: Axis, amount: ScrollAmount) {
        let mut pending = self.scroll_of_this_frame.lock().unwrap();
        let scroll = pending.get_or_insert(Scroll {
            time_milliseconds,
            source: AxisSource::Wheel,
            horizontal: ScrollAmount::default(),
            vertical: ScrollAmount::default(),
        });
        scroll.time_milliseconds = time_milliseconds;
        match axis {
            Axis::Horizontal => scroll.horizontal = amount,
            Axis::Vertical => scroll.vertical = amount,
        }
    }

    fn set_scroll_source(&self, source: AxisSource) {
        let mut pending = self.scroll_of_this_frame.lock().unwrap();
        let scroll = pending.get_or_insert(Scroll {
            time_milliseconds: 0,
            source,
            horizontal: ScrollAmount::default(),
            vertical: ScrollAmount::default(),
        });
        scroll.source = source;
    }
}

impl Desktop {
    fn area_of_virtual_pointer(&self, pointer: &VirtualPointer) -> Option<Rectangle<i32, Logical>> {
        pointer
            .output
            .as_ref()
            .and_then(|output| self.space.output_geometry(output))
            .or_else(|| self.bounds_of_all_monitors())
    }
}

impl Dispatch<ZwlrVirtualPointerV1, VirtualPointer> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        resource: &ZwlrVirtualPointerV1,
        request: zwlr_virtual_pointer_v1::Request,
        pointer: &VirtualPointer,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        desktop.redraw_requested = true;
        desktop.note_user_activity();
        match request {
            zwlr_virtual_pointer_v1::Request::Motion { time, dx, dy } => {
                let delta = Point::from((dx, dy));
                let time_microseconds = u64::from(time) * MICROSECONDS_PER_MILLISECOND;
                desktop.move_pointer_by(delta, delta, time_microseconds);
            }
            zwlr_virtual_pointer_v1::Request::MotionAbsolute {
                time,
                x,
                y,
                x_extent,
                y_extent,
            } => {
                let Some(area) = desktop.area_of_virtual_pointer(pointer) else {
                    return;
                };
                if x_extent == 0 || y_extent == 0 {
                    return;
                }
                let area = area.to_f64();
                let location = Point::from((
                    area.loc.x + area.size.w * f64::from(x) / f64::from(x_extent),
                    area.loc.y + area.size.h * f64::from(y) / f64::from(y_extent),
                ));
                let time_microseconds = u64::from(time) * MICROSECONDS_PER_MILLISECOND;
                desktop.move_pointer_to(location, time_microseconds);
            }
            zwlr_virtual_pointer_v1::Request::Button {
                time,
                button,
                state,
            } => {
                let button_state = match state.into_result() {
                    Ok(wl_pointer::ButtonState::Pressed) => ButtonState::Pressed,
                    _ => ButtonState::Released,
                };
                desktop.press_or_release_pointer_button(button, button_state, time);
            }
            zwlr_virtual_pointer_v1::Request::Axis { time, axis, value } => {
                let Some(axis) = axis_or_protocol_error(resource, axis) else {
                    return;
                };
                let amount = ScrollAmount {
                    pixels: Some(value),
                    v120: None,
                };
                pointer.add_scroll(time, axis, amount);
            }
            zwlr_virtual_pointer_v1::Request::AxisDiscrete {
                time,
                axis,
                value,
                discrete,
            } => {
                let Some(axis) = axis_or_protocol_error(resource, axis) else {
                    return;
                };
                let amount = ScrollAmount {
                    pixels: Some(value),
                    v120: Some(f64::from(discrete) * V120_UNITS_PER_STEP),
                };
                pointer.add_scroll(time, axis, amount);
            }
            zwlr_virtual_pointer_v1::Request::AxisStop { time, axis } => {
                let Some(axis) = axis_or_protocol_error(resource, axis) else {
                    return;
                };
                let stopped = ScrollAmount {
                    pixels: Some(0.0),
                    v120: None,
                };
                pointer.set_scroll_source(AxisSource::Finger);
                pointer.add_scroll(time, axis, stopped);
            }
            zwlr_virtual_pointer_v1::Request::AxisSource { axis_source } => {
                let Some(source) = source_from_wire(axis_source) else {
                    resource.post_error(
                        zwlr_virtual_pointer_v1::Error::InvalidAxisSource,
                        "there is no such scroll source",
                    );
                    return;
                };
                pointer.set_scroll_source(source);
            }
            zwlr_virtual_pointer_v1::Request::Frame => {
                let scroll = pointer.scroll_of_this_frame.lock().unwrap().take();
                if let Some(scroll) = scroll {
                    desktop.scroll(scroll);
                }
            }
            _ => {}
        }
    }
}
