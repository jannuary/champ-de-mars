use std::{cell::RefCell, time::Instant};

use smithay::{
    backend::renderer::{
        Texture,
        element::{
            Element, Kind,
            surface::{
                WaylandSurfaceRenderElement, WaylandSurfaceTexture,
                render_elements_from_surface_tree,
            },
            texture::TextureRenderBuffer,
        },
        gles::{GlesRenderer, GlesTexture},
        utils::{CommitCounter, RendererSurfaceStateUserData, SurfaceView},
    },
    desktop::Window,
    output::Output,
    reexports::wayland_server::Resource,
    utils::{Buffer, Logical, Point, Rectangle, Scale, Size},
    wayland::{
        compositor::{TraversalAction, with_surface_tree_downward},
        seat::WaylandFocus,
    },
};

use crate::{state::Desktop, tiling::CLOSING_ANIMATION_DURATION};

const CAPTURE_SCALE: f64 = 1.0;
const LOGICAL_BUFFER_SCALE: i32 = 1;
const FULLY_OPAQUE: f32 = 1.0;

pub struct ContentPiece {
    pub buffer: TextureRenderBuffer<GlesTexture>,
    pub texture_size: Size<f64, Buffer>,
    pub offset: Point<i32, Logical>,
    pub size: Size<i32, Logical>,
}

type SurfaceSignature = (
    u32,
    CommitCounter,
    Option<Size<i32, Logical>>,
    Option<SurfaceView>,
);

pub struct WindowContents {
    pub pieces: Vec<ContentPiece>,
    pub geometry: Rectangle<i32, Logical>,
    pub has_rounded_corners: bool,
    signature: Vec<SurfaceSignature>,
}

pub struct ClosingWindow {
    pub contents: WindowContents,
    pub output: Output,
    pub location: Point<i32, Logical>,
    pub started_at: Instant,
}

impl ClosingWindow {
    pub fn is_finished(&self) -> bool {
        self.started_at.elapsed() >= CLOSING_ANIMATION_DURATION
    }
}

fn contents_cell(window: &Window) -> &RefCell<Option<WindowContents>> {
    window.user_data().get_or_insert(|| RefCell::new(None))
}

pub fn forget_window_contents(window: &Window) {
    *contents_cell(window).borrow_mut() = None;
}

fn contents_signature(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) -> Vec<SurfaceSignature> {
    let mut signature = Vec::new();
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |surface, states, _| {
            let entry = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|data| data.lock().ok())
                .map(|state| {
                    (
                        surface.id().protocol_id(),
                        state.current_commit(),
                        state.buffer_size(),
                        state.view(),
                    )
                });
            if let Some(entry) = entry {
                signature.push(entry);
            }
        },
        |_, _, _| true,
    );
    signature
}

fn content_piece(
    renderer: &GlesRenderer,
    element: &WaylandSurfaceRenderElement<GlesRenderer>,
) -> Option<ContentPiece> {
    let WaylandSurfaceTexture::Texture(texture) = element.texture() else {
        return None;
    };
    let logical_geometry = element.geometry(Scale::from(CAPTURE_SCALE));
    Some(ContentPiece {
        buffer: TextureRenderBuffer::from_texture(
            renderer,
            texture.clone(),
            LOGICAL_BUFFER_SCALE,
            element.transform(),
            None,
        ),
        texture_size: Size::from((texture.width() as f64, texture.height() as f64)),
        offset: Point::from((logical_geometry.loc.x, logical_geometry.loc.y)),
        size: Size::from((logical_geometry.size.w, logical_geometry.size.h)),
    })
}

pub fn remember_window_contents(
    renderer: &mut GlesRenderer,
    window: &Window,
    has_rounded_corners: bool,
) {
    let Some(surface) = window.wl_surface() else {
        return;
    };
    let signature = contents_signature(&surface);
    let geometry = window.geometry();
    {
        let remembered = contents_cell(window).borrow();
        if remembered.as_ref().is_some_and(|contents| {
            contents.signature == signature
                && contents.geometry == geometry
                && contents.has_rounded_corners == has_rounded_corners
        }) {
            return;
        }
    }
    let elements = render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        &surface,
        (0, 0),
        Scale::from(CAPTURE_SCALE),
        FULLY_OPAQUE,
        Kind::Unspecified,
    );
    let pieces = elements
        .iter()
        .filter_map(|element| content_piece(renderer, element))
        .collect();
    *contents_cell(window).borrow_mut() = Some(WindowContents {
        pieces,
        geometry,
        has_rounded_corners,
        signature,
    });
}

impl Desktop {
    pub fn start_closing_animation(&mut self, window: &Window) {
        let Some(location) = self.space.element_location(window) else {
            return;
        };
        let Some(output) = self.space.outputs_for_element(window).into_iter().next() else {
            return;
        };
        let Some(contents) = contents_cell(window).borrow_mut().take() else {
            return;
        };
        self.closing_windows.push(ClosingWindow {
            contents,
            output,
            location,
            started_at: Instant::now(),
        });
        self.redraw_requested = true;
    }
}
