use std::time::Duration;

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{
            ImportDma,
            damage::{Error as DamageError, OutputDamageTracker, RenderOutputResult},
            element::{
                AsRenderElements, Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::{SolidColorBuffer, SolidColorRenderElement},
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                texture::TextureRenderElement,
                utils::{CropRenderElement, Relocate, RelocateRenderElement, RescaleRenderElement},
            },
            gles::{GlesError, GlesRenderer, GlesTarget, GlesTexProgram, GlesTexture},
        },
    },
    desktop::{
        LayerSurface, PopupManager, Window, layer_map_for_output, utils::send_frames_surface_tree,
    },
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    output::Output,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    render_elements,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
    wayland::{compositor::with_states, dmabuf::DmabufFeedbackBuilder, seat::WaylandFocus},
};

use crate::{
    app_grid::is_app_grid,
    capture_overlay::{SELECTION_HANDLE_DIAMETER, overlay_shapes},
    closing::{ClosingWindow, forget_window_contents, remember_window_contents},
    cursor::CursorFrame,
    dash::is_dash,
    foreground::{ForegroundElement, compile_foreground},
    layer_shell::{layers_above_windows, layers_below_windows},
    overview_drag::{
        CLOSE_BUTTON_ICON_NAME, CLOSE_BUTTON_IMAGE_SIZE, close_button_pixels, close_button_region,
    },
    panel::{is_panel_piece, maximized_bar_element, style_for_piece},
    pointer_highlight::MAXIMUM_CURSOR_SCALE,
    rounded::{CORNER_RADIUS, RoundedElement, Rounding, compile_rounded_corners, texture_size},
    screenshot::{frozen_image_for, selection_element},
    state::Desktop,
    tiling::{
        SpawnAppearance, TilingMode, closing_appearance, miniature_region, rubber_band_frame,
        rubber_band_is_moving, spawn_animation_is_running, spawn_appearance, tiling_mode,
    },
    wallpaper::WallpaperFade,
    workspaces::{WindowSwapAnimation, WorkspaceSlide},
};

pub const BACKGROUND_COLOR: [f32; 4] = [0.08, 0.09, 0.11, 1.0];
const DASH_SLIDE_DISTANCE: f64 = 12.0;
const OVERVIEW_DIM_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.28];
const SWITCHER_SELECTION_COLOR: [f32; 4] = [0.2, 0.45, 0.9, 0.9];
const SWITCHER_BORDER_WIDTH: i32 = 3;
const HIDDEN_DESKTOP_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
// Premultiplied, because the renderer blends solid colours with ONE, ONE_MINUS_SRC_ALPHA.
const DRAG_PREVIEW_COLOR: [f32; 4] = [0.04, 0.11, 0.2, 0.2];
const DRAG_PREVIEW_BORDER_COLOR: [f32; 4] = [0.16, 0.44, 0.8, 0.8];
const DRAG_PREVIEW_BORDER_WIDTH: i32 = 2;
const FALLBACK_CURSOR_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const FALLBACK_CURSOR_SIZE: (i32, i32) = (8, 8);
const FULLY_OPAQUE: f32 = 1.0;
pub fn output_scale(output: &Output) -> Scale<f64> {
    Scale::from(output.current_scale().fractional_scale())
}
const NO_FRAME_CALLBACK_THROTTLE: Duration = Duration::ZERO;

render_elements! {
    pub CursorElement<=GlesRenderer>;
    ClientSurface=WaylandSurfaceRenderElement<GlesRenderer>,
    Themed=MemoryRenderBufferRenderElement<GlesRenderer>,
    ScaledClientSurface=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    ScaledThemed=RescaleRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    FallbackSquare=SolidColorRenderElement,
}

render_elements! {
    pub WorkspaceElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Window=RoundedElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Scaled=RoundedElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    Rubber=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Icon=MemoryRenderBufferRenderElement<GlesRenderer>,
}

render_elements! {
    pub DesktopElement<=GlesRenderer>;
    Workspace=CropRenderElement<RelocateRenderElement<WorkspaceElement>>,
    Cursor=CursorElement,
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Window=RoundedElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Miniature=RoundedElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    Closing=RoundedElement<RescaleRenderElement<TextureRenderElement<GlesTexture>>>,
    Image=MemoryRenderBufferRenderElement<GlesRenderer>,
    Solid=SolidColorRenderElement,
    Foreground=ForegroundElement<WaylandSurfaceRenderElement<GlesRenderer>>,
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
    let pointer_location = desktop.pointer.current_location();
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
    let scale = output_scale(output);
    let output_origin = desktop
        .space
        .output_geometry(output)
        .map(|geometry| geometry.loc)
        .unwrap_or_default();
    let pointer_location = desktop.pointer.current_location() - output_origin.to_f64();

    let cursor_scale = cursor_highlight_scale(desktop);

    if let Some(icon) = desktop.grab_cursor_icon {
        return named_cursor_elements(
            desktop,
            icon,
            pointer_location,
            scale,
            cursor_scale,
            renderer,
        );
    }
    match desktop.cursor_status.clone() {
        CursorImageStatus::Hidden => Vec::new(),
        CursorImageStatus::Named(icon) => named_cursor_elements(
            desktop,
            icon,
            pointer_location,
            scale,
            cursor_scale,
            renderer,
        ),
        CursorImageStatus::Surface(cursor_surface) if !cursor_surface.is_alive() => {
            desktop.cursor_status = CursorImageStatus::default_named();
            named_cursor_elements(
                desktop,
                CursorIcon::Default,
                pointer_location,
                scale,
                cursor_scale,
                renderer,
            )
        }
        CursorImageStatus::Surface(cursor_surface) => scale_cursor_elements(
            client_cursor_elements(&cursor_surface, pointer_location, scale, renderer),
            cursor_scale,
            pointer_location,
            scale,
        ),
    }
}

fn scale_cursor_elements(
    elements: Vec<CursorElement>,
    cursor_scale: f64,
    pointer_location: Point<f64, Logical>,
    scale: Scale<f64>,
) -> Vec<CursorElement> {
    if cursor_scale <= 1.0 {
        return elements;
    }
    let origin = pointer_location.to_physical(scale).to_i32_round();
    elements
        .into_iter()
        .map(|element| match element {
            CursorElement::ClientSurface(surface) => CursorElement::ScaledClientSurface(
                RescaleRenderElement::from_element(surface, origin, cursor_scale),
            ),
            CursorElement::Themed(cursor) => CursorElement::ScaledThemed(
                RescaleRenderElement::from_element(cursor, origin, cursor_scale),
            ),
            CursorElement::FallbackSquare(square) => CursorElement::FallbackSquare(square),
            CursorElement::ScaledClientSurface(cursor) => {
                CursorElement::ScaledClientSurface(cursor)
            }
            CursorElement::ScaledThemed(cursor) => CursorElement::ScaledThemed(cursor),
        })
        .collect()
}

fn cursor_highlight_scale(desktop: &mut Desktop) -> f64 {
    let cursor_scale = desktop.pointer_highlight.cursor_scale();
    if desktop.pointer_highlight.is_active() {
        desktop.redraw_requested = true;
    }
    cursor_scale
}

