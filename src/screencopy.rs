use std::{
    error::Error,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    output::Output,
    reexports::{
        wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::{
            ExtImageCopyCaptureFrameV1, FailureReason,
        },
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::{wl_buffer::WlBuffer, wl_output, wl_shm},
        },
    },
    utils::{Buffer, Clock, Monotonic, Physical, Rectangle, Size, Transform},
    wayland::shm::{BufferData, with_buffer_contents, with_buffer_contents_mut},
};

use crate::{
    render::{BACKGROUND_COLOR, DesktopElement, desktop_elements, output_scale},
    state::{Desktop, client_is_outside_any_sandbox},
};

const MANAGER_VERSION: u32 = 3;
const FIRST_VERSION_WITH_DAMAGE: u32 = 2;
const FIRST_VERSION_WITH_BUFFER_DONE: u32 = 3;
const BYTES_PER_PIXEL: i32 = 4;
pub const OFFERED_FORMAT: wl_shm::Format = wl_shm::Format::Xrgb8888;
const FULL_REDRAW_BUFFER_AGE: usize = 0;
const BITS_IN_LOWER_SECONDS_WORD: u32 = 32;

pub struct ScreencopyFrameData {
    output: Output,
    region: Rectangle<i32, Physical>,
    draws_cursor: bool,
    was_copied: AtomicBool,
}

pub enum CaptureFrame {
    Screencopy(ZwlrScreencopyFrameV1),
    ImageCopy(ExtImageCopyCaptureFrameV1),
}

impl CaptureFrame {
    fn is_alive(&self) -> bool {
        match self {
            Self::Screencopy(frame) => frame.is_alive(),
            Self::ImageCopy(frame) => frame.is_alive(),
        }
    }

    fn failed(&self) {
        match self {
            Self::Screencopy(frame) => frame.failed(),
            Self::ImageCopy(frame) => frame.failed(FailureReason::Unknown),
        }
    }
}

pub struct PendingScreencopy {
    pub frame: CaptureFrame,
    pub buffer: WlBuffer,
    pub output: Output,
    pub only_window: Option<smithay::desktop::Window>,
    pub region: Rectangle<i32, Physical>,
    pub draws_cursor: bool,
    pub waits_for_new_frame: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ScreencopyMoment {
    ClientAsked,
    DisplayShowedNewFrame,
}

pub fn advertise_screencopy(display_handle: &DisplayHandle) {
    display_handle.create_global::<Desktop, ZwlrScreencopyManagerV1, _>(MANAGER_VERSION, ());
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Desktop {
    fn bind(
        _desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ZwlrScreencopyManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        data_init.init(manager, ());
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let (frame, overlay_cursor, wl_output, requested_region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (
                frame,
                overlay_cursor,
                output,
                Some(Rectangle::<i32, Physical>::new(
                    (x, y).into(),
                    (width, height).into(),
                )),
            ),
            _ => return,
        };

        let output = Output::from_resource(&wl_output);
        let region = output.as_ref().and_then(|output| {
            let whole_output = Rectangle::from_size(desktop.output_size(output)?);
            whole_output.intersection(requested_region.unwrap_or(whole_output))
        });
        let (Some(output), Some(region)) = (output, region) else {
            let frame = data_init.init(
                frame,
                ScreencopyFrameData {
                    output: desktop.monitors[0].output.clone(),
                    region: Rectangle::default(),
                    draws_cursor: false,
                    was_copied: AtomicBool::new(true),
                },
            );
            frame.failed();
            return;
        };

        let frame = data_init.init(
            frame,
            ScreencopyFrameData {
                output,
                region,
                draws_cursor: overlay_cursor != 0,
                was_copied: AtomicBool::new(false),
            },
        );
        frame.buffer(
            OFFERED_FORMAT,
            region.size.w as u32,
            region.size.h as u32,
            (region.size.w * BYTES_PER_PIXEL) as u32,
        );
        if frame.version() >= FIRST_VERSION_WITH_BUFFER_DONE {
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ScreencopyFrameData> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &ScreencopyFrameData,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        let (buffer, waits_for_new_frame) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        if data.was_copied.swap(true, Ordering::Relaxed) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "this frame has already been copied",
            );
            return;
        }
        if !buffer_fits_region(&buffer, data.region.size) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                "the buffer doesn't match the format and size that were offered",
            );
            return;
        }
        desktop.pending_screencopies.push(PendingScreencopy {
            frame: CaptureFrame::Screencopy(frame.clone()),
            buffer,
            output: data.output.clone(),
            only_window: None,
            region: data.region,
            draws_cursor: data.draws_cursor,
            waits_for_new_frame,
        });
        desktop.redraw_requested = true;
    }
}

