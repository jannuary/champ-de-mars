use std::cell::RefCell;

use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{Logical, Rectangle, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelSurface},
    },
};

use crate::{
    mosaic::{WINDOW_SPACING, WindowBounds, allocate_mosaic},
    state::Desktop,
    workspaces::Workspace,
};

#[derive(Clone, Copy, PartialEq)]
pub enum TilingMode {
    Mosaic,
    EdgeLeft,
    EdgeRight,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

struct WindowTiling {
    mode: TilingMode,
    preferred_size: Size<i32, Logical>,
    moved_out_to_be_alone: bool,
}

impl TilingMode {
    pub fn needs_whole_workspace(self) -> bool {
        matches!(self, Self::Maximized | Self::Fullscreen)
    }
}

fn with_tiling<Output>(window: &Window, read: impl FnOnce(&mut WindowTiling) -> Output) -> Output {
    let tiling = window.user_data().get_or_insert(|| {
        RefCell::new(WindowTiling {
            mode: TilingMode::Mosaic,
            preferred_size: window.geometry().size,
            moved_out_to_be_alone: false,
        })
    });
    read(&mut tiling.borrow_mut())
}

pub fn tiling_mode(window: &Window) -> TilingMode {
    with_tiling(window, |tiling| tiling.mode)
}

pub fn set_tiling_mode(window: &Window, mode: TilingMode) {
    with_tiling(window, |tiling| tiling.mode = mode);
}

pub fn remember_preferred_size(window: &Window) {
    let natural_size = window.geometry().size;
    with_tiling(window, |tiling| tiling.preferred_size = natural_size);
}

fn window_bounds(window: &Window) -> WindowBounds {
    let client_minimum = window.toplevel().map_or_else(Size::default, |toplevel| {
        with_states(toplevel.wl_surface(), |states| {
            states
                .cached_state
                .get::<SurfaceCachedState>()
                .current()
                .min_size
        })
    });
    WindowBounds {
        preferred: with_tiling(window, |tiling| tiling.preferred_size),
        client_minimum,
    }
}

fn inset_by_spacing(area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        (area.loc.x + WINDOW_SPACING, area.loc.y + WINDOW_SPACING).into(),
        (
            area.size.w - 2 * WINDOW_SPACING,
            area.size.h - 2 * WINDOW_SPACING,
        )
            .into(),
    )
}

fn left_half(area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        area.loc,
        ((area.size.w - WINDOW_SPACING) / 2, area.size.h).into(),
    )
}

fn right_half(area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let width = (area.size.w - WINDOW_SPACING) / 2;
    Rectangle::new(
        (area.loc.x + area.size.w - width, area.loc.y).into(),
        (width, area.size.h).into(),
    )
}

fn regions_for_workspace(
    workspace: &Workspace,
    monitor_geometry: Rectangle<i32, Logical>,
) -> Option<Vec<(Window, Rectangle<i32, Logical>)>> {
    let area = inset_by_spacing(monitor_geometry);
    let has_window_in = |mode: TilingMode| {
        workspace
            .mosaic_order
            .iter()
            .any(|window| tiling_mode(window) == mode)
    };
    let left_is_taken = has_window_in(TilingMode::EdgeLeft);
    let right_is_taken = has_window_in(TilingMode::EdgeRight);

    let mut regions = Vec::with_capacity(workspace.mosaic_order.len());
    let mut mosaic_windows = Vec::new();
    for window in &workspace.mosaic_order {
        match tiling_mode(window) {
            TilingMode::Mosaic => mosaic_windows.push(window.clone()),
            TilingMode::EdgeLeft => regions.push((window.clone(), left_half(area))),
            TilingMode::EdgeRight => regions.push((window.clone(), right_half(area))),
            TilingMode::Maximized | TilingMode::Fullscreen => {
                regions.push((window.clone(), monitor_geometry))
            }
        }
    }

    let mosaic_area = match (left_is_taken, right_is_taken) {
        (true, true) if !mosaic_windows.is_empty() => return None,
        (true, _) => right_half(area),
        (_, true) => left_half(area),
        _ => area,
    };
    let bounds: Vec<_> = mosaic_windows.iter().map(window_bounds).collect();
    let mosaic_regions = allocate_mosaic(&bounds, mosaic_area)?;
    regions.extend(mosaic_windows.into_iter().zip(mosaic_regions));
    Some(regions)
}

fn apply_region_to_toplevel(
    toplevel: &ToplevelSurface,
    mode: TilingMode,
    region: Rectangle<i32, Logical>,
) {
    let states_by_mode = [
        (
            xdg_toplevel::State::Maximized,
            mode == TilingMode::Maximized,
        ),
        (
            xdg_toplevel::State::Fullscreen,
            mode == TilingMode::Fullscreen,
        ),
        (xdg_toplevel::State::TiledLeft, mode == TilingMode::EdgeLeft),
        (
            xdg_toplevel::State::TiledRight,
            mode == TilingMode::EdgeRight,
        ),
    ];
    toplevel.with_pending_state(|pending_state| {
        pending_state.size = Some(region.size);
        for (state, is_active) in states_by_mode {
            match is_active {
                true => pending_state.states.set(state),
                false => pending_state.states.unset(state),
            };
        }
    });
    toplevel.send_pending_configure();
}