fn client_cursor_elements(
    cursor_surface: &WlSurface,
    pointer_location: Point<f64, Logical>,
    scale: Scale<f64>,
    renderer: &mut GlesRenderer,
) -> Vec<CursorElement> {
    let hotspot = with_states(cursor_surface, |surface_states| {
        surface_states
            .data_map
            .get::<CursorImageSurfaceData>()
            .map(|attributes| attributes.lock().unwrap().hotspot)
            .unwrap_or_default()
    });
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

fn named_cursor_elements(
    desktop: &mut Desktop,
    icon: CursorIcon,
    pointer_location: Point<f64, Logical>,
    scale: Scale<f64>,
    cursor_scale: f64,
    renderer: &mut GlesRenderer,
) -> Vec<CursorElement> {
    if desktop.cursor_theme.is_animated(icon) {
        desktop.redraw_requested = true;
    }
    let elapsed = desktop.start_time.elapsed();
    let buffer_scale = scale.x.ceil() as i32;
    let resting_size = desktop.cursor_theme.size;
    let Some(resting_frame) = desktop
        .cursor_theme
        .frame(icon, elapsed, buffer_scale, resting_size)
    else {
        return fallback_cursor_elements(desktop, pointer_location, scale);
    };
    let themed_element = if cursor_scale <= 1.0 {
        themed_cursor_element(resting_frame, pointer_location, scale, 1.0, renderer)
    } else {
        let displayed_size = resting_frame.logical_size * cursor_scale;
        let enlarged_size = (f64::from(resting_size) * MAXIMUM_CURSOR_SCALE).round() as u32;
        let Some(enlarged_frame) =
            desktop
                .cursor_theme
                .frame(icon, elapsed, buffer_scale, enlarged_size)
        else {
            return fallback_cursor_elements(desktop, pointer_location, scale);
        };
        let rescale = displayed_size / enlarged_frame.logical_size;
        themed_cursor_element(enlarged_frame, pointer_location, scale, rescale, renderer)
    };
    match themed_element {
        Ok(element) => vec![element],
        Err(import_error) => {
            tracing::warn!("failed to draw the cursor: {import_error}");
            fallback_cursor_elements(desktop, pointer_location, scale)
        }
    }
}

fn themed_cursor_element(
    frame: &CursorFrame,
    pointer_location: Point<f64, Logical>,
    scale: Scale<f64>,
    rescale: f64,
    renderer: &mut GlesRenderer,
) -> Result<CursorElement, GlesError> {
    let frame_location = (pointer_location - frame.hotspot.to_f64()).to_physical(scale);
    let element = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        frame_location,
        &frame.buffer,
        None,
        None,
        None,
        Kind::Cursor,
    )?;
    if rescale == 1.0 {
        return Ok(CursorElement::Themed(element));
    }
    let pointer_origin = pointer_location.to_physical(scale).to_i32_round();
    Ok(CursorElement::ScaledThemed(
        RescaleRenderElement::from_element(element, pointer_origin, rescale),
    ))
}

fn fallback_cursor_elements(
    desktop: &Desktop,
    pointer_location: Point<f64, Logical>,
    scale: Scale<f64>,
) -> Vec<CursorElement> {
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

fn wallpaper_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Result<Vec<MemoryRenderBufferRenderElement<GlesRenderer>>, GlesError> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Ok(Vec::new());
    };
    if desktop
        .wallpaper_fade
        .as_ref()
        .is_some_and(WallpaperFade::is_finished)
    {
        desktop.wallpaper_fade = None;
    }
    let incoming_alpha = match &desktop.wallpaper_fade {
        Some(fade) => {
            desktop.redraw_requested = true;
            fade.progress()
        }
        None => FULLY_OPAQUE,
    };
    let mut elements = Vec::new();
    if let Some(wallpaper) = &desktop.wallpaper {
        elements.push(wallpaper.render_element(renderer, output_geometry.size, incoming_alpha)?);
    }
    if let Some(fade) = &desktop.wallpaper_fade {
        elements.push(fade.previous().render_element(
            renderer,
            output_geometry.size,
            FULLY_OPAQUE,
        )?);
    }
    Ok(elements)
}

fn rounded_corners_program(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
) -> Option<GlesTexProgram> {
    desktop
        .rounded_corners
        .get_or_insert_with(|| compile_rounded_corners(renderer))
        .clone()
}

fn window_has_rounded_corners(desktop: &Desktop, window: &Window) -> bool {
    desktop.monitor_index_holding(window).is_some() && !tiling_mode(window).needs_whole_workspace()
}

fn popup_elements(
    window: &Window,
    renderer: &mut GlesRenderer,
    render_location: Point<i32, Physical>,
    scale: Scale<f64>,
) -> Vec<WaylandSurfaceRenderElement<GlesRenderer>> {
    let Some(toplevel) = window.toplevel() else {
        return Vec::new();
    };
    PopupManager::popups_for_surface(toplevel.wl_surface())
        .flat_map(|(popup, popup_offset)| {
            let offset = (window.geometry().loc + popup_offset - popup.geometry().loc)
                .to_physical_precise_round(scale);
            render_elements_from_surface_tree(
                renderer,
                popup.wl_surface(),
                render_location + offset,
                scale,
                FULLY_OPAQUE,
                Kind::Unspecified,
            )
        })
        .collect()
}

type StretchedSurfaceElements = (
    Vec<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    Point<i32, Physical>,
    Scale<f64>,
);

fn stretched_surface_elements(
    renderer: &mut GlesRenderer,
    window: &Window,
    surface: &WlSurface,
    frame: Rectangle<i32, Logical>,
    output_origin: Point<i32, Logical>,
    scale: Scale<f64>,
) -> StretchedSurfaceElements {
    let geometry = window.geometry();
    let stretch = Scale {
        x: frame.size.w as f64 / geometry.size.w.max(1) as f64,
        y: frame.size.h as f64 / geometry.size.h.max(1) as f64,
    };
    let origin = Point::<f64, Logical>::from((
        frame.loc.x as f64 - geometry.loc.x as f64 * stretch.x - output_origin.x as f64,
        frame.loc.y as f64 - geometry.loc.y as f64 * stretch.y - output_origin.y as f64,
    ))
    .to_physical(scale)
    .to_i32_round();
    let elements = render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<_>>(
        renderer,
        surface,
        origin,
        scale,
        FULLY_OPAQUE,
        Kind::Unspecified,
    )
    .into_iter()
    .map(|element| RescaleRenderElement::from_element(element, origin, stretch))
    .collect();
    (elements, origin, stretch)
}

fn center_of(rectangle: Rectangle<f64, Physical>) -> Point<f64, Physical> {
    Point::from((
        rectangle.loc.x + rectangle.size.w / 2.0,
        rectangle.loc.y + rectangle.size.h / 2.0,
    ))
}

fn scaled_about_center(
    rectangle: Rectangle<f64, Physical>,
    factor: f64,
) -> Rectangle<f64, Physical> {
    let center = center_of(rectangle);
    Rectangle::new(
        Point::from((
            center.x + (rectangle.loc.x - center.x) * factor,
            center.y + (rectangle.loc.y - center.y) * factor,
        )),
        Size::from((rectangle.size.w * factor, rectangle.size.h * factor)),
    )
}

