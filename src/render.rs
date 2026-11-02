use std::time::Duration;

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{
            ImportDma,
            damage::{Error as DamageError, OutputDamageTracker, RenderOutputResult},
            element::{
                AsRenderElements, Kind,
                memory::MemoryRenderBufferRenderElement,
                solid::{SolidColorBuffer, SolidColorRenderElement},
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                utils::{Relocate, RelocateRenderElement, RescaleRenderElement},
            },
            gles::{GlesError, GlesRenderer, GlesTarget},
        },
    },
    desktop::{
        space::{SpaceRenderElements, space_render_elements},
        utils::send_frames_surface_tree,
    },
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    output::Output,
    reexports::wayland_server::Resource,
    render_elements,
    utils::{Logical, Point, Scale},
    wayland::{compositor::with_states, dmabuf::DmabufFeedbackBuilder},
};

use crate::{state::Desktop, tiling::miniature_region};

const BACKGROUND_COLOR: [f32; 4] = [0.08, 0.09, 0.11, 1.0];
const FALLBACK_CURSOR_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const FALLBACK_CURSOR_SIZE: (i32, i32) = (8, 8);
const FULLY_OPAQUE: f32 = 1.0;
const OUTPUT_SCALE: f64 = 1.0;
const NO_FRAME_CALLBACK_THROTTLE: Duration = Duration::ZERO;

render_elements! {
    pub CursorElement<=GlesRenderer>;
    ClientSurface=WaylandSurfaceRenderElement<GlesRenderer>,
    FallbackSquare=SolidColorRenderElement,
}

render_elements! {
    pub DesktopElement<=GlesRenderer>;
    Cursor=CursorElement,
    Window=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    Miniature=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Wallpaper=MemoryRenderBufferRenderElement<GlesRenderer>,
}

pub fn advertise_dmabuf_support(desktop: &mut Desktop, renderer: &GlesRenderer) {
    let dmabuf_formats = renderer.dmabuf_formats();
    let render_node = EGLDevice::device_for_display(renderer.egl_context().display())
        .and_then(|device| device.try_get_render_node())
        .ok()
        .flatten();

    let Some(render_node) = render_node else {
        desktop
            .dmabuf_state
            .create_global::<Desktop>(&desktop.display_handle, dmabuf_formats);
        return;
    };

    let default_feedback = DmabufFeedbackBuilder::new(render_node.dev_id(), dmabuf_formats)
        .build()
        .expect("the render node's own formats always form valid feedback");
    desktop
        .dmabuf_state
        .create_global_with_default_feedback::<Desktop>(&desktop.display_handle, &default_feedback);
}

fn pointer_is_on_output(desktop: &Desktop, output: &Output) -> bool {
    let pointer_location = desktop.seat.get_pointer().unwrap().current_location();
    desktop.space.output_under(pointer_location).next() == Some(output)
}

fn cursor_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Vec<CursorElement> {
    if !pointer_is_on_output(desktop, output) {
        return Vec::new();
    }
    let output_origin = desktop
        .space
        .output_geometry(output)
        .map(|geometry| geometry.loc)
        .unwrap_or_default();
    let pointer_location =
        desktop.seat.get_pointer().unwrap().current_location() - output_origin.to_f64();

    let CursorImageStatus::Surface(cursor_surface) = &desktop.cursor_status else {
        return fallback_cursor_elements(desktop, pointer_location);
    };
    if !cursor_surface.is_alive() {
        desktop.cursor_status = CursorImageStatus::default_named();
        return fallback_cursor_elements(desktop, pointer_location);
    }

    let hotspot = with_states(cursor_surface, |surface_states| {
        surface_states
            .data_map
            .get::<CursorImageSurfaceData>()
            .map(|attributes| attributes.lock().unwrap().hotspot)
            .unwrap_or_default()
    });
    let scale = Scale::from(OUTPUT_SCALE);
    let cursor_location = (pointer_location - hotspot.to_f64())
        .to_physical(scale)
        .to_i32_round();
    render_elements_from_surface_tree(
        renderer,
        cursor_surface,
        cursor_location,
        scale,
        FULLY_OPAQUE,
        Kind::Cursor,
    )
}

fn fallback_cursor_elements(
    desktop: &Desktop,
    pointer_location: Point<f64, Logical>,
) -> Vec<CursorElement> {
    if matches!(desktop.cursor_status, CursorImageStatus::Hidden) {
        return Vec::new();
    }
    let scale = Scale::from(OUTPUT_SCALE);
    let cursor_location = pointer_location.to_physical(scale).to_i32_round();
    vec![CursorElement::FallbackSquare(
        SolidColorRenderElement::from_buffer(
            &desktop.fallback_cursor_buffer,
            cursor_location,
            scale,
            FULLY_OPAQUE,
            Kind::Cursor,
        ),
    )]
}

pub fn new_fallback_cursor_buffer() -> SolidColorBuffer {
    SolidColorBuffer::new(FALLBACK_CURSOR_SIZE, FALLBACK_CURSOR_COLOR)
}

fn wallpaper_element(
    desktop: &Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Result<Option<MemoryRenderBufferRenderElement<GlesRenderer>>, GlesError> {
    let Some(wallpaper) = &desktop.wallpaper else {
        return Ok(None);
    };
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Ok(None);
    };
    wallpaper
        .render_element(renderer, output_geometry.size)
        .map(Some)
}