pub fn buffer_fits_region(buffer: &WlBuffer, region_size: Size<i32, Physical>) -> bool {
    with_buffer_contents(buffer, |_, _, buffer_data: BufferData| {
        buffer_data.format == OFFERED_FORMAT
            && buffer_data.width == region_size.w
            && buffer_data.height == region_size.h
            && buffer_data.stride >= region_size.w * BYTES_PER_PIXEL
    })
    .unwrap_or(false)
}

fn write_pixels_to_buffer(
    pixels: &[u8],
    buffer: &WlBuffer,
    region_size: Size<i32, Physical>,
) -> Result<(), Box<dyn Error>> {
    let row_length = (region_size.w * BYTES_PER_PIXEL) as usize;
    with_buffer_contents_mut(buffer, |pool, pool_length, buffer_data: BufferData| {
        // SAFETY: the shm pool stays mapped for this call, as with_buffer_contents_mut promises.
        let pool = unsafe { std::slice::from_raw_parts_mut(pool, pool_length) };
        let buffer_bytes = &mut pool[buffer_data.offset as usize..];
        for (row, row_pixels) in pixels.chunks_exact(row_length).enumerate() {
            let row_start = row * buffer_data.stride as usize;
            buffer_bytes[row_start..row_start + row_length].copy_from_slice(row_pixels);
        }
    })?;
    Ok(())
}

// Crops and converts to XRGB while writing, so each pixel is handled once.
fn write_region_to_buffer(
    rendered_rgba: &[u8],
    output_size: Size<i32, Physical>,
    region: Rectangle<i32, Physical>,
    buffer: &WlBuffer,
) -> Result<(), Box<dyn Error>> {
    let bytes_per_pixel = BYTES_PER_PIXEL as usize;
    let output_row_length = output_size.w as usize * bytes_per_pixel;
    let region_row_length = region.size.w as usize * bytes_per_pixel;
    let region_column_start = region.loc.x as usize * bytes_per_pixel;
    with_buffer_contents_mut(buffer, |pool, pool_length, buffer_data: BufferData| {
        // SAFETY: the shm pool stays mapped for this call, as with_buffer_contents_mut promises.
        let pool = unsafe { std::slice::from_raw_parts_mut(pool, pool_length) };
        let buffer_bytes = &mut pool[buffer_data.offset as usize..];
        for row in 0..region.size.h as usize {
            let source_start =
                (region.loc.y as usize + row) * output_row_length + region_column_start;
            let source_row = &rendered_rgba[source_start..source_start + region_row_length];
            let destination_start = row * buffer_data.stride as usize;
            let destination_row =
                &mut buffer_bytes[destination_start..destination_start + region_row_length];
            let (source_pixels, _) = source_row.as_chunks::<{ BYTES_PER_PIXEL as usize }>();
            let (destination_pixels, _) =
                destination_row.as_chunks_mut::<{ BYTES_PER_PIXEL as usize }>();
            for (destination, source) in destination_pixels.iter_mut().zip(source_pixels) {
                *destination = [source[2], source[1], source[0], source[3]];
            }
        }
    })?;
    Ok(())
}

pub fn render_output_region(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    output: &Output,
    region: Rectangle<i32, Physical>,
    draws_cursor: bool,
    include_panel_pieces: bool,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let output_size = desktop
        .output_size(output)
        .ok_or("the captured output is gone")?;
    with_rendered_output_rgba(
        desktop,
        renderer,
        output,
        draws_cursor,
        include_panel_pieces,
        |rendered_rgba| cropped_xrgb_pixels(rendered_rgba, output_size, region),
    )
}