fn spawning_window_elements(
    window: &Window,
    surface: &WlSurface,
    location_on_output: Point<i32, Logical>,
    appearance: SpawnAppearance,
    renderer: &mut GlesRenderer,
    rounded_corners: Option<&GlesTexProgram>,
    scale: Scale<f64>,
) -> Vec<WorkspaceElement> {
    let geometry = window.geometry();
    let render_location = (location_on_output - geometry.loc).to_physical_precise_round(scale);
    let window_rectangle = Rectangle::new(
        location_on_output.to_f64().to_physical(scale),
        geometry.size.to_f64().to_physical(scale),
    );
    let center = center_of(window_rectangle);
    let scaled_rectangle = scaled_about_center(window_rectangle, appearance.scale);
    let surface_elements = render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<_>>(
        renderer,
        surface,
        render_location,
        scale,
        appearance.alpha,
        Kind::Unspecified,
    );
    surface_elements
        .into_iter()
        .map(|surface_element| {
            let size = texture_size(&surface_element);
            let rounding = rounded_corners.map(|program| Rounding {
                program: program.clone(),
                window_rectangle: scaled_rectangle,
                corner_radius: CORNER_RADIUS * appearance.scale * scale.x,
            });
            let scaled = RescaleRenderElement::from_element(
                surface_element,
                center.to_i32_round(),
                appearance.scale,
            );
            WorkspaceElement::Scaled(RoundedElement::new(scaled, size, rounding))
        })
        .collect()
}

fn closing_pieces(
    closing: &ClosingWindow,
    output_origin: Point<i32, Logical>,
    scale: Scale<f64>,
    rounded_corners: Option<&GlesTexProgram>,
) -> Vec<DesktopElement> {
    let appearance = closing_appearance(closing.started_at.elapsed());
    let window_rectangle = Rectangle::new(
        (closing.location - output_origin)
            .to_f64()
            .to_physical(scale),
        closing.contents.geometry.size.to_f64().to_physical(scale),
    );
    let center = center_of(window_rectangle);
    let scaled_rectangle = scaled_about_center(window_rectangle, appearance.scale);
    let surface_origin = closing.location - closing.contents.geometry.loc - output_origin;
    closing
        .contents
        .pieces
        .iter()
        .map(|piece| {
            let location = (surface_origin + piece.offset).to_f64().to_physical(scale);
            let element = TextureRenderElement::from_texture_render_buffer(
                location,
                &piece.buffer,
                Some(appearance.alpha),
                None,
                Some(piece.size),
                Kind::Unspecified,
            );
            let scaled = RescaleRenderElement::from_element(
                element,
                center.to_i32_round(),
                appearance.scale,
            );
            let rounding = rounded_corners
                .filter(|_| closing.contents.has_rounded_corners)
                .map(|program| Rounding {
                    program: program.clone(),
                    window_rectangle: scaled_rectangle,
                    corner_radius: CORNER_RADIUS * appearance.scale * scale.x,
                });
            DesktopElement::Closing(RoundedElement::new(
                scaled,
                Some(piece.texture_size),
                rounding,
            ))
        })
        .collect()
}

fn closing_window_elements(
    desktop: &Desktop,
    output: &Output,
    rounded_corners: Option<&GlesTexProgram>,
) -> Vec<DesktopElement> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let scale = output_scale(output);
    desktop
        .closing_windows
        .iter()
        .filter(|closing| closing.output == *output)
        .flat_map(|closing| closing_pieces(closing, output_geometry.loc, scale, rounded_corners))
        .collect()
}

fn remember_contents_of_windows_on(
    desktop: &Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) {
    let windows_on_output: Vec<Window> = desktop
        .space
        .elements()
        .filter(|window| desktop.space.outputs_for_element(window).contains(output))
        .cloned()
        .collect();
    for window in &windows_on_output {
        if tiling_mode(window).needs_whole_workspace() {
            forget_window_contents(window);
            continue;
        }
        remember_window_contents(
            renderer,
            window,
            window_has_rounded_corners(desktop, window),
        );
    }
}

fn window_elements(
    desktop: &Desktop,
    windows_front_to_back: Vec<(Window, Point<i32, Logical>)>,
    output: &Output,
    renderer: &mut GlesRenderer,
    rounded_corners: Option<&GlesTexProgram>,
) -> Vec<WorkspaceElement> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let scale = output_scale(output);
    let mut elements = Vec::new();
    for (window, location) in windows_front_to_back {
        let Some(surface) = window.wl_surface() else {
            continue;
        };
        if let Some(frame) = rubber_band_frame(&window) {
            let (rubber_elements, _, _) = stretched_surface_elements(
                renderer,
                &window,
                &surface,
                frame,
                output_geometry.loc,
                scale,
            );
            elements.extend(rubber_elements.into_iter().map(WorkspaceElement::Rubber));
            continue;
        }
        if let Some(appearance) = spawn_appearance(&window) {
            let rounded_corners =
                rounded_corners.filter(|_| window_has_rounded_corners(desktop, &window));
            elements.extend(spawning_window_elements(
                &window,
                &surface,
                location - output_geometry.loc,
                appearance,
                renderer,
                rounded_corners,
                scale,
            ));
            continue;
        }
        if tiling_mode(&window) == TilingMode::Fullscreen
            && let Some((frame, _)) = desktop.fullscreen_fill(&window)
        {
            let (scaled_elements, origin, stretch) = stretched_surface_elements(
                renderer,
                &window,
                &surface,
                frame,
                output_geometry.loc,
                scale,
            );
            let popups = popup_elements(&window, renderer, origin, scale);
            elements.extend(
                popups
                    .into_iter()
                    .map(|element| RescaleRenderElement::from_element(element, origin, stretch))
                    .map(WorkspaceElement::Rubber),
            );
            elements.extend(scaled_elements.into_iter().map(WorkspaceElement::Rubber));
            continue;
        }
        let geometry = window.geometry();
        let render_location =
            (location - geometry.loc - output_geometry.loc).to_physical_precise_round(scale);
        let popups = popup_elements(&window, renderer, render_location, scale);
        elements.extend(popups.into_iter().map(WorkspaceElement::Surface));

        let surface_elements = render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<_>>(
            renderer,
            &surface,
            render_location,
            scale,
            FULLY_OPAQUE,
            Kind::Unspecified,
        );
        let rounded_corners =
            rounded_corners.filter(|_| window_has_rounded_corners(desktop, &window));
        let Some(program) = rounded_corners else {
            elements.extend(surface_elements.into_iter().map(WorkspaceElement::Surface));
            continue;
        };
        let window_rectangle = Rectangle::new(
            (location - output_geometry.loc).to_f64().to_physical(scale),
            geometry.size.to_f64().to_physical(scale),
        );
        elements.extend(surface_elements.into_iter().map(|surface_element| {
            let rounding = Rounding {
                program: program.clone(),
                window_rectangle,
                corner_radius: CORNER_RADIUS * scale.x,
            };
            let size = texture_size(&surface_element);
            WorkspaceElement::Window(RoundedElement::new(surface_element, size, Some(rounding)))
        }));
    }
    elements
}

