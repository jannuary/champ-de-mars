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
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    input::EVDEV_LEFT_BUTTON,
    render::output_scale,
    screencopy::{crop_rgba, render_output_rgba},
    state::Desktop,
};

const SCREENSHOT_DIRECTORY_FROM_HOME: &str = "Pictures/Screenshots";
const UNSAVED_SCREENSHOT_DIRECTORY_NAME: &str = "champ-de-mars-screenshots";
const SAVED_LINE_START: &str = "saved";
const COPIED_ONLY_LINE_START: &str = "copied";
const FAILED_LINE: &str = "failed";
const CLIPBOARD_COPY_PROGRAM: &str = "wl-copy";
const SCREENSHOT_MIME_TYPE: &str = "image/png";
const SHELL_PROGRAM: &str = "sh";
const SHELL_COMMAND_FLAG: &str = "-c";
// Premultiplied, because the renderer blends solid colours with ONE, ONE_MINUS_SRC_ALPHA.
pub const SELECTION_COLOR: [f32; 4] = [0.05, 0.1375, 0.25, 0.25];
const DIMMING_OPACITY: f32 = 0.5;
pub const DIMMING_COLOR: [f32; 4] = [0.0, 0.0, 0.0, DIMMING_OPACITY];
const FULLY_OPAQUE: f32 = 1.0;
const FROZEN_IMAGE_SCALE: i32 = 1;
pub const CAPTURE_PICKER_NAMESPACE: &str = "champ-de-mars-capture-chooser";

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
    pub rgba_pixels_with_pointer: Vec<u8>,
    pub image_with_pointer: MemoryRenderBuffer,
}

impl FrozenOutput {
    fn pixels(&self, with_pointer: bool) -> &[u8] {
        match with_pointer {
            true => &self.rgba_pixels_with_pointer,
            false => &self.rgba_pixels,
        }
    }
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

// A screenshot that is only copied still needs a file, for the clipboard
// tool and the picker's thumbnail; the picker removes it afterwards.
fn screenshot_directory(saves_to_disk: bool) -> Result<PathBuf, Box<dyn Error>> {
    if !saves_to_disk {
        let runtime_directory =
            std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR isn't set")?;
        return Ok(PathBuf::from(runtime_directory).join(UNSAVED_SCREENSHOT_DIRECTORY_NAME));
    }
    let home = std::env::var_os("HOME").ok_or("HOME isn't set")?;
    Ok(PathBuf::from(home).join(SCREENSHOT_DIRECTORY_FROM_HOME))
}

fn frozen_image_of(rgba_pixels: &[u8], output_size: Size<i32, Physical>) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        rgba_pixels,
        Fourcc::Abgr8888,
        (output_size.w, output_size.h),
        FROZEN_IMAGE_SCALE,
        Transform::Normal,
        None,
    )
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
    let rgba_pixels_with_pointer = render_output_rgba(desktop, renderer, output, true, true)?;
    Ok(FrozenOutput {
        output: output.clone(),
        output_size,
        image: frozen_image_of(&rgba_pixels, output_size),
        image_with_pointer: frozen_image_of(&rgba_pixels_with_pointer, output_size),
        rgba_pixels,
        rgba_pixels_with_pointer,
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
        Ok(frozen_outputs) => {
            desktop.frozen_outputs = frozen_outputs;
            if desktop.capture_picker_requested {
                desktop.capture_picker_requested = false;
                desktop.show_capture_controls();
            }
        }
        Err(freeze_error) => {
            tracing::warn!("failed to freeze the screen: {freeze_error}");
            desktop.cancel_region_screenshot();
        }
    }
}

pub fn frozen_image_for(desktop: &Desktop, output: &Output) -> Option<MemoryRenderBuffer> {
    let previews_pointer = desktop.capture_picker_open && desktop.capture.shows_pointer;
    desktop
        .frozen_outputs
        .iter()
        .find(|frozen| frozen.output == *output)
        .map(|frozen| match previews_pointer {
            true => frozen.image_with_pointer.clone(),
            false => frozen.image.clone(),
        })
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
    let with_pointer = desktop.capture.shows_pointer;
    let saves_to_disk = desktop.capture.saves_to_disk;
    let rgba_pixels = match frozen_outputs
        .iter()
        .find(|frozen| frozen.output == *output)
    {
        Some(frozen) => crop_rgba(frozen.pixels(with_pointer), frozen.output_size, region),
        None => {
            let output_size = desktop
                .output_size(output)
                .ok_or("the captured output is gone")?;
            let whole_output = render_output_rgba(desktop, renderer, output, with_pointer, true)?;
            crop_rgba(&whole_output, output_size, region)
        }
    };
    let image = image::RgbaImage::from_raw(region.size.w as u32, region.size.h as u32, rgba_pixels)
        .ok_or("the captured pixels don't fit the region")?;

    let directory = screenshot_directory(saves_to_disk)?;
    std::fs::create_dir_all(&directory)?;
    let milliseconds_since_epoch = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let path = directory.join(format!("Screenshot-{milliseconds_since_epoch}.png"));
    image.save(&path)?;
    Ok(path)
}