impl Desktop {
    pub fn retile_monitor(&mut self, monitor_index: usize) {
        let output = self.monitors[monitor_index].output.clone();
        let Some(monitor_geometry) = self.space.output_geometry(&output) else {
            return;
        };

        let regions = loop {
            let monitor = &self.monitors[monitor_index];
            if let Some(regions) =
                regions_for_workspace(monitor.active_workspace(), monitor_geometry)
            {
                break regions;
            }
            self.overflow_newest_window_to_next_workspace(monitor_index);
        };

        let stacked_windows = self.monitors[monitor_index]
            .active_workspace()
            .windows_bottom_to_top
            .clone();
        for window in stacked_windows {
            let Some((_, region)) = regions.iter().find(|(placed, _)| *placed == window) else {
                continue;
            };
            if let Some(toplevel) = window.toplevel() {
                apply_region_to_toplevel(toplevel, tiling_mode(&window), *region);
            }
            self.space.map_element(window, region.loc, false);
        }

        self.monitors[monitor_index].keep_workspaces_dynamic();
        self.redraw_requested = true;
        self.refresh_pointer_focus();
    }

    fn overflow_newest_window_to_next_workspace(&mut self, monitor_index: usize) {
        let monitor = &mut self.monitors[monitor_index];
        let Some(newest_window) = monitor.active_workspace().mosaic_order.last().cloned() else {
            return;
        };
        let target_index = monitor.next_workspace_index_accepting_windows();
        monitor.active_workspace_mut().remove_window(&newest_window);
        monitor.workspaces[target_index].add_window(newest_window.clone());
        self.space.unmap_elem(&newest_window);
    }

    pub fn window_for_toplevel(&self, toplevel: &ToplevelSurface) -> Option<Window> {
        self.placed_windows()
            .find(|window| window.toplevel() == Some(toplevel))
            .cloned()
    }

    pub fn give_window_whole_workspace(&mut self, window: &Window, mode: TilingMode) {
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let monitor = &mut self.monitors[monitor_index];
        let already_alone = monitor.active_workspace().mosaic_order.len() == 1;
        let was_visible = monitor.active_workspace().holds_window(window);
        set_tiling_mode(window, mode);
        if already_alone || !was_visible {
            self.retile_monitor(monitor_index);
            return;
        }

        let dedicated_index = monitor.insert_workspace_after_active();
        monitor.active_workspace_mut().remove_window(window);
        monitor.workspaces[dedicated_index].add_window(window.clone());
        with_tiling(window, |tiling| tiling.moved_out_to_be_alone = true);
        self.space.unmap_elem(window);
        self.show_workspace(monitor_index, dedicated_index);
    }

    pub fn return_window_to_mosaic(&mut self, window: &Window) {
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        set_tiling_mode(window, TilingMode::Mosaic);
        let moved_out = with_tiling(window, |tiling| {
            std::mem::replace(&mut tiling.moved_out_to_be_alone, false)
        });
        let monitor = &mut self.monitors[monitor_index];
        let previous_index = monitor.active_workspace_index.checked_sub(1);
        let return_index = previous_index.filter(|_| moved_out);
        let Some(return_index) = return_index else {
            self.retile_monitor(monitor_index);
            return;
        };

        monitor.active_workspace_mut().remove_window(window);
        monitor.workspaces[return_index].add_window(window.clone());
        self.space.unmap_elem(window);
        self.show_workspace(monitor_index, return_index);
    }

    pub fn maximize_focused_window(&mut self) {
        if let Some(window) = self.focused_window.clone() {
            self.give_window_whole_workspace(&window, TilingMode::Maximized);
        }
    }

    pub fn restore_focused_window(&mut self) {
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        if tiling_mode(&window) != TilingMode::Mosaic {
            self.return_window_to_mosaic(&window);
        }
    }

    pub fn tile_focused_window_to_edge(&mut self, edge: TilingMode) {
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        self.tile_window_to_edge(&window, edge);
    }

    pub fn tile_window_to_edge(&mut self, window: &Window, edge: TilingMode) {
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let is_already_there = tiling_mode(window) == edge;
        for occupant in &self.monitors[monitor_index].active_workspace().mosaic_order {
            if tiling_mode(occupant) == edge {
                set_tiling_mode(occupant, TilingMode::Mosaic);
            }
        }
        if !is_already_there {
            set_tiling_mode(window, edge);
        }
        self.retile_monitor(monitor_index);
    }

    pub fn swap_focused_window(&mut self, direction: Direction) {
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(&window) else {
            return;
        };
        let Some(neighbor) = self.nearest_window_in_direction(&window, monitor_index, direction)
        else {
            return;
        };
        self.monitors[monitor_index]
            .active_workspace_mut()
            .swap_windows(&window, &neighbor);
        self.retile_monitor(monitor_index);
    }

    fn nearest_window_in_direction(
        &self,
        window: &Window,
        monitor_index: usize,
        direction: Direction,
    ) -> Option<Window> {
        let center_of = |candidate: &Window| {
            let geometry = self.space.element_geometry(candidate)?;
            Some((
                geometry.loc.x + geometry.size.w / 2,
                geometry.loc.y + geometry.size.h / 2,
            ))
        };
        let (window_x, window_y) = center_of(window)?;

        self.monitors[monitor_index]
            .active_workspace()
            .mosaic_order
            .iter()
            .filter(|candidate| *candidate != window)
            .filter_map(|candidate| {
                let (x, y) = center_of(candidate)?;
                let distance_along_direction = match direction {
                    Direction::Left => window_x - x,
                    Direction::Right => x - window_x,
                    Direction::Up => window_y - y,
                    Direction::Down => y - window_y,
                };
                (distance_along_direction > 0).then(|| {
                    let squared_distance = (x - window_x).pow(2) + (y - window_y).pow(2);
                    (squared_distance, candidate.clone())
                })
            })
            .min_by_key(|(squared_distance, _)| *squared_distance)
            .map(|(_, candidate)| candidate)
    }
}