fn icon_buffer_of(desktop: &mut Desktop, window: &Window) -> Option<MemoryRenderBuffer> {
    let icon_source = crate::overview::icon_source(window)?;
    let application_id = icon_source.cache_key();
    if let crate::overview::IconSource::DrawnByTheApp(buffer) = &icon_source {
        desktop
            .overview_icons
            .entry(application_id.clone())
            .or_insert_with(|| {
                crate::overview::icon_drawn_by_the_app(buffer).map(crate::overview::icon_buffer)
            });
    }
    let wayland_display = desktop.socket_name.clone();
    let id = application_id.clone();
    cached_icon(desktop, application_id, move || {
        crate::overview::load_icon(&id, &wayland_display)
    })
}

fn close_button_buffer(desktop: &mut Desktop) -> Option<MemoryRenderBuffer> {
    let wayland_display = desktop.socket_name.clone();
    cached_icon(desktop, CLOSE_BUTTON_ICON_NAME.to_string(), move || {
        crate::overview::load_icon(CLOSE_BUTTON_ICON_NAME, &wayland_display)
            .and_then(close_button_pixels)
    })
}

fn cached_icon(
    desktop: &mut Desktop,
    cache_key: String,
    load: impl FnOnce() -> Option<crate::overview::IconPixels> + Send + 'static,
) -> Option<MemoryRenderBuffer> {
    if !desktop.overview_icons.contains_key(&cache_key)
        && !desktop.overview_icon_requests.contains_key(&cache_key)
    {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(load());
        });
        desktop
            .overview_icon_requests
            .insert(cache_key.clone(), receiver);
    }
    if let Some(receiver) = desktop.overview_icon_requests.get(&cache_key) {
        match receiver.try_recv() {
            Ok(pixels) => {
                desktop
                    .overview_icons
                    .insert(cache_key.clone(), pixels.map(crate::overview::icon_buffer));
                desktop.overview_icon_requests.remove(&cache_key);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => desktop.redraw_requested = true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                desktop.overview_icons.insert(cache_key.clone(), None);
                desktop.overview_icon_requests.remove(&cache_key);
            }
        }
    }
    desktop.overview_icons.get(&cache_key).cloned().flatten()
}

fn placeholder_elements(
    region: Rectangle<i32, Logical>,
    output_location: Point<i32, Logical>,
    output: &Output,
) -> Vec<DesktopElement> {
    let location = region.loc - output_location;
    let border = DRAG_PREVIEW_BORDER_WIDTH
        .min(region.size.w / 2)
        .min(region.size.h / 2);
    let rectangles = [
        (
            Rectangle::new(location, (region.size.w, border).into()),
            DRAG_PREVIEW_BORDER_COLOR,
        ),
        (
            Rectangle::new(
                (location.x, location.y + region.size.h - border).into(),
                (region.size.w, border).into(),
            ),
            DRAG_PREVIEW_BORDER_COLOR,
        ),
        (
            Rectangle::new(location, (border, region.size.h).into()),
            DRAG_PREVIEW_BORDER_COLOR,
        ),
        (
            Rectangle::new(
                (location.x + region.size.w - border, location.y).into(),
                (border, region.size.h).into(),
            ),
            DRAG_PREVIEW_BORDER_COLOR,
        ),
        (Rectangle::new(location, region.size), DRAG_PREVIEW_COLOR),
    ];
    rectangles
        .into_iter()
        .map(|(rectangle, color)| {
            let buffer = SolidColorBuffer::new(rectangle.size, color);
            DesktopElement::Solid(SolidColorRenderElement::from_buffer(
                &buffer,
                rectangle
                    .loc
                    .to_physical_precise_round(output_scale(output)),
                output_scale(output),
                FULLY_OPAQUE,
                Kind::Unspecified,
            ))
        })
        .collect()
}

fn drop_target_elements(desktop: &Desktop, output: &Output) -> Vec<DesktopElement> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    desktop
        .overview_drop_target_on(output)
        .map(|region| placeholder_elements(region, output_geometry.loc, output))
        .unwrap_or_default()
}

fn window_icon_elements(
    desktop: &mut Desktop,
    windows: &[(Window, Rectangle<i32, Logical>)],
    output: &Output,
    renderer: &mut GlesRenderer,
    fade: f32,
) -> Vec<DesktopElement> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let mut icons = Vec::new();
    for (window, region) in windows {
        let Some(buffer) = icon_buffer_of(desktop, window) else {
            continue;
        };
        if let Ok(icon) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            crate::overview::icon_location(*region, output_geometry.loc, output_scale(output)),
            &buffer,
            Some(fade),
            None,
            None,
            Kind::Unspecified,
        ) {
            icons.push(DesktopElement::Image(icon));
        }
    }
    icons
}

fn overview_window_elements(
    desktop: &mut Desktop,
    windows: Vec<(Window, Rectangle<i32, Logical>)>,
    output: &Output,
    renderer: &mut GlesRenderer,
    rounded: &Option<GlesTexProgram>,
    fade: f32,
) -> Vec<DesktopElement> {
    let icons = window_icon_elements(desktop, &windows, output, renderer, fade);
    let thumbnails = miniature_elements(desktop, windows, output, renderer, rounded.as_ref())
        .into_iter()
        .map(DesktopElement::Miniature);
    icons.into_iter().chain(thumbnails).collect()
}

fn switcher_window_elements(
    desktop: &mut Desktop,
    icon_windows: &[(Window, Rectangle<i32, Logical>)],
    thumb_windows: &[(Window, Rectangle<i32, Logical>)],
    output: &Output,
    renderer: &mut GlesRenderer,
    rounded: &Option<GlesTexProgram>,
    fade: f32,
) -> Vec<DesktopElement> {
    let icons = window_icon_elements(desktop, icon_windows, output, renderer, fade);
    let thumbnails = miniature_elements(
        desktop,
        thumb_windows.to_vec(),
        output,
        renderer,
        rounded.as_ref(),
    )
    .into_iter()
    .map(DesktopElement::Miniature);
    icons.into_iter().chain(thumbnails).collect()
}

fn switcher_selection_elements(
    desktop: &Desktop,
    placements: &[crate::switcher::SwitcherPlacement],
    output: &Output,
) -> Vec<DesktopElement> {
    let Some(selected) = desktop.switcher_selected_window() else {
        return Vec::new();
    };
    let Some(placement) = placements
        .iter()
        .find(|placement| placement.window == selected)
    else {
        return Vec::new();
    };
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let rect = crate::switcher::thumbnail_rect(placement.region, selected.geometry().size);
    let expanded = Rectangle::new(
        (
            rect.loc.x - SWITCHER_BORDER_WIDTH,
            rect.loc.y - SWITCHER_BORDER_WIDTH,
        )
            .into(),
        (
            rect.size.w + 2 * SWITCHER_BORDER_WIDTH,
            rect.size.h + 2 * SWITCHER_BORDER_WIDTH,
        )
            .into(),
    );
    let location = expanded.loc - output_geometry.loc;
    let border = SWITCHER_BORDER_WIDTH
        .min(expanded.size.w / 2)
        .min(expanded.size.h / 2);
    let rectangles = [
        Rectangle::new(location, (expanded.size.w, border).into()),
        Rectangle::new(
            (location.x, location.y + expanded.size.h - border).into(),
            (expanded.size.w, border).into(),
        ),
        Rectangle::new(location, (border, expanded.size.h).into()),
        Rectangle::new(
            (location.x + expanded.size.w - border, location.y).into(),
            (border, expanded.size.h).into(),
        ),
    ];
    rectangles
        .into_iter()
        .map(|rectangle| {
            let buffer = SolidColorBuffer::new(rectangle.size, SWITCHER_SELECTION_COLOR);
            DesktopElement::Solid(SolidColorRenderElement::from_buffer(
                &buffer,
                rectangle
                    .loc
                    .to_physical_precise_round(output_scale(output)),
                output_scale(output),
                FULLY_OPAQUE,
                Kind::Unspecified,
            ))
        })
        .collect()
}