pub fn render_output_rgba(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    output: &Output,
    draws_cursor: bool,
    include_panel_pieces: bool,
) -> Result<Vec<u8>, Box<dyn Error>> {
    with_rendered_output_rgba(
        desktop,
        renderer,
        output,
        draws_cursor,
        include_panel_pieces,
        <[u8]>::to_vec,
    )
}

fn with_rendered_output_rgba<Used>(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    output: &Output,
    draws_cursor: bool,
    include_panel_pieces: bool,
    use_pixels: impl FnOnce(&[u8]) -> Used,
) -> Result<Used, Box<dyn Error>> {
    if desktop.desktop_is_hidden() {
        return Err("the desktop is hidden".into());
    }
    let output_size = desktop
        .output_size(output)
        .ok_or("the captured output is gone")?;
    let elements: Vec<DesktopElement> =
        desktop_elements(desktop, output, renderer, include_panel_pieces)
            .map_err(|render_error| format!("{render_error:?}"))?
            .into_iter()
            .filter(|element| draws_cursor || !matches!(element, DesktopElement::Cursor(_)))
            .collect();

    with_rendered_elements_rgba(
        renderer,
        output_size,
        output_scale(output),
        &elements,
        use_pixels,
    )
}

fn render_elements_to_rgba<RenderedElement>(
    renderer: &mut GlesRenderer,
    output_size: Size<i32, Physical>,
    scale: smithay::utils::Scale<f64>,
    elements: &[RenderedElement],
) -> Result<Vec<u8>, Box<dyn Error>>
where
    RenderedElement: smithay::backend::renderer::element::RenderElement<GlesRenderer>,
{
    with_rendered_elements_rgba(renderer, output_size, scale, elements, <[u8]>::to_vec)
}

fn with_rendered_elements_rgba<RenderedElement, Used>(
    renderer: &mut GlesRenderer,
    output_size: Size<i32, Physical>,
    scale: smithay::utils::Scale<f64>,
    elements: &[RenderedElement],
    use_pixels: impl FnOnce(&[u8]) -> Used,
) -> Result<Used, Box<dyn Error>>
where
    RenderedElement: smithay::backend::renderer::element::RenderElement<GlesRenderer>,
{
    let buffer_size: Size<i32, Buffer> = (output_size.w, output_size.h).into();
    let mut texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, buffer_size)?;
    let mut framebuffer = renderer.bind(&mut texture)?;
    let mut damage_tracker = OutputDamageTracker::new(output_size, scale, Transform::Normal);
    let rendered_output = damage_tracker
        .render_output(
            renderer,
            &mut framebuffer,
            FULL_REDRAW_BUFFER_AGE,
            elements,
            BACKGROUND_COLOR,
        )
        .map_err(|render_error| format!("{render_error:?}"))?;
    rendered_output.sync.wait()?;

    let whole_output = Rectangle::<i32, Buffer>::from_size(buffer_size);
    let mapping = renderer.copy_framebuffer(&framebuffer, whole_output, Fourcc::Abgr8888)?;
    let rendered = renderer.map_texture(&mapping)?;
    Ok(use_pixels(rendered))
}

fn render_window(
    desktop: &Desktop,
    renderer: &mut GlesRenderer,
    window: &smithay::desktop::Window,
    output: &Output,
    window_size: Size<i32, Physical>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    if desktop.desktop_is_hidden() {
        return Err("the desktop is hidden".into());
    }
    let scale = output_scale(output);
    let elements = crate::render::lone_window_elements(window, renderer, scale);
    let rendered_rgba = render_elements_to_rgba(renderer, window_size, scale, &elements)?;
    Ok(cropped_xrgb_pixels(
        &rendered_rgba,
        window_size,
        Rectangle::from_size(window_size),
    ))
}

