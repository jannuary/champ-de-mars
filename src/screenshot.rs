use std::{
    error::Error,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        input::ButtonState,
        renderer::{
            element::{
                Kind,
                memory::MemoryRenderBuffer,
                solid::{SolidColorBuffer, SolidColorRenderElement},
            },
            gles::GlesRenderer,
        },
    },
    input::pointer::CursorIcon,
    output::Output,
    reexports::calloop::channel::{self, Event as ChannelEvent},
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
};

use crate::{
    input::EVDEV_LEFT_BUTTON,
    render::output_scale,
    screencopy::{crop_rgba, render_output_rgba},
    state::Desktop,
};

const SCREENSHOT_DIRECTORY_FROM_HOME: &str = "Pictures/Screenshots";
const CLIPBOARD_COPY_PROGRAM: &str = "wl-copy";
const SCREENSHOT_MIME_TYPE: &str = "image/png";
const SHELL_PROGRAM: &str = "sh";
const SHELL_COMMAND_FLAG: &str = "-c";
// Premultiplied, because the renderer blends solid colours with ONE, ONE_MINUS_SRC_ALPHA.
const SELECTION_COLOR: [f32; 4] = [0.05, 0.1375, 0.25, 0.25];
const DIMMING_OPACITY: f32 = 0.5;
pub const DIMMING_COLOR: [f32; 4] = [0.0, 0.0, 0.0, DIMMING_OPACITY];
const FULLY_OPAQUE: f32 = 1.0;
const FROZEN_IMAGE_SCALE: i32 = 1;

#[derive(Clone, Copy, PartialEq)]
pub enum RegionSelection {
    Choosing,
    Dragging { anchor: Point<f64, Logical> },
}

