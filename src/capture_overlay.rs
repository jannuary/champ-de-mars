use std::io::Write;

use smithay::{
    backend::{
        allocator::Fourcc, input::ButtonState, renderer::element::memory::MemoryRenderBuffer,
    },
    desktop::Window,
    input::pointer::CursorIcon,
    output::Output,
    utils::{Logical, Point, Rectangle, Size, Transform},
};

use crate::{
    input::EVDEV_LEFT_BUTTON,
    screenshot::{DIMMING_COLOR, SELECTION_COLOR, dimming_rectangles, region_being_selected_on},
    state::Desktop,
};

const SELECTION_MODE_WORD: &str = "selection";
const SCREEN_MODE_WORD: &str = "screen";
const WINDOW_MODE_WORD: &str = "window";
const SWITCHED_ON_WORD: &str = "on";
const SCREENSHOT_WORD: &str = "screenshot";
const RECORDING_WORD: &str = "recording";

// Premultiplied, because the renderer blends solid colours with ONE, ONE_MINUS_SRC_ALPHA.
const SELECTION_BORDER_COLOR: [f32; 4] = [0.9, 0.9, 0.9, 0.9];
const PICKED_WINDOW_FRAME_COLOR: [f32; 4] = [0.208, 0.518, 0.894, 1.0];
const SELECTION_BORDER_THICKNESS: i32 = 2;
const SELECTION_DASH_LENGTH: i32 = 6;
const SELECTION_DASH_GAP: i32 = 4;
const PICKED_WINDOW_FRAME_THICKNESS: i32 = 3;
pub const SELECTION_HANDLE_DIAMETER: i32 = 12;
const SELECTION_HANDLE_IMAGE_SCALE: i32 = 2;
const SELECTION_HANDLE_GRAB_DISTANCE: f64 = 14.0;
const SMALLEST_SELECTION_SIDE: i32 = 8;
const DEFAULT_SELECTION_SHARE_OF_OUTPUT: i32 = 2;
const BYTES_PER_PIXEL: usize = 4;
const OPAQUE_WHITE_CHANNEL: f64 = 255.0;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum CaptureMode {
    #[default]
    Selection,
    Screen,
    Window,
}

#[derive(Clone, Copy)]
pub enum SelectionDrag {
    Stretching {
        fixed_corner: Point<f64, Logical>,
        selection_before: Option<Rectangle<i32, Logical>>,
    },
    Moving {
        pointer_from_selection_corner: Point<f64, Logical>,
    },
}

// What the capture picker's toolbar has chosen, and the area that choice covers.
pub struct CaptureOverlay {
    pub mode: CaptureMode,
    pub shows_pointer: bool,
    pub saves_to_disk: bool,
    pub selection: Option<Rectangle<i32, Logical>>,
    pub selection_drag: Option<SelectionDrag>,
    pub picked_window: Option<Window>,
    pub handle_image: Option<MemoryRenderBuffer>,
}

impl Default for CaptureOverlay {
    fn default() -> Self {
        Self {
            mode: CaptureMode::default(),
            shows_pointer: true,
            saves_to_disk: true,
            selection: None,
            selection_drag: None,
            picked_window: None,
            handle_image: None,
        }
    }
}

// What is drawn over one frozen display, in its own coordinates, front to back.
#[derive(Default)]
pub struct OverlayShapes {
    pub solids: Vec<(Rectangle<i32, Logical>, [f32; 4])>,
    pub handle_centers: Vec<Point<i32, Logical>>,
}

fn rectangle_between(
    first: Point<f64, Logical>,
    second: Point<f64, Logical>,
) -> Rectangle<i32, Logical> {
    let left = first.x.min(second.x).round() as i32;
    let top = first.y.min(second.y).round() as i32;
    let right = first.x.max(second.x).round() as i32;
    let bottom = first.y.max(second.y).round() as i32;
    Rectangle::new((left, top).into(), (right - left, bottom - top).into())
}

