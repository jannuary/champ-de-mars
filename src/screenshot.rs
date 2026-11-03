use std::{
    error::Error,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use smithay::{
    backend::{
        input::ButtonState,
        renderer::{
            element::{
                Kind,
                solid::{SolidColorBuffer, SolidColorRenderElement},
            },
            gles::GlesRenderer,
        },
    },
    input::pointer::CursorIcon,
    output::Output,
    utils::{Logical, Physical, Point, Rectangle, Scale},
};

use crate::{
    input::EVDEV_LEFT_BUTTON, render::OUTPUT_SCALE, screencopy::render_output_region,
    state::Desktop,
};

const SCREENSHOT_DIRECTORY_FROM_HOME: &str = "Pictures/Screenshots";
const CLIPBOARD_COPY_PROGRAM: &str = "wl-copy";
const SCREENSHOT_MIME_TYPE: &str = "image/png";
const SHELL_PROGRAM: &str = "sh";
const SHELL_COMMAND_FLAG: &str = "-c";
// Premultiplied, because the renderer blends solid colours with ONE, ONE_MINUS_SRC_ALPHA.
const SELECTION_COLOR: [f32; 4] = [0.05, 0.1375, 0.25, 0.25];
const FULLY_OPAQUE: f32 = 1.0;
const BYTES_PER_PIXEL: usize = 4;
const OPAQUE_ALPHA: u8 = 255;

#[derive(Clone, Copy, PartialEq)]
pub enum RegionSelection {
    Choosing,
    Dragging { anchor: Point<f64, Logical> },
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

fn screenshot_directory() -> Result<PathBuf, Box<dyn Error>> {
    let home = std::env::var_os("HOME").ok_or("HOME isn't set")?;
    Ok(PathBuf::from(home).join(SCREENSHOT_DIRECTORY_FROM_HOME))
}

fn capture_region_to_png(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    output: &Output,
    region: Rectangle<i32, Physical>,
) -> Result<PathBuf, Box<dyn Error>> {
    let bgra_pixels = render_output_region(desktop, renderer, output, region, false, true)?;
    let rgba_pixels: Vec<u8> = bgra_pixels
        .chunks_exact(BYTES_PER_PIXEL)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], OPAQUE_ALPHA])
        .collect();
    let image = image::RgbaImage::from_raw(region.size.w as u32, region.size.h as u32, rgba_pixels)
        .ok_or("the captured pixels don't fit the region")?;

    let directory = screenshot_directory()?;
    std::fs::create_dir_all(&directory)?;
    let milliseconds_since_epoch = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let path = directory.join(format!("Screenshot-{milliseconds_since_epoch}.png"));
    image.save(&path)?;
    Ok(path)
}

impl Desktop {
    pub fn is_selecting_region(&self) -> bool {
        self.region_selection.is_some()
    }

    pub fn start_region_screenshot(&mut self) {
        self.region_selection = Some(RegionSelection::Choosing);
        self.grab_cursor_icon = Some(CursorIcon::Crosshair);
        self.redraw_requested = true;
    }

    pub fn cancel_region_screenshot(&mut self) {
        self.region_selection = None;
        self.grab_cursor_icon = None;
        self.redraw_requested = true;
    }

    pub fn handle_region_selection_button(&mut self, button: u32, button_state: ButtonState) {
        if button != EVDEV_LEFT_BUTTON {
            return;
        }
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
        match (self.region_selection, button_state) {
            (Some(RegionSelection::Choosing), ButtonState::Pressed) => {
                self.region_selection = Some(RegionSelection::Dragging {
                    anchor: pointer_location,
                });
            }
            (Some(RegionSelection::Dragging { anchor }), ButtonState::Released) => {
                self.region_selection = None;
                self.grab_cursor_icon = None;
                self.pending_screenshot = self.selected_region(anchor, pointer_location);
            }
            _ => {}
        }
        self.redraw_requested = true;
    }

    fn selected_region(
        &self,
        anchor: Point<f64, Logical>,
        end: Point<f64, Logical>,
    ) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.output_under(anchor).next()?;
        let output_geometry = self.space.output_geometry(output)?;
        rectangle_between(anchor, end)
            .intersection(output_geometry)
            .filter(|region| region.size.w > 0 && region.size.h > 0)
    }
}

pub fn selection_element(desktop: &Desktop, output: &Output) -> Option<SolidColorRenderElement> {
    let Some(RegionSelection::Dragging { anchor }) = desktop.region_selection else {
        return None;
    };
    if desktop.space.output_under(anchor).next() != Some(output) {
        return None;
    }
    let output_geometry = desktop.space.output_geometry(output)?;
    let pointer_location = desktop.seat.get_pointer()?.current_location();
    let region = rectangle_between(anchor, pointer_location).intersection(output_geometry)?;
    let location = region.loc - output_geometry.loc;
    let buffer = SolidColorBuffer::new((region.size.w, region.size.h), SELECTION_COLOR);
    Some(SolidColorRenderElement::from_buffer(
        &buffer,
        (location.x, location.y),
        Scale::from(OUTPUT_SCALE),
        FULLY_OPAQUE,
        Kind::Unspecified,
    ))
}

fn copy_png_to_clipboard(desktop: &Desktop, path: &Path) {
    let copy_command = format!(
        "{CLIPBOARD_COPY_PROGRAM} --type {SCREENSHOT_MIME_TYPE} < '{}'",
        path.display()
    );
    desktop.spawn_command(&[
        SHELL_PROGRAM.to_string(),
        SHELL_COMMAND_FLAG.to_string(),
        copy_command,
    ]);
}

pub fn save_pending_screenshot(desktop: &mut Desktop, renderer: &mut GlesRenderer) {
    let Some(region) = desktop.pending_screenshot.take() else {
        return;
    };
    let Some(output) = desktop
        .space
        .output_under(region.loc.to_f64())
        .next()
        .cloned()
    else {
        return;
    };
    let Some(output_geometry) = desktop.space.output_geometry(&output) else {
        return;
    };
    let location_on_output = region.loc - output_geometry.loc;
    let region_on_output = Rectangle::new(
        (location_on_output.x, location_on_output.y).into(),
        (region.size.w, region.size.h).into(),
    );
    match capture_region_to_png(desktop, renderer, &output, region_on_output) {
        Ok(path) => {
            tracing::info!("saved screenshot to {}", path.display());
            copy_png_to_clipboard(desktop, &path);
        }
        Err(capture_error) => tracing::warn!("failed to save screenshot: {capture_error}"),
    }
}