fn keep_workspaces_fit_moving(desktop: &mut Desktop) {
    let Some(fit) = desktop.workspaces_fit.as_ref() else {
        return;
    };
    if !fit.is_finished() {
        desktop.redraw_requested = true;
        return;
    }
    let fitted_back_around_the_active_one = fit.target_progress == 0.0;
    if fitted_back_around_the_active_one {
        desktop.workspaces_fit = None;
    }
}

fn close_button_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Vec<DesktopElement> {
    let Some((_, window_region)) = desktop.window_with_close_button_shown() else {
        return Vec::new();
    };
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let Some(buffer) = close_button_buffer(desktop) else {
        return Vec::new();
    };
    let button = close_button_region(window_region);
    let location = (button.loc - output_geometry.loc)
        .to_f64()
        .to_physical(output_scale(output));
    let whole_image = Rectangle::<f64, Logical>::from_size(
        (
            CLOSE_BUTTON_IMAGE_SIZE as f64,
            CLOSE_BUTTON_IMAGE_SIZE as f64,
        )
            .into(),
    );
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        location,
        &buffer,
        None,
        Some(whole_image),
        Some(button.size),
        Kind::Unspecified,
    )
    .ok()
    .map(DesktopElement::Image)
    .into_iter()
    .collect()
}

fn miniature_icon_elements(
    desktop: &mut Desktop,
    miniatures: &[(Window, Rectangle<i32, Logical>)],
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Vec<MemoryRenderBufferRenderElement<GlesRenderer>> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    miniatures
        .iter()
        .filter_map(|(window, region)| {
            let buffer = icon_buffer_of(desktop, window)?;
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                crate::overview::icon_location(*region, output_geometry.loc, output_scale(output)),
                &buffer,
                Some(FULLY_OPAQUE),
                None,
                None,
                Kind::Unspecified,
            )
            .ok()
        })
        .collect()
}

pub fn lone_window_elements(
    window: &Window,
    renderer: &mut GlesRenderer,
    scale: Scale<f64>,
) -> Vec<WaylandSurfaceRenderElement<GlesRenderer>> {
    let Some(surface) = window.wl_surface() else {
        return Vec::new();
    };
    let render_location =
        (Point::<i32, Logical>::default() - window.geometry().loc).to_physical_precise_round(scale);
    render_elements_from_surface_tree(
        renderer,
        &surface,
        render_location,
        scale,
        FULLY_OPAQUE,
        Kind::Unspecified,
    )
}

fn miniature_elements(
    desktop: &Desktop,
    miniatures_front_to_back: Vec<(Window, Rectangle<i32, Logical>)>,
    output: &Output,
    renderer: &mut GlesRenderer,
    rounded_corners: Option<&GlesTexProgram>,
) -> Vec<RoundedElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let display_scale = output_scale(output);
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
        let physical_location = location.to_physical(display_scale).to_i32_round();
        let Some(surface) = window.wl_surface() else {
            continue;
        };
        let unscaled_elements =
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<_>>(
                renderer,
                &surface,
                physical_location,
                display_scale,
                FULLY_OPAQUE,
                Kind::Unspecified,
            );
        let thumbnail = Rectangle::new(
            Point::<f64, Logical>::from((
                (region.loc.x - output_geometry.loc.x) as f64 + centering_x,
                (region.loc.y - output_geometry.loc.y) as f64 + centering_y,
            ))
            .to_physical(display_scale),
            window_geometry
                .size
                .to_f64()
                .upscale(scale)
                .to_physical(display_scale),
        );
        elements.extend(unscaled_elements.into_iter().map(|element| {
            let rounding = rounded_corners.map(|program| Rounding {
                program: program.clone(),
                window_rectangle: thumbnail,
                corner_radius: CORNER_RADIUS * scale * display_scale.x,
            });
            let size = texture_size(&element);
            let scaled = RescaleRenderElement::from_element(element, physical_location, scale);
            RoundedElement::new(scaled, size, rounding)
        }));
    }
    elements
}

fn layer_elements(
    desktop: &Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
    layers: Vec<(LayerSurface, Rectangle<i32, Logical>)>,
    foreground_program: Option<&GlesTexProgram>,
) -> Vec<DesktopElement> {
    let scale = output_scale(output);
    layers
        .into_iter()
        .flat_map(|(layer, geometry)| {
            let piece_foreground = is_panel_piece(&layer)
                .then(|| style_for_piece(desktop, output, layer.namespace()).foreground);
            layer
                .render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    geometry.loc.to_physical_precise_round(scale),
                    scale,
                    FULLY_OPAQUE,
                )
                .into_iter()
                .map(
                    move |surface| match (piece_foreground, foreground_program) {
                        (Some(foreground), Some(program)) => DesktopElement::Foreground(
                            ForegroundElement::new(surface, program.clone(), foreground.rgb()),
                        ),
                        _ => DesktopElement::Surface(surface),
                    },
                )
                .collect::<Vec<_>>()
        })
        .collect()
}

fn top_layer_is_shown(desktop: &Desktop, output: &Output) -> bool {
    !desktop
        .monitors
        .iter()
        .find(|monitor| monitor.output == *output)
        .is_some_and(|monitor| monitor.active_workspace().is_fullscreen())
}

fn foreground_program(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
) -> Option<GlesTexProgram> {
    desktop
        .foreground_program
        .get_or_insert_with(|| compile_foreground(renderer))
        .clone()
}

fn is_overview_layer(layer: &LayerSurface) -> bool {
    is_dash(layer) || is_app_grid(layer) || is_drag_overlay(layer)
}

fn is_drag_overlay(layer: &LayerSurface) -> bool {
    layer.namespace() == "champ-de-mars-drag-overlay"
}

fn without_the_dash(
    layers: Vec<(LayerSurface, Rectangle<i32, Logical>)>,
) -> Vec<(LayerSurface, Rectangle<i32, Logical>)> {
    layers
        .into_iter()
        .filter(|(layer, _)| !is_overview_layer(layer))
        .collect()
}