fn corners_of(rectangle: Rectangle<i32, Logical>) -> [Point<i32, Logical>; 4] {
    let right = rectangle.loc.x + rectangle.size.w;
    let bottom = rectangle.loc.y + rectangle.size.h;
    [
        rectangle.loc,
        (right, rectangle.loc.y).into(),
        (rectangle.loc.x, bottom).into(),
        (right, bottom).into(),
    ]
}

fn opposite_corner(
    rectangle: Rectangle<i32, Logical>,
    corner: Point<i32, Logical>,
) -> Point<i32, Logical> {
    let right = rectangle.loc.x + rectangle.size.w;
    let bottom = rectangle.loc.y + rectangle.size.h;
    let opposite_x = match corner.x == rectangle.loc.x {
        true => right,
        false => rectangle.loc.x,
    };
    let opposite_y = match corner.y == rectangle.loc.y {
        true => bottom,
        false => rectangle.loc.y,
    };
    (opposite_x, opposite_y).into()
}

fn frame_of(rectangle: Rectangle<i32, Logical>, thickness: i32) -> [Rectangle<i32, Logical>; 4] {
    let Size { w, h, .. } = rectangle.size;
    let Point { x, y, .. } = rectangle.loc;
    [
        Rectangle::new((x, y).into(), (w, thickness).into()),
        Rectangle::new((x, y + h - thickness).into(), (w, thickness).into()),
        Rectangle::new((x, y).into(), (thickness, h).into()),
        Rectangle::new((x + w - thickness, y).into(), (thickness, h).into()),
    ]
}

fn dashes_along(edge: Rectangle<i32, Logical>) -> Vec<Rectangle<i32, Logical>> {
    let runs_across = edge.size.w >= edge.size.h;
    let length = edge.size.w.max(edge.size.h);
    (0..length)
        .step_by((SELECTION_DASH_LENGTH + SELECTION_DASH_GAP) as usize)
        .map(|start| {
            let dash_length = SELECTION_DASH_LENGTH.min(length - start);
            match runs_across {
                true => Rectangle::new(
                    (edge.loc.x + start, edge.loc.y).into(),
                    (dash_length, edge.size.h).into(),
                ),
                false => Rectangle::new(
                    (edge.loc.x, edge.loc.y + start).into(),
                    (edge.size.w, dash_length).into(),
                ),
            }
        })
        .collect()
}

fn dims_around(
    output_size: Size<i32, Logical>,
    hole: Option<Rectangle<i32, Logical>>,
) -> impl Iterator<Item = (Rectangle<i32, Logical>, [f32; 4])> {
    dimming_rectangles(output_size, hole)
        .into_iter()
        .map(|rectangle| (rectangle, DIMMING_COLOR))
}

fn on_output(
    area: Rectangle<i32, Logical>,
    output_geometry: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    area.intersection(output_geometry)
        .filter(|shown| shown.size.w > 0 && shown.size.h > 0)
        .map(|shown| Rectangle::new(shown.loc - output_geometry.loc, shown.size))
}

pub fn overlay_shapes(desktop: &Desktop, output: &Output) -> OverlayShapes {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return OverlayShapes::default();
    };
    let output_size = output_geometry.size;
    let mut shapes = OverlayShapes::default();
    if !desktop.capture_picker_open {
        let dragged = region_being_selected_on(desktop, output)
            .and_then(|region| on_output(region, output_geometry));
        shapes
            .solids
            .extend(dragged.map(|region| (region, SELECTION_COLOR)));
        shapes.solids.extend(dims_around(output_size, dragged));
        return shapes;
    }
    match desktop.capture.mode {
        CaptureMode::Screen => {}
        CaptureMode::Selection => {
            let selection = desktop
                .capture
                .selection
                .and_then(|selection| on_output(selection, output_geometry));
            if let Some(selection) = selection {
                shapes.handle_centers.extend(corners_of(selection));
                shapes.solids.extend(
                    frame_of(selection, SELECTION_BORDER_THICKNESS)
                        .into_iter()
                        .flat_map(dashes_along)
                        .map(|dash| (dash, SELECTION_BORDER_COLOR)),
                );
            }
            shapes.solids.extend(dims_around(output_size, selection));
        }
        CaptureMode::Window => {
            let window = desktop
                .window_to_highlight_in_capture_overlay()
                .and_then(|window| desktop.space.element_geometry(&window))
                .and_then(|window_geometry| on_output(window_geometry, output_geometry));
            if let Some(window) = window {
                shapes.solids.extend(
                    frame_of(window, PICKED_WINDOW_FRAME_THICKNESS)
                        .map(|side| (side, PICKED_WINDOW_FRAME_COLOR)),
                );
            }
            shapes.solids.extend(dims_around(output_size, window));
        }
    }
    shapes
}