fn miniature_elements(
    desktop: &Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Vec<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let miniatures_front_to_back = desktop
        .monitors
        .iter()
        .filter(|monitor| monitor.output == *output)
        .flat_map(|monitor| {
            monitor
                .active_workspace()
                .windows_bottom_to_top
                .iter()
                .rev()
        })
        .filter_map(|window| Some((window, miniature_region(window)?)));

    let mut elements = Vec::new();
    for (window, region) in miniatures_front_to_back {
        let window_geometry = window.geometry();
        if window_geometry.size.w <= 0 || window_geometry.size.h <= 0 {
            continue;
        }
        let scale = (region.size.w as f64 / window_geometry.size.w as f64)
            .min(region.size.h as f64 / window_geometry.size.h as f64);
        let centering_x = (region.size.w as f64 - window_geometry.size.w as f64 * scale) / 2.0;
        let centering_y = (region.size.h as f64 - window_geometry.size.h as f64 * scale) / 2.0;
        let location = Point::<f64, Logical>::from((
            (region.loc.x - output_geometry.loc.x) as f64 + centering_x
                - window_geometry.loc.x as f64 * scale,
            (region.loc.y - output_geometry.loc.y) as f64 + centering_y
                - window_geometry.loc.y as f64 * scale,
        ));
        let physical_location = location
            .to_physical(Scale::from(OUTPUT_SCALE))
            .to_i32_round();
        let unscaled_elements = window
            .render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                physical_location,
                Scale::from(OUTPUT_SCALE),
                FULLY_OPAQUE,
            );
        elements.extend(
            unscaled_elements.into_iter().map(|element| {
                RescaleRenderElement::from_element(element, physical_location, scale)
            }),
        );
    }
    elements
}

fn desktop_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Result<Vec<DesktopElement>, DamageError<GlesError>> {
    let cursor_elements = cursor_elements(desktop, output, renderer);
    let window_elements = space_render_elements(renderer, [&desktop.space], output, FULLY_OPAQUE)?;
    let miniature_elements = miniature_elements(desktop, output, renderer);
    let wallpaper_element =
        wallpaper_element(desktop, output, renderer).map_err(DamageError::Rendering)?;

    Ok(cursor_elements
        .into_iter()
        .map(DesktopElement::from)
        .chain(window_elements.into_iter().map(DesktopElement::from))
        .chain(
            miniature_elements
                .into_iter()
                .map(DesktopElement::Miniature),
        )
        .chain(wallpaper_element.map(DesktopElement::from))
        .collect())
}

pub fn render_desktop<'tracker>(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
    framebuffer: &mut GlesTarget<'_>,
    buffer_age: usize,
    damage_tracker: &'tracker mut OutputDamageTracker,
) -> Result<RenderOutputResult<'tracker>, DamageError<GlesError>> {
    let elements_front_to_back = desktop_elements(desktop, output, renderer)?;
    damage_tracker.render_output(
        renderer,
        framebuffer,
        buffer_age,
        &elements_front_to_back,
        BACKGROUND_COLOR,
    )
}

pub fn render_monitors_side_by_side<'tracker>(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    framebuffer: &mut GlesTarget<'_>,
    buffer_age: usize,
    damage_tracker: &'tracker mut OutputDamageTracker,
) -> Result<RenderOutputResult<'tracker>, DamageError<GlesError>> {
    let outputs: Vec<Output> = desktop
        .monitors
        .iter()
        .map(|monitor| monitor.output.clone())
        .collect();

    let mut elements_front_to_back = Vec::new();
    for output in &outputs {
        let Some(output_geometry) = desktop.space.output_geometry(output) else {
            continue;
        };
        let output_origin = output_geometry.loc.to_physical(OUTPUT_SCALE as i32);
        let monitor_elements = desktop_elements(desktop, output, renderer)?;
        elements_front_to_back.extend(monitor_elements.into_iter().map(|element| {
            RelocateRenderElement::from_element(element, output_origin, Relocate::Relative)
        }));
    }
    damage_tracker.render_output(
        renderer,
        framebuffer,
        buffer_age,
        &elements_front_to_back,
        BACKGROUND_COLOR,
    )
}

pub fn send_frame_callbacks(desktop: &Desktop, output: &Output) {
    let elapsed = desktop.start_time.elapsed();
    let visible_windows = desktop
        .monitors
        .iter()
        .filter(|monitor| monitor.output == *output)
        .flat_map(|monitor| &monitor.active_workspace().windows_bottom_to_top);
    for window in visible_windows.chain(&desktop.unmanaged_windows) {
        window.send_frame(output, elapsed, Some(NO_FRAME_CALLBACK_THROTTLE), |_, _| {
            Some(output.clone())
        });
    }
    if !pointer_is_on_output(desktop, output) {
        return;
    }
    if let CursorImageStatus::Surface(cursor_surface) = &desktop.cursor_status {
        send_frames_surface_tree(
            cursor_surface,
            output,
            elapsed,
            Some(NO_FRAME_CALLBACK_THROTTLE),
            |_, _| Some(output.clone()),
        );
    }
}