fn sliding_layer_elements(
    output: &Output,
    renderer: &mut GlesRenderer,
    is_wanted: fn(&LayerSurface) -> bool,
    progress: f64,
) -> Vec<DesktopElement> {
    let scale = output_scale(output);
    let fade = progress.clamp(0.0, 1.0) as f32;
    if fade <= 0.0 {
        return Vec::new();
    }
    let slide = Point::<f64, Logical>::from((0.0, DASH_SLIDE_DISTANCE * (1.0 - progress)));
    layers_above_windows(output, true)
        .into_iter()
        .filter(|(layer, _)| is_wanted(layer))
        .flat_map(|(layer, geometry)| {
            let location = (geometry.loc.to_f64() + slide)
                .to_physical(scale)
                .to_i32_round();
            layer.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer, location, scale, fade,
            )
        })
        .map(DesktopElement::Surface)
        .collect()
}

fn without_panel_pieces_unless(
    layers: Vec<(LayerSurface, Rectangle<i32, Logical>)>,
    include_panel_pieces: bool,
) -> Vec<(LayerSurface, Rectangle<i32, Logical>)> {
    layers
        .into_iter()
        .filter(|(layer, _)| include_panel_pieces || !is_panel_piece(layer))
        .collect()
}

pub fn clear_color(desktop: &Desktop, output: &Output) -> [f32; 4] {
    match desktop.desktop_is_hidden() {
        true => HIDDEN_DESKTOP_COLOR,
        // A covering fullscreen window hides everything below it, so render it over black:
        // identical pixels when composited, and it lets Smithay assign the window to the
        // primary plane (direct scan-out) without an opaque region from the client.
        false if desktop.fullscreen_window_covers_output(output) => HIDDEN_DESKTOP_COLOR,
        false => BACKGROUND_COLOR,
    }
}

fn lock_screen_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
) -> Vec<DesktopElement> {
    let cursors = match desktop.session_is_locked() {
        true => cursor_elements(desktop, output, renderer),
        false => Vec::new(),
    };
    let lock_surface_elements = desktop
        .lock_surface_on(output)
        .map(|lock_surface| {
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<_>>(
                renderer,
                &lock_surface,
                (0, 0),
                output_scale(output),
                FULLY_OPAQUE,
                Kind::Unspecified,
            )
        })
        .unwrap_or_default();
    cursors
        .into_iter()
        .map(DesktopElement::from)
        .chain(
            lock_surface_elements
                .into_iter()
                .map(DesktopElement::Surface),
        )
        .collect()
}

fn frozen_screen_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
    frozen_image: MemoryRenderBuffer,
) -> Result<Vec<DesktopElement>, GlesError> {
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Ok(Vec::new());
    };
    let cursors = cursor_elements(desktop, output, renderer);
    let picker_layers = layers_above_windows(output, true)
        .into_iter()
        .filter(|(layer, _)| layer.namespace() == crate::screenshot::CAPTURE_PICKER_NAMESPACE)
        .collect();
    let picker = layer_elements(desktop, output, renderer, picker_layers, None);
    let scale = output_scale(output);
    let shapes = overlay_shapes(desktop, output);
    let handle_image = desktop.selection_handle_image();
    let handle_radius = f64::from(SELECTION_HANDLE_DIAMETER) / 2.0;
    let handles = shapes
        .handle_centers
        .iter()
        .map(|center| {
            let corner = Point::<f64, Logical>::from((
                f64::from(center.x) - handle_radius,
                f64::from(center.y) - handle_radius,
            ));
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                corner.to_physical(scale),
                &handle_image,
                None,
                None,
                None,
                Kind::Unspecified,
            )
            .map(DesktopElement::Image)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let solids = shapes.solids.into_iter().map(|(rectangle, color)| {
        let buffer = SolidColorBuffer::new(rectangle.size, color);
        DesktopElement::Solid(SolidColorRenderElement::from_buffer(
            &buffer,
            rectangle.loc.to_physical_precise_round(scale),
            scale,
            FULLY_OPAQUE,
            Kind::Unspecified,
        ))
    });
    let Some(output_size) = desktop.output_size(output) else {
        return Ok(Vec::new());
    };
    let whole_frozen_image =
        Rectangle::<f64, Logical>::from_size((output_size.w as f64, output_size.h as f64).into());
    let image = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        Point::<f64, Physical>::default(),
        &frozen_image,
        None,
        Some(whole_frozen_image),
        Some(output_geometry.size),
        Kind::Unspecified,
    )?;
    Ok(cursors
        .into_iter()
        .map(DesktopElement::from)
        .chain(picker)
        .chain(handles)
        .chain(solids)
        .chain(std::iter::once(DesktopElement::Image(image)))
        .collect())
}