fn new_handle_image() -> MemoryRenderBuffer {
    let diameter = (SELECTION_HANDLE_DIAMETER * SELECTION_HANDLE_IMAGE_SCALE) as usize;
    let radius = diameter as f64 / 2.0;
    let mut pixels = vec![0u8; diameter * diameter * BYTES_PER_PIXEL];
    for (pixel_number, pixel) in pixels.chunks_exact_mut(BYTES_PER_PIXEL).enumerate() {
        let from_center_x = (pixel_number % diameter) as f64 + 0.5 - radius;
        let from_center_y = (pixel_number / diameter) as f64 + 0.5 - radius;
        let inside_by = radius - from_center_x.hypot(from_center_y);
        let coverage = (inside_by + 0.5).clamp(0.0, 1.0);
        pixel.fill((coverage * OPAQUE_WHITE_CHANNEL).round() as u8);
    }
    MemoryRenderBuffer::from_slice(
        &pixels,
        Fourcc::Abgr8888,
        (diameter as i32, diameter as i32),
        SELECTION_HANDLE_IMAGE_SCALE,
        Transform::Normal,
        None,
    )
}

impl Desktop {
    pub fn selection_handle_image(&mut self) -> MemoryRenderBuffer {
        self.capture
            .handle_image
            .get_or_insert_with(new_handle_image)
            .clone()
    }

    fn output_geometry_under_pointer(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self
            .space
            .output_under(self.pointer.current_location())
            .next()
            .or_else(|| self.monitors.first().map(|monitor| &monitor.output))?;
        self.space.output_geometry(output)
    }

    fn selection_is_on_a_display(&self) -> bool {
        self.capture.selection.is_some_and(|selection| {
            self.monitors.iter().any(|monitor| {
                self.space
                    .output_geometry(&monitor.output)
                    .is_some_and(|output_geometry| on_output(selection, output_geometry).is_some())
            })
        })
    }

    // The selection is kept from one capture to the next, as long as a display still shows it.
    pub fn prepare_capture_overlay(&mut self) {
        self.capture.selection_drag = None;
        self.capture.picked_window = None;
        if self.selection_is_on_a_display() {
            return;
        }
        self.capture.selection = self.output_geometry_under_pointer().map(|output_geometry| {
            let size: Size<i32, Logical> = (
                output_geometry.size.w / DEFAULT_SELECTION_SHARE_OF_OUTPUT,
                output_geometry.size.h / DEFAULT_SELECTION_SHARE_OF_OUTPUT,
            )
                .into();
            let centred = Point::from((
                output_geometry.loc.x + (output_geometry.size.w - size.w) / 2,
                output_geometry.loc.y + (output_geometry.size.h - size.h) / 2,
            ));
            Rectangle::new(centred, size)
        });
    }

    fn pointer_is_over_capture_picker(&self) -> bool {
        self.capture_picker_surface_under(self.pointer.current_location())
            .is_some()
    }

    fn window_under_pointer_in_capture_overlay(&self) -> Option<Window> {
        if self.pointer_is_over_capture_picker() {
            return None;
        }
        self.space
            .element_under(self.pointer.current_location())
            .map(|(window, _)| window.clone())
    }