// Smithay's GlesMapping always reports itself as flipped, but rendering with
// Transform::Normal already reads back with the top row of the output first.
pub fn crop_rgba(
    rendered_rgba: &[u8],
    output_size: Size<i32, Physical>,
    region: Rectangle<i32, Physical>,
) -> Vec<u8> {
    let bytes_per_pixel = BYTES_PER_PIXEL as usize;
    let output_row_length = output_size.w as usize * bytes_per_pixel;
    let region_row_length = region.size.w as usize * bytes_per_pixel;
    let region_row_start = region.loc.x as usize * bytes_per_pixel;

    let mut pixels = Vec::with_capacity(region_row_length * region.size.h as usize);
    for row in region.loc.y..region.loc.y + region.size.h {
        let row_start = row as usize * output_row_length + region_row_start;
        for rgba in
            rendered_rgba[row_start..row_start + region_row_length].chunks_exact(bytes_per_pixel)
        {
            pixels.extend_from_slice(rgba);
        }
    }
    pixels
}

fn cropped_xrgb_pixels(
    rendered_rgba: &[u8],
    output_size: Size<i32, Physical>,
    region: Rectangle<i32, Physical>,
) -> Vec<u8> {
    let mut pixels = crop_rgba(rendered_rgba, output_size, region);
    for pixel in pixels.as_chunks_mut::<{ BYTES_PER_PIXEL as usize }>().0 {
        pixel.swap(0, 2);
    }
    pixels
}

fn report_copied(copy: &PendingScreencopy) {
    let captured_at: Duration = Clock::<Monotonic>::new().now().into();
    let seconds = captured_at.as_secs();
    let seconds_upper_word = (seconds >> BITS_IN_LOWER_SECONDS_WORD) as u32;
    let seconds_lower_word = seconds as u32;
    match &copy.frame {
        CaptureFrame::Screencopy(frame) => {
            if copy.waits_for_new_frame && frame.version() >= FIRST_VERSION_WITH_DAMAGE {
                frame.damage(0, 0, copy.region.size.w as u32, copy.region.size.h as u32);
            }
            frame.flags(Flags::empty());
            frame.ready(
                seconds_upper_word,
                seconds_lower_word,
                captured_at.subsec_nanos(),
            );
        }
        CaptureFrame::ImageCopy(frame) => {
            frame.transform(wl_output::Transform::Normal);
            frame.damage(0, 0, copy.region.size.w, copy.region.size.h);
            frame.presentation_time(
                seconds_upper_word,
                seconds_lower_word,
                captured_at.subsec_nanos(),
            );
            frame.ready();
        }
    }
}

fn copy_output_region(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    copy: &PendingScreencopy,
) -> Result<(), Box<dyn Error>> {
    let output_size = desktop
        .output_size(&copy.output)
        .ok_or("the captured output is gone")?;
    with_rendered_output_rgba(
        desktop,
        renderer,
        &copy.output,
        copy.draws_cursor,
        true,
        |rendered_rgba| {
            write_region_to_buffer(rendered_rgba, output_size, copy.region, &copy.buffer)
        },
    )?
}

pub fn complete_pending_screencopies(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    moment: ScreencopyMoment,
) {
    if desktop.pending_screencopies.is_empty() {
        return;
    }
    let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut desktop.pending_screencopies)
        .into_iter()
        .filter(|copy| copy.frame.is_alive())
        .partition(|copy| {
            moment == ScreencopyMoment::DisplayShowedNewFrame || !copy.waits_for_new_frame
        });
    desktop.pending_screencopies = waiting;

    for copy in ready {
        let copied = match &copy.only_window {
            Some(window) => {
                render_window(desktop, renderer, window, &copy.output, copy.region.size).and_then(
                    |pixels| write_pixels_to_buffer(&pixels, &copy.buffer, copy.region.size),
                )
            }
            None => copy_output_region(desktop, renderer, &copy),
        };
        match copied {
            Ok(()) => report_copied(&copy),
            Err(copy_error) => {
                tracing::warn!("failed to capture the screen: {copy_error}");
                copy.frame.failed();
            }
        }
    }
}