pub fn desktop_elements(
    desktop: &mut Desktop,
    output: &Output,
    renderer: &mut GlesRenderer,
    include_panel_pieces: bool,
) -> Result<Vec<DesktopElement>, DamageError<GlesError>> {
    if desktop.desktop_is_hidden() {
        return Ok(lock_screen_elements(desktop, output, renderer));
    }
    if let Some(frozen_image) = frozen_image_for(desktop, output) {
        return frozen_screen_elements(desktop, output, renderer, frozen_image)
            .map_err(DamageError::Rendering);
    }
    let showing_switcher = desktop.switcher_is_active() && desktop.switcher_on_output(output);
    if desktop.overview_is_open || desktop.overview_transition.is_some() || showing_switcher {
        let use_switcher = showing_switcher && !desktop.overview_is_open;
        let progress = match use_switcher {
            true => desktop.switcher_progress(),
            false => desktop.overview_progress(),
        };
        let fade = progress.clamp(0.0, 1.0) as f32;
        if use_switcher {
            if desktop.switcher_transition_is_finished() {
                if !desktop.switcher_is_open() {
                    desktop.clear_window_switcher();
                    return desktop_elements(desktop, output, renderer, include_panel_pieces);
                }
                desktop.finish_switcher_transition();
            } else {
                desktop.redraw_requested = true;
            }
        } else {
            let transition_is_over = desktop
                .overview_transition
                .as_ref()
                .is_none_or(|transition| transition.is_finished());
            if transition_is_over {
                desktop.overview_transition = None;
                if !desktop.overview_is_open {
                    return desktop_elements(desktop, output, renderer, include_panel_pieces);
                }
            } else {
                desktop.redraw_requested = true;
            }
        }
        if let Some(monitor) = desktop
            .monitors
            .iter_mut()
            .find(|monitor| monitor.output == *output)
        {
            if monitor
                .workspace_slide
                .as_ref()
                .is_some_and(|slide| !slide.is_finished())
            {
                desktop.redraw_requested = true;
            } else {
                monitor.workspace_slide = None;
            }
        }
        let cursor = cursor_elements(desktop, output, renderer);
        let rounded = rounded_corners_program(desktop, renderer);
        let overview_windows = match use_switcher {
            true => Vec::new(),
            false => crate::overview::animated_window_regions(desktop, output, progress),
        };
        let Some(output_geometry) = desktop.space.output_geometry(output) else {
            return Ok(Vec::new());
        };
        let (window_elements, selection_elements, close_button, drop_target) = if use_switcher {
            let placements =
                crate::switcher::animated_switcher_placements(desktop, output, progress);
            let thumb_windows: Vec<(Window, Rectangle<i32, Logical>)> = placements
                .iter()
                .map(|placement| (placement.window.clone(), placement.region))
                .collect();
            let icon_windows: Vec<(Window, Rectangle<i32, Logical>)> = placements
                .iter()
                .filter(|placement| placement.show_icon)
                .map(|placement| (placement.window.clone(), placement.region))
                .collect();
            let selection = switcher_selection_elements(desktop, &placements, output);
            let elements = switcher_window_elements(
                desktop,
                &icon_windows,
                &thumb_windows,
                output,
                renderer,
                &rounded,
                fade,
            );
            (elements, selection, Vec::new(), Vec::new())
        } else {
            let (dragged_window, other_windows): (Vec<_>, Vec<_>) = overview_windows
                .into_iter()
                .partition(|(window, _)| desktop.dragged_overview_window_region(window).is_some());
            let dragged_window_and_icon =
                overview_window_elements(desktop, dragged_window, output, renderer, &rounded, fade);
            let other_windows_and_icons =
                overview_window_elements(desktop, other_windows, output, renderer, &rounded, fade);
            let elements = dragged_window_and_icon
                .into_iter()
                .chain(other_windows_and_icons)
                .collect();
            keep_workspaces_fit_moving(desktop);
            (
                elements,
                Vec::new(),
                close_button_elements(desktop, output, renderer),
                drop_target_elements(desktop, output),
            )
        };
        let wallpaper =
            wallpaper_elements(desktop, output, renderer).map_err(DamageError::Rendering)?;
        let dim_color = OVERVIEW_DIM_COLOR.map(|component| component * fade);
        let dim_buffer = SolidColorBuffer::new(output_geometry.size, dim_color);
        let dim = SolidColorRenderElement::from_buffer(
            &dim_buffer,
            (0, 0),
            output_scale(output),
            FULLY_OPAQUE,
            Kind::Unspecified,
        );
        let foreground = foreground_program(desktop, renderer);
        let layers = without_the_dash(without_panel_pieces_unless(
            layers_above_windows(output, true),
            include_panel_pieces,
        ));
        let dash = match use_switcher {
            true => Vec::new(),
            false => sliding_layer_elements(output, renderer, is_dash, progress),
        };
        let app_grid_layer_progress = match desktop.app_grid_is_open {
            true => progress.clamp(0.0, 1.0),
            false => desktop.app_grid_progress() * progress.clamp(0.0, 1.0),
        };
        let app_grid = match use_switcher {
            true => Vec::new(),
            false => sliding_layer_elements(output, renderer, is_app_grid, app_grid_layer_progress),
        };
        let drag_overlay = match use_switcher {
            true => Vec::new(),
            false => sliding_layer_elements(output, renderer, is_drag_overlay, 1.0),
        };
        desktop.finish_app_grid_transition();
        let top_layers = layer_elements(desktop, output, renderer, layers, foreground.as_ref());
        return Ok(cursor
            .into_iter()
            .map(DesktopElement::from)
            .chain(drag_overlay)
            .chain(app_grid)
            .chain(dash)
            .chain(top_layers)
            .chain(selection_elements)
            .chain(close_button)
            .chain(window_elements)
            .chain(drop_target)
            .chain(std::iter::once(DesktopElement::Solid(dim)))
            .chain(wallpaper.into_iter().map(DesktopElement::from))
            .collect());
    }
    remember_contents_of_windows_on(desktop, output, renderer);
    let cursor_elements = cursor_elements(desktop, output, renderer);
    let foreground = foreground_program(desktop, renderer);
    let fullscreen_covers_output = desktop.fullscreen_window_covers_output(output);
    let layers_above_list = without_the_dash(without_panel_pieces_unless(
        layers_above_windows(output, top_layer_is_shown(desktop, output)),
        include_panel_pieces,
    ));
    let layers_above = layer_elements(
        desktop,
        output,
        renderer,
        layers_above_list,
        foreground.as_ref(),
    );
    let layers_below_list =
        without_panel_pieces_unless(layers_below_windows(output), include_panel_pieces);
    let layers_below = match fullscreen_covers_output {
        true => Vec::new(),
        false => layer_elements(
            desktop,
            output,
            renderer,
            layers_below_list,
            foreground.as_ref(),
        ),
    };
    let rounded_corners = rounded_corners_program(desktop, renderer);
    desktop
        .closing_windows
        .retain(|closing| !closing.is_finished());
    if !desktop.closing_windows.is_empty() {
        desktop.redraw_requested = true;
    }
    let closing_elements = closing_window_elements(desktop, output, rounded_corners.as_ref());
    let Some(output_geometry) = desktop.space.output_geometry(output) else {
        return Ok(Vec::new());
    };
    let monitor = desktop
        .monitors
        .iter()
        .find(|monitor| monitor.output == *output);
    let slide = monitor.and_then(|monitor| monitor.workspace_slide.as_ref());
    let eased = slide.map_or(1.0, WorkspaceSlide::progress);
    let slide_is_finished = slide.is_none_or(WorkspaceSlide::is_finished);
    let direction = slide.map_or(0, |slide| slide.direction);
    let physical_width = output_geometry.size.w as f64 * output_scale(output).x;
    let incoming_offset = (direction as f64 * physical_width * (1.0 - eased)).round() as i32;
    let outgoing_offset = (-direction as f64 * physical_width * eased).round() as i32;
    let gliding_animations: Vec<&WindowSwapAnimation> = desktop
        .monitors
        .iter()
        .filter_map(|monitor| monitor.window_swap_animation.as_ref())
        .filter(|animation| !animation.is_finished())
        .collect();
    let current_windows: Vec<_> = desktop
        .space
        .elements()
        .rev()
        .filter(|window| {
            desktop.space.outputs_for_element(window).contains(output)
                || gliding_animations.iter().any(|animation| {
                    animation
                        .cross_monitor_start(window)
                        .is_some_and(|start| output_geometry.to_f64().contains(start.to_f64()))
                })
        })
        .filter_map(|window| {
            desktop.space.element_location(window).map(|location| {
                let gliding = gliding_animations
                    .iter()
                    .find_map(|animation| animation.cross_monitor_position(window, location));
                let location = gliding.unwrap_or_else(|| {
                    monitor
                        .and_then(|monitor| monitor.window_swap_animation.as_ref())
                        .filter(|_| desktop.dragged_window.as_ref() != Some(window))
                        .map_or(location, |animation| animation.position(window, location))
                });
                let location = monitor
                    .and_then(|monitor| monitor.drag_preview.as_ref())
                    .filter(|preview| preview.dragged_window != *window)
                    .map_or(location, |preview| preview.position(window, location));
                (window.clone(), location)
            })
        })
        .collect();
    let drag_preview = monitor.and_then(|monitor| monitor.drag_preview.as_ref());
    let drag_animation_active =
        drag_preview.is_some_and(|preview| !preview.animation.is_finished());
    let preview_elements = drag_preview
        .map(|preview| placeholder_elements(preview.placeholder, output_geometry.loc, output))
        .unwrap_or_default();
    let window_is_animating = monitor
        .into_iter()
        .flat_map(|monitor| monitor.active_workspace().windows_bottom_to_top.iter())
        .any(|window| rubber_band_is_moving(window) || spawn_animation_is_running(window));
    let swap_animation_active = monitor
        .and_then(|monitor| monitor.window_swap_animation.as_ref())
        .is_some_and(|animation| !animation.is_finished());
    let current_miniatures: Vec<(Window, Rectangle<i32, Logical>)> = monitor
        .into_iter()
        .flat_map(|monitor| {
            monitor
                .active_workspace()
                .windows_bottom_to_top
                .iter()
                .rev()
        })
        .filter_map(|window| {
            let mut region = miniature_region(window)?;
            region.loc = monitor
                .and_then(|monitor| monitor.window_swap_animation.as_ref())
                .map_or(region.loc, |animation| {
                    animation.position(window, region.loc)
                });
            region.loc = monitor
                .and_then(|monitor| monitor.drag_preview.as_ref())
                .map_or(region.loc, |preview| preview.position(window, region.loc));
            Some((window.clone(), region))
        })
        .collect();
    let miniatures_to_put_icons_on = current_miniatures.clone();
    let mut incoming = window_elements(
        desktop,
        current_windows,
        output,
        renderer,
        rounded_corners.as_ref(),
    );
    incoming.extend(
        miniature_elements(
            desktop,
            current_miniatures,
            output,
            renderer,
            rounded_corners.as_ref(),
        )
        .into_iter()
        .map(WorkspaceElement::Scaled),
    );
    let scale = output_scale(output);
    let crop = Rectangle::from_size(
        output_geometry
            .size
            .to_f64()
            .to_physical(scale)
            .to_i32_round(),
    );
    let wrap = |element, offset| {
        let relocated =
            RelocateRenderElement::from_element(element, (offset, 0), Relocate::Relative);
        CropRenderElement::from_element(relocated, scale, crop).map(DesktopElement::Workspace)
    };
    let mut workspace_elements: Vec<_> = incoming
        .into_iter()
        .filter_map(|element| wrap(element, incoming_offset))
        .collect();
    if let Some(slide) = slide.filter(|_| !slide_is_finished) {
        let outgoing_windows = slide
            .outgoing_windows
            .iter()
            .rev()
            .filter_map(|outgoing| Some((outgoing.window.clone(), outgoing.location?)))
            .collect();
        let outgoing_miniatures = slide
            .outgoing_windows
            .iter()
            .rev()
            .filter_map(|outgoing| Some((outgoing.window.clone(), outgoing.miniature_region?)))
            .collect();
        let mut outgoing = window_elements(
            desktop,
            outgoing_windows,
            output,
            renderer,
            rounded_corners.as_ref(),
        );
        outgoing.extend(
            miniature_elements(
                desktop,
                outgoing_miniatures,
                output,
                renderer,
                rounded_corners.as_ref(),
            )
            .into_iter()
            .map(WorkspaceElement::Scaled),
        );
        workspace_elements.extend(
            outgoing
                .into_iter()
                .filter_map(|element| wrap(element, outgoing_offset)),
        );
        desktop.redraw_requested = true;
    }
    let icons_in_front =
        miniature_icon_elements(desktop, &miniatures_to_put_icons_on, output, renderer)
            .into_iter()
            .filter_map(|icon| wrap(WorkspaceElement::Icon(icon), incoming_offset));
    workspace_elements.splice(0..0, icons_in_front);
    if swap_animation_active || drag_animation_active || window_is_animating {
        desktop.redraw_requested = true;
    }
    if (slide_is_finished || !swap_animation_active)
        && let Some(monitor) = desktop
            .monitors
            .iter_mut()
            .find(|monitor| monitor.output == *output)
    {
        if slide_is_finished {
            monitor.workspace_slide = None;
        }
        if !swap_animation_active {
            monitor.window_swap_animation = None;
        }
    }
    let wallpaper = match fullscreen_covers_output {
        true => Vec::new(),
        false => wallpaper_elements(desktop, output, renderer).map_err(DamageError::Rendering)?,
    };

    Ok(selection_element(desktop, output)
        .map(DesktopElement::Solid)
        .into_iter()
        .chain(cursor_elements.into_iter().map(DesktopElement::from))
        .chain(layers_above)
        .chain(maximized_bar_element(desktop, output).map(DesktopElement::Solid))
        .chain(closing_elements)
        .chain(workspace_elements)
        .chain(preview_elements)
        .chain(layers_below)
        .chain(wallpaper.into_iter().map(DesktopElement::from))
        .collect())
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

    let mut cursors = Vec::new();
    let mut everything_else = Vec::new();
    for output in &outputs {
        let Some(output_geometry) = desktop.space.output_geometry(output) else {
            continue;
        };
        let scale = output_scale(output);
        let output_origin = output_geometry
            .loc
            .to_f64()
            .to_physical(scale)
            .to_i32_round();
        let output_bounds = Rectangle::from_size(
            output_geometry
                .size
                .to_f64()
                .to_physical(scale)
                .to_i32_round(),
        );
        let monitor_elements = desktop_elements(desktop, output, renderer, true)?;
        for element in monitor_elements {
            let is_cursor = matches!(element, DesktopElement::Cursor(_));
            let Some(cropped) = CropRenderElement::from_element(element, scale, output_bounds)
            else {
                continue;
            };
            let relocated =
                RelocateRenderElement::from_element(cropped, output_origin, Relocate::Relative);
            match is_cursor {
                true => cursors.push(relocated),
                false => everything_else.push(relocated),
            }
        }
    }
    let mut elements_front_to_back = cursors;
    elements_front_to_back.append(&mut everything_else);
    damage_tracker.render_output(
        renderer,
        framebuffer,
        buffer_age,
        &elements_front_to_back,
        base_clear_color(desktop),
    )
}