    pub fn window_to_highlight_in_capture_overlay(&self) -> Option<Window> {
        self.window_under_pointer_in_capture_overlay()
            .or_else(|| self.capture.picked_window.clone())
    }

    fn captured_area(&self) -> Option<Rectangle<i32, Logical>> {
        match self.capture.mode {
            CaptureMode::Selection => self.capture.selection,
            CaptureMode::Screen => self.output_geometry_under_pointer(),
            CaptureMode::Window => self
                .capture
                .picked_window
                .as_ref()
                .and_then(|window| self.space.element_geometry(window)),
        }
        .filter(|area| area.size.w > 0 && area.size.h > 0)
    }

    pub fn tell_capture_picker(&mut self, line: &str) {
        let Some(picker_input) = self.capture_picker_input.as_mut() else {
            return;
        };
        if let Err(write_error) = writeln!(picker_input, "{line}") {
            tracing::warn!("the capture picker isn't listening: {write_error}");
            self.capture_picker_input = None;
        }
    }

    // The picker stays alive to show the result or run the recording, but it
    // no longer covers the screen, so it stops steering the compositor.
    fn hand_capture_over_to_picker(&mut self) {
        self.capture_picker_generation += 1;
        self.capture_picker_open = false;
        self.capture_picker_pid = None;
        self.capture.selection_drag = None;
        self.grab_cursor_icon = None;
        self.redraw_requested = true;
    }

    fn take_screenshot_of_captured_area(&mut self) {
        let Some(area) = self.captured_area() else {
            return;
        };
        self.hand_capture_over_to_picker();
        self.pending_screenshot = Some(area);
    }

    fn record_captured_area(&mut self) {
        let Some(area) = self.captured_area() else {
            return;
        };
        self.hand_capture_over_to_picker();
        self.frozen_outputs.clear();
        self.tell_capture_picker(&format!(
            "record {},{} {}x{}",
            area.loc.x, area.loc.y, area.size.w, area.size.h
        ));
        self.capture_picker_input = None;
    }

    fn set_capture_mode(&mut self, mode: CaptureMode) {
        self.capture.mode = mode;
        self.capture.selection_drag = None;
        self.capture.picked_window = None;
        self.grab_cursor_icon = None;
        self.redraw_requested = true;
    }

    pub fn do_what_capture_picker_asked(&mut self, line: &str) {
        let (request, argument) = line.split_once(' ').unwrap_or((line, ""));
        let is_switched_on = argument == SWITCHED_ON_WORD;
        match (request, argument) {
            ("mode", SELECTION_MODE_WORD) => self.set_capture_mode(CaptureMode::Selection),
            ("mode", SCREEN_MODE_WORD) => self.set_capture_mode(CaptureMode::Screen),
            ("mode", WINDOW_MODE_WORD) => self.set_capture_mode(CaptureMode::Window),
            ("pointer", _) => self.capture.shows_pointer = is_switched_on,
            ("save", _) => self.capture.saves_to_disk = is_switched_on,
            ("shoot", SCREENSHOT_WORD) => self.take_screenshot_of_captured_area(),
            ("shoot", RECORDING_WORD) => self.record_captured_area(),
            ("replay", _) => self.set_replay_buffer_on(is_switched_on),
            ("replay-length" | "audio" | "microphone", _) => {
                self.change_replay_setting(request, argument)
            }
            _ => tracing::warn!("the capture picker asked for something unknown: {line}"),
        }
        self.redraw_requested = true;
    }

