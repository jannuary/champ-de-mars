use smithay::{
    desktop::Window,
    input::pointer::CursorIcon,
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{
    overview::{
        IconPixels, OverviewTransition, shown_in_slot, window_regions, workspace_at,
        workspace_regions,
    },
    state::Desktop,
    windows::close_window,
};

const DISTANCE_THAT_STARTS_A_DRAG: f64 = 8.0;
const WORKSPACES_FITTED: f64 = 1.0;
const WORKSPACES_AROUND_THE_ACTIVE_ONE: f64 = 0.0;
pub const CLOSE_BUTTON_DIAMETER: i32 = 28;
const CLOSE_BUTTON_INSET_FROM_THE_CORNER: i32 = 4;
pub const CLOSE_BUTTON_ICON_NAME: &str = "window-close-symbolic";
pub const CLOSE_BUTTON_IMAGE_SIZE: u32 = 56;
const CLOSE_BUTTON_SYMBOL_SIZE: u32 = 32;
const CLOSE_BUTTON_BACKGROUND: [f32; 3] = [0x24 as f32, 0x24 as f32, 0x24 as f32];
const WHITE: f32 = 255.0;
const HALF_A_PIXEL: f32 = 0.5;

pub struct OverviewWindowPress {
    window: Window,
    pressed_at: Point<f64, Logical>,
    grab_offset: Point<f64, Logical>,
    size: Size<i32, Logical>,
    is_dragging: bool,
}

fn window_region_at(
    desktop: &Desktop,
    location: Point<f64, Logical>,
) -> Option<(Window, Rectangle<i32, Logical>)> {
    let output = desktop.space.output_under(location).next()?;
    window_regions(desktop, output)
        .into_iter()
        .find(|(_, region)| region.to_f64().contains(location))
}

fn close_button_center(region: Rectangle<i32, Logical>) -> Point<f64, Logical> {
    Point::from((
        (region.loc.x + region.size.w - CLOSE_BUTTON_INSET_FROM_THE_CORNER) as f64,
        (region.loc.y + CLOSE_BUTTON_INSET_FROM_THE_CORNER) as f64,
    ))
}

fn is_on_close_button(region: Rectangle<i32, Logical>, location: Point<f64, Logical>) -> bool {
    let from_center = location - close_button_center(region);
    from_center.x.hypot(from_center.y) <= CLOSE_BUTTON_DIAMETER as f64 / 2.0
}

pub fn close_button_region(window_region: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let center: Point<i32, Logical> = close_button_center(window_region).to_i32_round();
    let radius = CLOSE_BUTTON_DIAMETER / 2;
    Rectangle::new(
        (center.x - radius, center.y - radius).into(),
        (CLOSE_BUTTON_DIAMETER, CLOSE_BUTTON_DIAMETER).into(),
    )
}

pub fn close_button_pixels(icon: IconPixels) -> Option<IconPixels> {
    let (bytes, width, height) = icon;
    let symbol = image::RgbaImage::from_raw(width as u32, height as u32, bytes)?;
    let symbol = image::imageops::resize(
        &symbol,
        CLOSE_BUTTON_SYMBOL_SIZE,
        CLOSE_BUTTON_SYMBOL_SIZE,
        image::imageops::FilterType::Triangle,
    );
    let symbol_inset = (CLOSE_BUTTON_IMAGE_SIZE - CLOSE_BUTTON_SYMBOL_SIZE) / 2;
    let radius = CLOSE_BUTTON_IMAGE_SIZE as f32 / 2.0;
    let mut button = image::RgbaImage::new(CLOSE_BUTTON_IMAGE_SIZE, CLOSE_BUTTON_IMAGE_SIZE);
    for (x, y, pixel) in button.enumerate_pixels_mut() {
        let from_center_x = x as f32 + HALF_A_PIXEL - radius;
        let from_center_y = y as f32 + HALF_A_PIXEL - radius;
        let circle_coverage =
            (radius - from_center_x.hypot(from_center_y) + HALF_A_PIXEL).clamp(0.0, 1.0);
        let symbol_coverage = symbol
            .get_pixel_checked(x.wrapping_sub(symbol_inset), y.wrapping_sub(symbol_inset))
            .map_or(0.0, |symbol_pixel| symbol_pixel[3] as f32 / WHITE);
        let channel = |background: f32| {
            let color = background + (WHITE - background) * symbol_coverage;
            (color * circle_coverage).round() as u8
        };
        *pixel = image::Rgba([
            channel(CLOSE_BUTTON_BACKGROUND[0]),
            channel(CLOSE_BUTTON_BACKGROUND[1]),
            channel(CLOSE_BUTTON_BACKGROUND[2]),
            (WHITE * circle_coverage).round() as u8,
        ]);
    }
    Some((
        button.into_raw(),
        CLOSE_BUTTON_IMAGE_SIZE as i32,
        CLOSE_BUTTON_IMAGE_SIZE as i32,
    ))
}

impl Desktop {
    pub fn workspaces_fit_amount(&self) -> f64 {
        self.workspaces_fit.as_ref().map_or(
            WORKSPACES_AROUND_THE_ACTIVE_ONE,
            OverviewTransition::progress,
        )
    }

    fn fit_workspaces(&mut self, target: f64) {
        let current = self.workspaces_fit_amount();
        self.workspaces_fit = Some(OverviewTransition::towards(current, target));
        self.redraw_requested = true;
    }

    pub fn forget_overview_window_press(&mut self) {
        if self.overview_window_press.take().is_some() {
            self.grab_cursor_icon = None;
        }
        self.workspaces_fit = None;
    }

    pub fn dragged_overview_window_region(
        &self,
        window: &Window,
    ) -> Option<Rectangle<i32, Logical>> {
        let press = self
            .overview_window_press
            .as_ref()
            .filter(|press| press.is_dragging && press.window == *window)?;
        let pointer = self.seat.get_pointer()?.current_location();
        let location: Point<i32, Logical> = (pointer - press.grab_offset).to_i32_round();
        Some(Rectangle::new(location, press.size))
    }

    pub fn window_with_close_button_shown(&self) -> Option<(Window, Rectangle<i32, Logical>)> {
        let overview_is_settled = self.overview_is_open
            && self.overview_transition.is_none()
            && !self.app_grid_is_open
            && self.app_grid_transition.is_none();
        if !overview_is_settled || self.overview_window_press.is_some() {
            return None;
        }
        let pointer = self.seat.get_pointer()?.current_location();
        let output = self.space.output_under(pointer).next()?;
        window_regions(self, output)
            .into_iter()
            .find(|(_, region)| {
                region.to_f64().contains(pointer) || is_on_close_button(*region, pointer)
            })
    }

    pub fn press_in_overview(&mut self, location: Point<f64, Logical>) {
        if self.app_grid_is_open {
            self.set_app_grid_open(false);
            return;
        }
        if let Some((window, region)) = self.window_with_close_button_shown()
            && is_on_close_button(region, location)
        {
            close_window(&window);
            return;
        }
        if let Some((window, region)) = window_region_at(self, location) {
            self.overview_window_press = Some(OverviewWindowPress {
                window,
                pressed_at: location,
                grab_offset: location - region.loc.to_f64(),
                size: region.size,
                is_dragging: false,
            });
            return;
        }
        match workspace_at(self, location) {
            Some((monitor_index, workspace_index)) => {
                self.show_workspace(monitor_index, workspace_index)
            }
            None => self.set_overview_open(false),
        }
    }

    pub fn follow_pointer_in_overview(&mut self, location: Point<f64, Logical>) {
        if !self.overview_is_open {
            return;
        }
        self.redraw_requested = true;
        let Some(press) = self.overview_window_press.as_mut() else {
            return;
        };
        let moved = location - press.pressed_at;
        let starts_dragging =
            !press.is_dragging && moved.x.hypot(moved.y) >= DISTANCE_THAT_STARTS_A_DRAG;
        if !starts_dragging {
            return;
        }
        press.is_dragging = true;
        self.grab_cursor_icon = Some(CursorIcon::Grabbing);
        self.fit_workspaces(WORKSPACES_FITTED);
    }

    pub fn release_in_overview(&mut self) {
        let Some(press) = self.overview_window_press.take() else {
            return;
        };
        self.grab_cursor_icon = None;
        let location = self.seat.get_pointer().unwrap().current_location();
        let workspace = workspace_at(self, location);
        if press.is_dragging {
            let accepting_workspace = self.workspace_accepting_drop_at(location, &press.window);
            if let Some((monitor_index, workspace_index)) = accepting_workspace {
                self.move_window_to_workspace_on(&press.window, monitor_index, workspace_index);
            }
            self.fit_workspaces(WORKSPACES_AROUND_THE_ACTIVE_ONE);
            return;
        }
        if let Some((monitor_index, workspace_index)) = workspace {
            self.show_workspace(monitor_index, workspace_index);
        }
        self.set_overview_open(false);
        self.focus_window(Some(&press.window));
    }

    fn workspace_accepting_drop_at(
        &self,
        location: Point<f64, Logical>,
        window: &Window,
    ) -> Option<(usize, usize)> {
        let (monitor_index, workspace_index) = workspace_at(self, location)?;
        self.monitors[monitor_index].workspaces[workspace_index]
            .accepts_another(window)
            .then_some((monitor_index, workspace_index))
    }

    pub fn overview_drop_target_on(
        &self,
        output: &smithay::output::Output,
    ) -> Option<Rectangle<i32, Logical>> {
        let press = self
            .overview_window_press
            .as_ref()
            .filter(|press| press.is_dragging)?;
        let pointer = self.seat.get_pointer()?.current_location();
        let (monitor_index, workspace_index) =
            self.workspace_accepting_drop_at(pointer, &press.window)?;
        if self.monitors[monitor_index].output != *output {
            return None;
        }
        let geometry = self.space.output_geometry(output)?;
        let (_, slot) = workspace_regions(self, output)
            .into_iter()
            .find(|(index, _)| *index == workspace_index)?;
        Some(shown_in_slot(geometry, geometry, slot))
    }

    pub fn is_pressing_in_overview(&self) -> bool {
        self.overview_window_press.is_some()
    }
}