fn base_clear_color(desktop: &Desktop) -> [f32; 4] {
    match desktop.desktop_is_hidden() {
        true => HIDDEN_DESKTOP_COLOR,
        false => BACKGROUND_COLOR,
    }
}

fn send_frame_callbacks_to_lock_surface(desktop: &Desktop, output: &Output) {
    let Some(lock_surface) = desktop.lock_surface_on(output) else {
        return;
    };
    send_frames_surface_tree(
        &lock_surface,
        output,
        desktop.start_time.elapsed(),
        Some(NO_FRAME_CALLBACK_THROTTLE),
        |_, _| Some(output.clone()),
    );
}

pub fn send_frame_callbacks(desktop: &Desktop, output: &Output) {
    if desktop.desktop_is_hidden() {
        send_frame_callbacks_to_lock_surface(desktop, output);
        return;
    }
    let elapsed = desktop.start_time.elapsed();
    let visible_windows = desktop
        .monitors
        .iter()
        .filter(|monitor| monitor.output == *output)
        .flat_map(|monitor| &monitor.active_workspace().windows_bottom_to_top);
    for window in visible_windows {
        window.send_frame(output, elapsed, Some(NO_FRAME_CALLBACK_THROTTLE), |_, _| {
            Some(output.clone())
        });
    }
    for layer in layer_map_for_output(output).layers() {
        layer.send_frame(output, elapsed, Some(NO_FRAME_CALLBACK_THROTTLE), |_, _| {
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