impl Desktop {
    pub fn open_capture_controls(&mut self) {
        if self.capture_picker_requested || self.capture_picker_open || self.is_selecting_region() {
            return;
        }
        self.capture_picker_generation += 1;
        self.capture_picker_requested = true;
        self.prepare_capture_overlay();
        self.region_freeze_requested = true;
        self.redraw_requested = true;
    }

    pub fn capture_picker_surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (layer, _) = self.layer_under(location, &[Layer::Overlay])?;
        if layer.namespace() != CAPTURE_PICKER_NAMESPACE {
            return None;
        }
        self.surface_under_layers(location, &[Layer::Overlay])
    }

    fn show_capture_controls(&mut self) {
        self.capture_picker_open = true;
        let generation = self.capture_picker_generation;
        let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("panel/run-capture.sh");
        let child = Command::new(program)
            .arg("--frozen-picker")
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .stdout(Stdio::piped())
            .stdin(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                tracing::warn!("could not open capture controls: {error}");
                self.capture_picker_open = false;
                self.start_region_screenshot();
                return;
            }
        };
        self.capture_picker_pid = Some(child.id());
        self.capture_picker_input = child.stdin.take();
        let Some(output) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            self.capture_picker_pid = None;
            self.cancel_region_screenshot();
            return;
        };
        let (sender, receiver) = channel::channel::<String>();
        if let Err(error) = self
            .loop_handle
            .insert_source(receiver, move |event, _, desktop| {
                if desktop.capture_picker_generation != generation {
                    return;
                }
                match event {
                    ChannelEvent::Msg(request) if !desktop.session_is_locked() => {
                        desktop.do_what_capture_picker_asked(&request)
                    }
                    ChannelEvent::Closed if desktop.capture_picker_open => {
                        desktop.capture_picker_pid = None;
                        desktop.cancel_region_screenshot();
                    }
                    _ => {}
                }
            })
        {
            tracing::warn!("could not watch capture controls: {error}");
            let _ = child.kill();
            let _ = child.wait();
            self.capture_picker_pid = None;
            self.cancel_region_screenshot();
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
        for line in self.replay_state_lines() {
            self.tell_capture_picker(&line);
        }
    }

    pub fn is_selecting_region(&self) -> bool {
        self.region_selection.is_some()
    }

    pub fn region_is_frozen(&self) -> bool {
        !self.frozen_outputs.is_empty()
    }

    pub fn start_region_screenshot(&mut self) {
        self.region_selection = Some(RegionSelection::Choosing);
        self.region_freeze_requested = self.frozen_outputs.is_empty();
        self.grab_cursor_icon = Some(CursorIcon::Crosshair);
        self.redraw_requested = true;
    }

    pub fn cancel_region_screenshot(&mut self) {
        self.capture_picker_generation += 1;
        self.capture_picker_requested = false;
        self.capture_picker_open = false;
        self.capture.selection_drag = None;
        self.capture_picker_input = None;
        if let Some(pid) = self.capture_picker_pid.take() {
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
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
        let pointer_location = self.pointer.current_location();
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
    let pointer_location = desktop.pointer.current_location();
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

// Tells the picker, if it is waiting, how its screenshot went, so it can show the result.
fn report_screenshot_to_picker(desktop: &mut Desktop, saved: Option<&Path>) {
    let line = match saved {
        Some(path) if desktop.capture.saves_to_disk => {
            format!("{SAVED_LINE_START} {}", path.display())
        }
        Some(path) => format!("{COPIED_ONLY_LINE_START} {}", path.display()),
        None => FAILED_LINE.to_string(),
    };
    desktop.tell_capture_picker(&line);
    desktop.capture_picker_input = None;
}

fn copy_png_to_clipboard(desktop: &mut Desktop, path: &Path) {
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
    let captured = pixels_of_region(desktop, region)
        .ok_or_else(|| "the captured area is on no display".into())
        .and_then(|(output, region_on_output)| {
            capture_region_to_png(
                desktop,
                renderer,
                &output,
                region_on_output,
                &frozen_outputs,
            )
        });
    match captured {
        Ok(path) => {
            tracing::info!("saved screenshot to {}", path.display());
            copy_png_to_clipboard(desktop, &path);
            report_screenshot_to_picker(desktop, Some(&path));
        }
        Err(capture_error) => {
            tracing::warn!("failed to save screenshot: {capture_error}");
            report_screenshot_to_picker(desktop, None);
        }
    }
}

fn pixels_of_region(
    desktop: &Desktop,
    region: Rectangle<i32, Logical>,
) -> Option<(Output, Rectangle<i32, Physical>)> {
    let output = desktop
        .space
        .output_under(region.loc.to_f64())
        .next()
        .cloned()?;
    let output_geometry = desktop.space.output_geometry(&output)?;
    let output_size = desktop.output_size(&output)?;
    let region_on_output = Rectangle::new(region.loc - output_geometry.loc, region.size)
        .to_physical_precise_round(output_scale(&output))
        .intersection(Rectangle::from_size(output_size))?;
    Some((output, region_on_output))
}
