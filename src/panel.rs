use smithay::{
    backend::renderer::element::{
        Kind,
        solid::{SolidColorBuffer, SolidColorRenderElement},
    },
    output::Output,
    utils::{Logical, Rectangle, Scale},
};

use crate::{render::OUTPUT_SCALE, state::Desktop, tiling::TilingMode, tiling::tiling_mode};

pub const PANEL_BAR_HEIGHT: i32 = 32;
const MAXIMIZED_BAR_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const FULLY_OPAQUE: f32 = 1.0;

pub fn below_panel_bar(area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        (area.loc.x, area.loc.y + PANEL_BAR_HEIGHT).into(),
        (area.size.w, area.size.h - PANEL_BAR_HEIGHT).into(),
    )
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

pub fn maximized_bar_element(
    desktop: &Desktop,
    output: &Output,
) -> Option<SolidColorRenderElement> {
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