    fn start_selection_drag(&mut self, pointer_location: Point<f64, Logical>) {
        let selection = self.capture.selection;
        let grabbed_corner = selection.and_then(|selection| {
            corners_of(selection).into_iter().find(|corner| {
                let from_corner = pointer_location - corner.to_f64();
                from_corner.x.hypot(from_corner.y) <= SELECTION_HANDLE_GRAB_DISTANCE
            })
        });
        let drag = match (selection, grabbed_corner) {
            (Some(selection), Some(corner)) => SelectionDrag::Stretching {
                fixed_corner: opposite_corner(selection, corner).to_f64(),
                selection_before: Some(selection),
            },
            (Some(selection), None) if selection.to_f64().contains(pointer_location) => {
                SelectionDrag::Moving {
                    pointer_from_selection_corner: pointer_location - selection.loc.to_f64(),
                }
            }
            _ => SelectionDrag::Stretching {
                fixed_corner: pointer_location,
                selection_before: selection,
            },
        };
        self.capture.selection_drag = Some(drag);
    }

    fn end_selection_drag(&mut self) {
        let Some(SelectionDrag::Stretching {
            selection_before, ..
        }) = self.capture.selection_drag.take()
        else {
            return;
        };
        let is_too_small = self.capture.selection.is_none_or(|selection| {
            selection.size.w < SMALLEST_SELECTION_SIDE || selection.size.h < SMALLEST_SELECTION_SIDE
        });
        if is_too_small {
            self.capture.selection = selection_before;
        }
    }

    pub fn is_dragging_in_capture_overlay(&self) -> bool {
        self.capture.selection_drag.is_some()
    }

    pub fn press_or_release_in_capture_overlay(&mut self, button: u32, button_state: ButtonState) {
        if button != EVDEV_LEFT_BUTTON {
            return;
        }
        let pointer_location = self.pointer.current_location();
        match (self.capture.mode, button_state) {
            (CaptureMode::Selection, ButtonState::Pressed) => {
                self.start_selection_drag(pointer_location)
            }
            (CaptureMode::Selection, ButtonState::Released) => self.end_selection_drag(),
            (CaptureMode::Window, ButtonState::Pressed) => {
                if let Some(window) = self.window_under_pointer_in_capture_overlay() {
                    self.capture.picked_window = Some(window);
                }
            }
            _ => {}
        }
        self.redraw_requested = true;
    }

    pub fn follow_pointer_in_capture_overlay(&mut self, pointer_location: Point<f64, Logical>) {
        self.redraw_requested = true;
        let chooses_an_area = self.capture.mode == CaptureMode::Selection
            && (self.is_dragging_in_capture_overlay() || !self.pointer_is_over_capture_picker());
        self.grab_cursor_icon = chooses_an_area.then_some(CursorIcon::Crosshair);
        let Some(drag) = self.capture.selection_drag else {
            return;
        };
        match drag {
            SelectionDrag::Stretching { fixed_corner, .. } => {
                let Some(output_geometry) = self
                    .space
                    .output_under(fixed_corner)
                    .next()
                    .and_then(|output| self.space.output_geometry(output))
                else {
                    return;
                };
                self.capture.selection =
                    rectangle_between(fixed_corner, pointer_location).intersection(output_geometry);
            }
            SelectionDrag::Moving {
                pointer_from_selection_corner,
            } => {
                let Some(selection) = self.capture.selection else {
                    return;
                };
                let Some(output_geometry) = self
                    .space
                    .output_under(pointer_location)
                    .next()
                    .and_then(|output| self.space.output_geometry(output))
                else {
                    return;
                };
                let wanted_corner: Point<i32, Logical> =
                    (pointer_location - pointer_from_selection_corner).to_i32_round();
                let furthest_corner = output_geometry.loc + output_geometry.size
                    - Point::from((selection.size.w, selection.size.h));
                let corner: Point<i32, Logical> = (
                    wanted_corner.x.clamp(
                        output_geometry.loc.x,
                        furthest_corner.x.max(output_geometry.loc.x),
                    ),
                    wanted_corner.y.clamp(
                        output_geometry.loc.y,
                        furthest_corner.y.max(output_geometry.loc.y),
                    ),
                )
                    .into();
                self.capture.selection = Some(Rectangle::new(corner, selection.size));
            }
        }
    }
}
