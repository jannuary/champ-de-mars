use std::time::Duration;

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{
            ImportDma,
            damage::{Error as DamageError, OutputDamageTracker, RenderOutputResult},
            element::{
                Kind,
                solid::{SolidColorBuffer, SolidColorRenderElement},
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
            gles::{GlesError, GlesRenderer, GlesTarget},
        },
    },
    desktop::{space::render_output, utils::send_frames_surface_tree},
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    output::Output,
    reexports::wayland_server::Resource,
    render_elements,
    utils::{Logical, Point, Scale},
    wayland::{compositor::with_states, dmabuf::DmabufFeedbackBuilder},
};

use crate::state::Desktop;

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

fn cursor_elements(desktop: &mut Desktop, renderer: &mut GlesRenderer) -> Vec<CursorElement> {
    let pointer_location = desktop.seat.get_pointer().unwrap().current_location();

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

pub fn render_desktop<'tracker>(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
    framebuffer: &mut GlesTarget<'_>,
    buffer_age: usize,
    damage_tracker: &'tracker mut OutputDamageTracker,
) -> Result<RenderOutputResult<'tracker>, DamageError<GlesError>> {
    let cursor_elements = cursor_elements(desktop, renderer);
    render_output::<GlesRenderer, CursorElement, _, _>(
        output,
        renderer,
        framebuffer,
        FULLY_OPAQUE,
        buffer_age,
        [&desktop.space],
        &cursor_elements,
        damage_tracker,
        BACKGROUND_COLOR,
    )
}

pub fn send_frame_callbacks(desktop: &Desktop, output: &Output) {
    let elapsed = desktop.start_time.elapsed();
    for window in desktop.space.elements() {
        window.send_frame(output, elapsed, Some(NO_FRAME_CALLBACK_THROTTLE), |_, _| {
            Some(output.clone())
        });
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