pub struct FrozenOutput {
    pub output: Output,
    pub output_size: Size<i32, Physical>,
    pub rgba_pixels: Vec<u8>,
    pub image: MemoryRenderBuffer,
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

fn freeze_output(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    output: &Output,
) -> Result<FrozenOutput, Box<dyn Error>> {
    let output_size = desktop
        .output_size(output)
        .ok_or("the output to freeze is gone")?;
    let rgba_pixels = render_output_rgba(desktop, renderer, output, false, true)?;
    let image = MemoryRenderBuffer::from_slice(
        &rgba_pixels,
        Fourcc::Abgr8888,
        (output_size.w, output_size.h),
        FROZEN_IMAGE_SCALE,
        Transform::Normal,
        None,
    );
    Ok(FrozenOutput {
        output: output.clone(),
        output_size,
        rgba_pixels,
        image,
    })
}

pub fn freeze_screen_if_requested(desktop: &mut Desktop, renderer: &mut GlesRenderer) {
    if !desktop.region_freeze_requested {
        return;
    }
    desktop.region_freeze_requested = false;
    desktop.frozen_outputs.clear();

    let outputs: Vec<Output> = desktop
        .monitors
        .iter()
        .map(|monitor| monitor.output.clone())
        .collect();
    let frozen_outputs: Result<Vec<FrozenOutput>, Box<dyn Error>> = outputs
        .iter()
        .map(|output| freeze_output(desktop, renderer, output))
        .collect();
    match frozen_outputs {
        Ok(frozen_outputs) => desktop.frozen_outputs = frozen_outputs,
        Err(freeze_error) => tracing::warn!("failed to freeze the screen: {freeze_error}"),
    }
}

pub fn frozen_image_for(desktop: &Desktop, output: &Output) -> Option<MemoryRenderBuffer> {
    desktop
        .frozen_outputs
        .iter()
        .find(|frozen| frozen.output == *output)
        .map(|frozen| frozen.image.clone())
}

pub fn dimming_rectangles(
    output_size: Size<i32, Logical>,
    selection: Option<Rectangle<i32, Logical>>,
) -> Vec<Rectangle<i32, Logical>> {
    let Some(selection) = selection else {
        return vec![Rectangle::from_size(output_size)];
    };
    let selection_right = selection.loc.x + selection.size.w;
    let selection_bottom = selection.loc.y + selection.size.h;
    let rectangles = [
        Rectangle::new((0, 0).into(), (output_size.w, selection.loc.y).into()),
        Rectangle::new(
            (0, selection_bottom).into(),
            (output_size.w, output_size.h - selection_bottom).into(),
        ),
        Rectangle::new(
            (0, selection.loc.y).into(),
            (selection.loc.x, selection.size.h).into(),
        ),
        Rectangle::new(
            (selection_right, selection.loc.y).into(),
            (output_size.w - selection_right, selection.size.h).into(),
        ),
    ];
    rectangles
        .into_iter()
        .filter(|rectangle| rectangle.size.w > 0 && rectangle.size.h > 0)
        .collect()
}

fn capture_region_to_png(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    output: &Output,
    region: Rectangle<i32, Physical>,
    frozen_outputs: &[FrozenOutput],
) -> Result<PathBuf, Box<dyn Error>> {
    let rgba_pixels = match frozen_outputs
        .iter()
        .find(|frozen| frozen.output == *output)
    {
        Some(frozen) => crop_rgba(&frozen.rgba_pixels, frozen.output_size, region),
        None => {
            let output_size = desktop
                .output_size(output)
                .ok_or("the captured output is gone")?;
            let whole_output = render_output_rgba(desktop, renderer, output, false, true)?;
            crop_rgba(&whole_output, output_size, region)
        }
    };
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
    pub fn open_capture_controls(&mut self) {
        let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("panel/run-capture.sh");
        let child = Command::new(program)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                tracing::warn!("could not open capture controls: {error}");
                self.start_region_screenshot();
                return;
            }
        };
        let Some(output) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return;
        };
        let (sender, receiver) = channel::channel::<String>();
        if let Err(error) = self.loop_handle.insert_source(receiver, |event, _, desktop| {
            if let ChannelEvent::Msg(choice) = event
                && choice == "screenshot"
                && !desktop.session_is_locked()
            {
                desktop.start_region_screenshot();
            }
        }) {
            tracing::warn!("could not watch capture controls: {error}");
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
            let _ = child.wait();
        });
    }

    pub fn is_selecting_region(&self) -> bool {
        self.region_selection.is_some()
    }

    pub fn region_is_frozen(&self) -> bool {
        !self.frozen_outputs.is_empty()
    }

    pub fn start_region_screenshot(&mut self) {
        self.region_selection = Some(RegionSelection::Choosing);
        self.region_freeze_requested = true;
        self.grab_cursor_icon = Some(CursorIcon::Crosshair);
        self.redraw_requested = true;
    }

    pub fn cancel_region_screenshot(&mut self) {
        self.region_selection = None;
        self.region_freeze_requested = false;
        self.frozen_outputs.clear();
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
                if self.pending_screenshot.is_none() {
                    self.frozen_outputs.clear();
                }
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

pub fn region_being_selected_on(
    desktop: &Desktop,
    output: &Output,
) -> Option<Rectangle<i32, Logical>> {
    let Some(RegionSelection::Dragging { anchor }) = desktop.region_selection else {
        return None;
    };
    if desktop.space.output_under(anchor).next() != Some(output) {
        return None;
    }
    let output_geometry = desktop.space.output_geometry(output)?;
    let pointer_location = desktop.seat.get_pointer()?.current_location();
    rectangle_between(anchor, pointer_location).intersection(output_geometry)
}

pub fn selection_element(desktop: &Desktop, output: &Output) -> Option<SolidColorRenderElement> {
    let output_geometry = desktop.space.output_geometry(output)?;
    let region = region_being_selected_on(desktop, output)?;
    let scale = output_scale(output);
    let location = (region.loc - output_geometry.loc)
        .to_f64()
        .to_physical(scale)
        .to_i32_round();
    let buffer = SolidColorBuffer::new((region.size.w, region.size.h), SELECTION_COLOR);
    Some(SolidColorRenderElement::from_buffer(
        &buffer,
        location,
        scale,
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
    let frozen_outputs = std::mem::take(&mut desktop.frozen_outputs);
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
    match capture_region_to_png(
        desktop,
        renderer,
        &output,
        region_on_output,
        &frozen_outputs,
    ) {
        Ok(path) => {
            tracing::info!("saved screenshot to {}", path.display());
            copy_png_to_clipboard(desktop, &path);
        }
        Err(capture_error) => tracing::warn!("failed to save screenshot: {capture_error}"),
    }
}
