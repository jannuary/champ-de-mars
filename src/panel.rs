use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::{
        element::{
            Kind,
            solid::{SolidColorBuffer, SolidColorRenderElement},
        },
        gles::GlesRenderer,
    },
    desktop::{LayerSurface, layer_map_for_output},
    output::Output,
    utils::{Logical, Physical, Rectangle, Scale},
};

use crate::{
    render::OUTPUT_SCALE,
    screencopy::render_output_region,
    state::Desktop,
    tiling::{TilingMode, tiling_mode},
};

pub const PANEL_BAR_HEIGHT: i32 = 32;
const MAXIMIZED_BAR_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const SCRIM_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.35];
const PANEL_PIECE_NAMESPACE_PREFIX: &str = "champ-de-mars-panel";
const PANEL_SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
const NOISY_BACKDROP_DEVIATION: f64 = 0.12;
const LIGHT_BACKDROP_LUMINANCE: f64 = 0.6;
const RED_LUMINANCE_WEIGHT: f64 = 0.2126;
const GREEN_LUMINANCE_WEIGHT: f64 = 0.7152;
const BLUE_LUMINANCE_WEIGHT: f64 = 0.0722;
const CHANNEL_MAXIMUM: f64 = 255.0;
const BYTES_PER_PIXEL: usize = 4;
const FULLY_OPAQUE: f32 = 1.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Foreground {
    White,
    Black,
}

impl Foreground {
    pub fn rgb(self) -> [f32; 3] {
        match self {
            Self::White => [1.0; 3],
            Self::Black => [0.0; 3],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PanelStyle {
    pub foreground: Foreground,
    pub scrim: bool,
}

impl Default for PanelStyle {
    fn default() -> Self {
        Self {
            foreground: Foreground::White,
            scrim: false,
        }
    }
}

pub fn below_panel_bar(area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        (area.loc.x, area.loc.y + PANEL_BAR_HEIGHT).into(),
        (area.size.w, area.size.h - PANEL_BAR_HEIGHT).into(),
    )
}

pub fn is_panel_piece(layer: &LayerSurface) -> bool {
    layer.namespace().starts_with(PANEL_PIECE_NAMESPACE_PREFIX)
}

impl Desktop {
    fn shows_maximized_window(&self, output: &Output) -> bool {
        self.monitors
            .iter()
            .find(|monitor| monitor.output == *output)
            .is_some_and(|monitor| {
                monitor
                    .active_workspace()
                    .windows_bottom_to_top
                    .iter()
                    .any(|window| tiling_mode(window) == TilingMode::Maximized)
            })
    }
}

pub fn style_for_piece(desktop: &Desktop, output: &Output, namespace: &str) -> PanelStyle {
    if desktop.shows_maximized_window(output) {
        return PanelStyle::default();
    }
    desktop
        .panel_styles
        .get(namespace)
        .copied()
        .unwrap_or_default()
}

pub fn panel_pieces_on(output: &Output) -> Vec<(LayerSurface, Rectangle<i32, Logical>)> {
    let layer_map = layer_map_for_output(output);
    layer_map
        .layers()
        .filter(|layer| is_panel_piece(layer))
        .filter_map(|layer| Some((layer.clone(), layer_map.layer_geometry(layer)?)))
        .collect()
}

pub fn panel_scrim_elements(desktop: &Desktop, output: &Output) -> Vec<SolidColorRenderElement> {
    panel_pieces_on(output)
        .into_iter()
        .filter(|(layer, _)| style_for_piece(desktop, output, layer.namespace()).scrim)
        .map(|(_, geometry)| {
            let buffer = SolidColorBuffer::new((geometry.size.w, geometry.size.h), SCRIM_COLOR);
            SolidColorRenderElement::from_buffer(
                &buffer,
                (geometry.loc.x, geometry.loc.y),
                Scale::from(OUTPUT_SCALE),
                FULLY_OPAQUE,
                Kind::Unspecified,
            )
        })
        .collect()
}

pub fn maximized_bar_element(desktop: &Desktop, output: &Output) -> Option<SolidColorRenderElement> {
    if !desktop.shows_maximized_window(output) {
        return None;
    }
    let output_geometry = desktop.space.output_geometry(output)?;
    let buffer = SolidColorBuffer::new(
        (output_geometry.size.w, PANEL_BAR_HEIGHT),
        MAXIMIZED_BAR_COLOR,
    );
    Some(SolidColorRenderElement::from_buffer(
        &buffer,
        (0, 0),
        Scale::from(OUTPUT_SCALE),
        FULLY_OPAQUE,
        Kind::Unspecified,
    ))
}

fn luminance_of(pixel: &[u8]) -> f64 {
    let blue = pixel[0] as f64;
    let green = pixel[1] as f64;
    let red = pixel[2] as f64;
    (RED_LUMINANCE_WEIGHT * red + GREEN_LUMINANCE_WEIGHT * green + BLUE_LUMINANCE_WEIGHT * blue)
        / CHANNEL_MAXIMUM
}

fn style_for_backdrop(
    bgra_pixels: &[u8],
    output_width: i32,
    region: Rectangle<i32, Physical>,
) -> PanelStyle {
    let mut count = 0.0_f64;
    let mut sum = 0.0_f64;
    let mut sum_of_squares = 0.0_f64;
    for row in region.loc.y..region.loc.y + region.size.h {
        for column in region.loc.x..region.loc.x + region.size.w {
            let offset =
                (row as usize * output_width as usize + column as usize) * BYTES_PER_PIXEL;
            let luminance = luminance_of(&bgra_pixels[offset..offset + BYTES_PER_PIXEL]);
            count += 1.0;
            sum += luminance;
            sum_of_squares += luminance * luminance;
        }
    }
    if count == 0.0 {
        return PanelStyle::default();
    }
    let mean = sum / count;
    let deviation = (sum_of_squares / count - mean * mean).max(0.0).sqrt();
    PanelStyle {
        foreground: match mean > LIGHT_BACKDROP_LUMINANCE {
            true => Foreground::Black,
            false => Foreground::White,
        },
        scrim: deviation > NOISY_BACKDROP_DEVIATION,
    }
}

pub fn refresh_panel_styles(desktop: &mut Desktop, renderer: &mut GlesRenderer) {
    let now = Instant::now();
    if desktop
        .last_panel_sample
        .is_some_and(|last_sample| now.duration_since(last_sample) < PANEL_SAMPLE_INTERVAL)
    {
        return;
    }
    desktop.last_panel_sample = Some(now);

    let outputs: Vec<Output> = desktop
        .monitors
        .iter()
        .map(|monitor| monitor.output.clone())
        .collect();
    for output in outputs {
        let pieces = panel_pieces_on(&output);
        if pieces.is_empty() {
            continue;
        }
        let Some(output_size) = desktop.output_size(&output) else {
            continue;
        };
        let backdrop = render_output_region(
            desktop,
            renderer,
            &output,
            Rectangle::from_size(output_size),
            false,
            false,
        );
        let backdrop = match backdrop {
            Ok(backdrop) => backdrop,
            Err(render_error) => {
                tracing::warn!("failed to sample the panel backdrop: {render_error}");
                continue;
            }
        };
        for (layer, geometry) in pieces {
            let region = Rectangle::new(
                (geometry.loc.x, geometry.loc.y).into(),
                (geometry.size.w, geometry.size.h).into(),
            );
            let style = style_for_backdrop(&backdrop, output_size.w, region);
            desktop
                .panel_styles
                .insert(layer.namespace().to_string(), style);
        }
    }
}
