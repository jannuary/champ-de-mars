use std::time::{Duration, Instant};

use smithay::{
    desktop::{Window, layer_map_for_output, space::SpaceElement},
    output::Output,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    mosaic::LayoutHistory,
    state::Desktop,
    tiling::{
        EdgeSplits, SPAWN_ANIMATION_DURATION, TilingMode, damped_spring_response, is_dialog,
        set_tiling_mode, spawn_spring_scale, start_carrying_window, tiling_mode,
    },
};

const FIRST_MONITOR_INDEX: usize = 0;
pub const WORKSPACE_SLIDE_DURATION: Duration = Duration::from_millis(250);
const WINDOW_SWAP_DURATION: Duration = Duration::from_millis(700);
const CROSS_MONITOR_GLIDE_DURATION: Duration = Duration::from_millis(400);
const WINDOW_SWAP_FREQUENCY_PER_SECOND: f64 = 3.0;
const WINDOW_SWAP_DAMPING_RATIO: f64 = 0.65;
const RETURN_TO_MOSAIC_DURATION: Duration = Duration::from_millis(1200);
const RETURN_TO_MOSAIC_FREQUENCY_PER_SECOND: f64 = 2.2;
const RETURN_TO_MOSAIC_DAMPING_RATIO: f64 = 0.6;

#[derive(Clone, Copy, PartialEq)]
enum GlidePace {
    Swap,
    AlongsideOpeningWindow,
    ReturningToMosaic,
    AcrossMonitors,
}

impl GlidePace {
    fn duration(self) -> Duration {
        match self {
            GlidePace::Swap => WINDOW_SWAP_DURATION,
            GlidePace::AlongsideOpeningWindow => SPAWN_ANIMATION_DURATION,
            GlidePace::ReturningToMosaic => RETURN_TO_MOSAIC_DURATION,
            GlidePace::AcrossMonitors => CROSS_MONITOR_GLIDE_DURATION,
        }
    }
}

pub struct WindowSwapAnimation {
    pub started_at: Instant,
    pub starting_positions: Vec<(Window, Point<i32, Logical>)>,
    pace: GlidePace,
    window_paces: Vec<(Window, GlidePace)>,
}

impl WindowSwapAnimation {
    pub fn swap(starting_positions: Vec<(Window, Point<i32, Logical>)>) -> Self {
        Self {
            started_at: Instant::now(),
            starting_positions,
            pace: GlidePace::Swap,
            window_paces: Vec::new(),
        }
    }

    pub fn across_monitors(starting_positions: Vec<(Window, Point<i32, Logical>)>) -> Self {
        Self {
            started_at: Instant::now(),
            starting_positions,
            pace: GlidePace::AcrossMonitors,
            window_paces: Vec::new(),
        }
    }

    pub fn alongside_opening_window(
        starting_positions: Vec<(Window, Point<i32, Logical>)>,
        start_delay: Duration,
    ) -> Self {
        Self {
            started_at: Instant::now() + start_delay,
            starting_positions,
            pace: GlidePace::AlongsideOpeningWindow,
            window_paces: Vec::new(),
        }
    }

    pub fn returning_to_mosaic(starting_positions: Vec<(Window, Point<i32, Logical>)>) -> Self {
        Self {
            started_at: Instant::now(),
            starting_positions,
            pace: GlidePace::ReturningToMosaic,
            window_paces: Vec::new(),
        }
    }

    pub fn spring_window_in(&mut self, window: &Window, starting_location: Point<i32, Logical>) {
        self.starting_positions
            .push((window.clone(), starting_location));
        self.window_paces
            .push((window.clone(), GlidePace::ReturningToMosaic));
    }

    pub fn glide_window_in_from_another_monitor(
        &mut self,
        window: &Window,
        starting_location: Point<i32, Logical>,
    ) {
        self.starting_positions
            .push((window.clone(), starting_location));
        self.window_paces
            .push((window.clone(), GlidePace::AcrossMonitors));
    }

    pub fn cross_monitor_start(&self, window: &Window) -> Option<Point<i32, Logical>> {
        if self.is_finished() || self.pace_for(window) != GlidePace::AcrossMonitors {
            return None;
        }
        self.starting_positions
            .iter()
            .find(|(candidate, _)| candidate == window)
            .map(|(_, start)| *start)
    }

    pub fn cross_monitor_position(
        &self,
        window: &Window,
        destination: Point<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        self.cross_monitor_start(window)
            .map(|_| self.position(window, destination))
    }

    fn duration(&self) -> Duration {
        self.window_paces
            .iter()
            .map(|(_, pace)| pace.duration())
            .fold(self.pace.duration(), |longest, pace| longest.max(pace))
    }

    fn pace_for(&self, window: &Window) -> GlidePace {
        self.window_paces
            .iter()
            .find(|(paced_window, _)| paced_window == window)
            .map_or(self.pace, |(_, pace)| *pace)
    }

    fn eased_progress(&self, pace: GlidePace) -> f64 {
        let elapsed = self.started_at.elapsed().as_secs_f64();
        let progress = (elapsed / pace.duration().as_secs_f64()).min(1.0);
        match pace {
            GlidePace::Swap if progress >= 1.0 => 1.0,
            GlidePace::Swap => damped_spring_response(
                elapsed,
                WINDOW_SWAP_FREQUENCY_PER_SECOND,
                WINDOW_SWAP_DAMPING_RATIO,
            ),
            GlidePace::AlongsideOpeningWindow if progress >= 1.0 => 1.0,
            GlidePace::AlongsideOpeningWindow => spawn_spring_scale(elapsed),
            GlidePace::ReturningToMosaic if progress >= 1.0 => 1.0,
            GlidePace::ReturningToMosaic => damped_spring_response(
                elapsed,
                RETURN_TO_MOSAIC_FREQUENCY_PER_SECOND,
                RETURN_TO_MOSAIC_DAMPING_RATIO,
            ),
            GlidePace::AcrossMonitors if progress >= 1.0 => 1.0,
            GlidePace::AcrossMonitors if progress < 0.5 => 4.0 * progress * progress * progress,
            GlidePace::AcrossMonitors => 1.0 - (-2.0 * progress + 2.0).powi(3) / 2.0,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.started_at.elapsed() >= self.duration()
    }

    pub fn position(
        &self,
        window: &Window,
        destination: Point<i32, Logical>,
    ) -> Point<i32, Logical> {
        let Some((_, start)) = self
            .starting_positions
            .iter()
            .find(|(candidate, _)| candidate == window)
        else {
            return destination;
        };
        let eased = self.eased_progress(self.pace_for(window));
        (
            (start.x as f64 + (destination.x - start.x) as f64 * eased).round() as i32,
            (start.y as f64 + (destination.y - start.y) as f64 * eased).round() as i32,
        )
            .into()
    }
}

#[derive(Clone)]
pub struct DragCandidate {
    pub swap_with: Option<Window>,
    pub placeholder: Rectangle<i32, Logical>,
    pub target_regions: Vec<(Window, Rectangle<i32, Logical>)>,
}

pub struct DragPreview {
    pub dragged_window: Window,
    pub candidates: Vec<DragCandidate>,
    pub swap_with: Option<Window>,
    pub placeholder: Rectangle<i32, Logical>,
    pub target_regions: Vec<(Window, Rectangle<i32, Logical>)>,
    pub animation: WindowSwapAnimation,
}

impl DragPreview {
    pub fn position(&self, window: &Window, original: Point<i32, Logical>) -> Point<i32, Logical> {
        let destination = self
            .target_regions
            .iter()
            .find(|(candidate, _)| candidate == window)
            .map_or(original, |(_, region)| region.loc);
        self.animation.position(window, destination)
    }
}

pub struct WorkspaceSlide {
    pub started_at: Instant,
    pub direction: i32,
    pub outgoing_windows: Vec<OutgoingWindow>,
    pub starting_progress: f64,
    pub held_by_fingers_at: Option<f64>,
}

impl WorkspaceSlide {
    fn elapsed_fraction(&self) -> f64 {
        let remaining_duration =
            WORKSPACE_SLIDE_DURATION.as_secs_f64() * (1.0 - self.starting_progress);
        if remaining_duration <= 0.0 {
            return 1.0;
        }
        (self.started_at.elapsed().as_secs_f64() / remaining_duration).min(1.0)
    }

    pub fn progress(&self) -> f64 {
        if let Some(held_progress) = self.held_by_fingers_at {
            return held_progress;
        }
        let eased = 1.0 - (1.0 - self.elapsed_fraction()).powi(3);
        self.starting_progress + (1.0 - self.starting_progress) * eased
    }

    pub fn is_finished(&self) -> bool {
        self.held_by_fingers_at.is_none() && self.elapsed_fraction() >= 1.0
    }

    pub fn let_go_from(&mut self, progress: f64) {
        self.held_by_fingers_at = None;
        self.starting_progress = progress;
        self.started_at = Instant::now();
    }
}

pub struct OutgoingWindow {
    pub window: Window,
    pub location: Option<Point<i32, Logical>>,
    pub miniature_region: Option<Rectangle<i32, Logical>>,
}

#[derive(Clone, Copy)]
pub enum WorkspaceTarget {
    Previous,
    Next,
    First,
    Last,
}

#[derive(Clone, Copy)]
pub enum MonitorDirection {
    Left,
    Right,
}

#[derive(Clone, Default)]
pub struct Workspace {
    pub windows_bottom_to_top: Vec<Window>,
    pub mosaic_order: Vec<Window>,
    pub splits: EdgeSplits,
    pub mosaic_history: Option<LayoutHistory>,
}

pub struct Monitor {
    pub output: Output,
    pub workspaces: Vec<Workspace>,
    pub active_workspace_index: usize,
    pub usable_area: Option<Rectangle<i32, Logical>>,
    pub workspace_slide: Option<WorkspaceSlide>,
    pub window_swap_animation: Option<WindowSwapAnimation>,
    pub drag_preview: Option<DragPreview>,
}

impl Workspace {
    fn is_empty(&self) -> bool {
        self.windows_bottom_to_top.is_empty()
    }

    pub fn add_window(&mut self, window: Window) {
        self.windows_bottom_to_top.push(window.clone());
        self.mosaic_order.push(window);
    }

    pub fn remove_window(&mut self, window: &Window) {
        self.windows_bottom_to_top
            .retain(|workspace_window| workspace_window != window);
        self.mosaic_order
            .retain(|workspace_window| workspace_window != window);
    }

    pub fn holds_window(&self, window: &Window) -> bool {
        self.mosaic_order.contains(window)
    }

    pub fn swap_windows(&mut self, first: &Window, second: &Window) {
        let first_position = self.mosaic_order.iter().position(|window| window == first);
        let second_position = self.mosaic_order.iter().position(|window| window == second);
        if let (Some(first_position), Some(second_position)) = (first_position, second_position) {
            self.mosaic_order.swap(first_position, second_position);
        }
    }

    pub fn is_fullscreen(&self) -> bool {
        self.mosaic_order
            .iter()
            .any(|window| tiling_mode(window) == TilingMode::Fullscreen)
    }

    pub fn accepts_another(&self, window: &Window) -> bool {
        !self.mosaic_order.iter().any(|held_window| {
            held_window != window && tiling_mode(held_window).needs_whole_workspace()
        })
    }

    fn is_taken_by_one_window(&self) -> bool {
        self.mosaic_order
            .iter()
            .any(|window| tiling_mode(window).needs_whole_workspace())
    }
}

impl Monitor {
    fn new(output: Output) -> Self {
        Self {
            output,
            workspaces: vec![Workspace::default()],
            active_workspace_index: 0,
            usable_area: None,
            workspace_slide: None,
            window_swap_animation: None,
            drag_preview: None,
        }
    }

    pub fn active_workspace(&self) -> &Workspace {
        &self.workspaces[self.active_workspace_index]
    }

    pub fn active_workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspaces[self.active_workspace_index]
    }

    pub fn all_windows(&self) -> impl Iterator<Item = &Window> {
        self.workspaces
            .iter()
            .flat_map(|workspace| &workspace.windows_bottom_to_top)
    }

    pub fn holds_window(&self, window: &Window) -> bool {
        self.all_windows().any(|held_window| held_window == window)
    }

    fn workspace_index_for(&self, target: WorkspaceTarget) -> usize {
        let last_index = self.workspaces.len() - 1;
        match target {
            WorkspaceTarget::Previous => self.active_workspace_index.saturating_sub(1),
            WorkspaceTarget::Next => (self.active_workspace_index + 1).min(last_index),
            WorkspaceTarget::First => 0,
            WorkspaceTarget::Last => last_index,
        }
    }

    pub fn insert_workspace_after_active(&mut self) -> usize {
        let inserted_index = self.active_workspace_index + 1;
        self.workspaces.insert(inserted_index, Workspace::default());
        inserted_index
    }

    pub fn next_workspace_index_accepting_windows(&mut self) -> usize {
        let next_index = self.active_workspace_index + 1;
        let accepting_index = (next_index..self.workspaces.len())
            .find(|index| !self.workspaces[*index].is_taken_by_one_window());
        accepting_index.unwrap_or_else(|| {
            self.workspaces.push(Workspace::default());
            self.workspaces.len() - 1
        })
    }

    pub fn forget_window(&mut self, window: &Window) {
        for workspace in &mut self.workspaces {
            workspace.remove_window(window);
        }
        self.keep_workspaces_dynamic();
    }

    pub fn keep_workspaces_dynamic(&mut self) {
        let last_index = self.workspaces.len() - 1;
        let active_index = self.active_workspace_index;
        let is_removable = |index: usize, workspace: &Workspace| {
            workspace.is_empty() && index != active_index && index != last_index
        };

        let removed_before_active = self.workspaces[..active_index]
            .iter()
            .enumerate()
            .filter(|(index, workspace)| is_removable(*index, workspace))
            .count();
        let mut index = 0;
        self.workspaces.retain(|workspace| {
            let keep = !is_removable(index, workspace);
            index += 1;
            keep
        });
        self.active_workspace_index -= removed_before_active;

        if !self.workspaces.iter().any(Workspace::is_empty) {
            self.workspaces.push(Workspace::default());
        }
    }
}

impl Desktop {
    pub fn add_monitor(&mut self, output: &Output, location: impl Into<Point<i32, Logical>>) {
        self.space.map_output(output, location);
        self.monitors.push(Monitor::new(output.clone()));
    }

    pub fn remove_monitor(&mut self, output: &Output) {
        let Some(removed_index) = self
            .monitors
            .iter()
            .position(|monitor| monitor.output == *output)
        else {
            return;
        };
        if self.monitors.len() == 1 {
            return;
        }
        let switcher_monitor_was_removed = {
            let switcher = self.window_switcher.as_mut();
            match switcher {
                Some(switcher) if switcher.monitor_index == removed_index => true,
                Some(switcher) if switcher.monitor_index > removed_index => {
                    switcher.monitor_index -= 1;
                    false
                }
                _ => false,
            }
        };
        if switcher_monitor_was_removed {
            self.window_switcher = None;
        }
        let removed = self.monitors.remove(removed_index);
        self.space.unmap_output(output);
        for awaiting in &mut self.windows_awaiting_first_buffer {
            if awaiting.monitor_index == removed_index {
                awaiting.monitor_index = FIRST_MONITOR_INDEX;
            } else if awaiting.monitor_index > removed_index {
                awaiting.monitor_index -= 1;
            }
        }
        for layer in layer_map_for_output(output).layers() {
            layer.layer_surface().send_close();
        }

        let moved_windows: Vec<Window> = removed
            .workspaces
            .iter()
            .flat_map(|workspace| workspace.windows_bottom_to_top.iter().cloned())
            .collect();
        for window in &moved_windows {
            self.space.unmap_elem(window);
        }
        for window in moved_windows {
            self.place_window_on_monitor(window, FIRST_MONITOR_INDEX);
        }
        self.retile_monitor(FIRST_MONITOR_INDEX);
        let focused_window_is_gone = self
            .focused_window
            .as_ref()
            .is_some_and(|window| self.monitor_index_holding(window).is_none());
        if focused_window_is_gone {
            let topmost_window = self.topmost_placed_window();
            self.focus_window(topmost_window.as_ref());
        }
        self.redraw_requested = true;
    }

    pub fn monitor_index_at(&self, location: Point<f64, Logical>) -> Option<usize> {
        let output = self.space.output_under(location).next()?;
        self.monitors
            .iter()
            .position(|monitor| monitor.output == *output)
    }

    pub fn monitor_index_under_pointer(&self) -> usize {
        let pointer_location = self.pointer.current_location();
        self.space
            .output_under(pointer_location)
            .next()
            .and_then(|output| {
                self.monitors
                    .iter()
                    .position(|monitor| monitor.output == *output)
            })
            .unwrap_or(FIRST_MONITOR_INDEX)
    }

    pub fn place_window_on_monitor(&mut self, window: Window, monitor_index: usize) {
        self.place_window_with_activation(window, monitor_index, true);
    }

    pub fn place_window_with_activation(
        &mut self,
        window: Window,
        monitor_index: usize,
        activate: bool,
    ) {
        let monitor = &mut self.monitors[monitor_index];
        let window_needs_whole_workspace = tiling_mode(&window).needs_whole_workspace();
        let target_index = if is_dialog(&window) {
            monitor.active_workspace_index
        } else if window_needs_whole_workspace && !monitor.active_workspace().is_empty() {
            monitor.insert_workspace_after_active()
        } else if monitor.active_workspace().is_taken_by_one_window() {
            monitor.next_workspace_index_accepting_windows()
        } else {
            monitor.active_workspace_index
        };
        monitor.workspaces[target_index].add_window(window.clone());

        if target_index != monitor.active_workspace_index {
            if activate {
                self.show_workspace(monitor_index, target_index);
            } else {
                self.reveal_workspace_without_focusing(monitor_index, target_index, &window);
            }
            return;
        }
        let shown_before = self.shown_window_positions(monitor_index, &window);
        self.retile_monitor(monitor_index);
        self.glide_aside_from_shown_positions(monitor_index, shown_before, Duration::ZERO);

        let monitor = &self.monitors[monitor_index];
        let overflowed_to = monitor
            .workspaces
            .iter()
            .position(|workspace| workspace.holds_window(&window));
        if let Some(overflowed_to) = overflowed_to {
            if activate {
                self.show_workspace(monitor_index, overflowed_to);
            } else {
                self.reveal_workspace_without_focusing(monitor_index, overflowed_to, &window);
            }
        }
    }

    pub fn shown_window_positions(
        &self,
        monitor_index: usize,
        excluded: &Window,
    ) -> Vec<(Window, Point<i32, Logical>)> {
        let monitor = &self.monitors[monitor_index];
        let running = monitor
            .window_swap_animation
            .as_ref()
            .filter(|animation| !animation.is_finished());
        monitor
            .active_workspace()
            .windows_bottom_to_top
            .iter()
            .filter(|window| *window != excluded)
            .filter_map(|window| {
                let location = self.space.element_location(window)?;
                let shown =
                    running.map_or(location, |animation| animation.position(window, location));
                Some((window.clone(), shown))
            })
            .collect()
    }

    pub fn glide_aside_from_shown_positions(
        &mut self,
        monitor_index: usize,
        shown_before: Vec<(Window, Point<i32, Logical>)>,
        start_delay: Duration,
    ) {
        let starting_positions: Vec<_> = shown_before
            .into_iter()
            .filter(|(window, shown)| {
                self.space
                    .element_location(window)
                    .is_some_and(|now| now != *shown)
            })
            .collect();
        if starting_positions.is_empty() {
            return;
        }
        self.monitors[monitor_index].window_swap_animation = Some(
            WindowSwapAnimation::alongside_opening_window(starting_positions, start_delay),
        );
        self.redraw_requested = true;
    }

    pub fn switch_workspace(&mut self, target: WorkspaceTarget) {
        let monitor_index = self.monitor_index_under_pointer();
        let target_index = self.monitors[monitor_index].workspace_index_for(target);
        self.carry_dragged_window(monitor_index, target_index);
        self.show_workspace(monitor_index, target_index);
    }

    fn carry_dragged_window(&mut self, monitor_index: usize, target_index: usize) {
        let Some(window) = self.dragged_window.clone() else {
            return;
        };
        let monitor = &mut self.monitors[monitor_index];
        let is_leaving_active_workspace = target_index != monitor.active_workspace_index
            && monitor.active_workspace().holds_window(&window);
        if !is_leaving_active_workspace {
            return;
        }
        monitor.active_workspace_mut().remove_window(&window);
        monitor.workspaces[target_index].add_window(window.clone());
        start_carrying_window(&window);
    }

    pub fn show_workspace(&mut self, monitor_index: usize, target_index: usize) {
        if !self.switch_workspace_view(monitor_index, target_index) {
            return;
        }
        let top_shown_window = self.monitors[monitor_index]
            .active_workspace()
            .windows_bottom_to_top
            .last();
        let window_to_focus = top_shown_window
            .cloned()
            .or_else(|| self.topmost_placed_window());
        self.focus_window(window_to_focus.as_ref());
    }

    fn reveal_workspace_without_focusing(
        &mut self,
        monitor_index: usize,
        target_index: usize,
        revealed_window: &Window,
    ) {
        if !self.switch_workspace_view(monitor_index, target_index) {
            return;
        }
        let focused_window_is_visible = self
            .focused_window
            .as_ref()
            .is_some_and(|focused| self.space.element_location(focused).is_some());
        if focused_window_is_visible {
            return;
        }
        let window_to_focus = self.topmost_placed_window_except(revealed_window);
        self.focus_window(window_to_focus.as_ref());
    }

    fn switch_workspace_view(&mut self, monitor_index: usize, target_index: usize) -> bool {
        let monitor = &mut self.monitors[monitor_index];
        if target_index == monitor.active_workspace_index {
            return false;
        }
        monitor.window_swap_animation = None;
        monitor.drag_preview = None;
        let direction = if target_index > monitor.active_workspace_index {
            1
        } else {
            -1
        };
        let outgoing_windows = monitor
            .active_workspace()
            .windows_bottom_to_top
            .iter()
            .map(|window| OutgoingWindow {
                window: window.clone(),
                location: self.space.element_location(window),
                miniature_region: crate::tiling::miniature_region(window),
            })
            .collect();
        monitor.workspace_slide = Some(WorkspaceSlide {
            started_at: Instant::now(),
            direction,
            outgoing_windows,
            starting_progress: 0.0,
            held_by_fingers_at: None,
        });
        for window in &monitor.workspaces[monitor.active_workspace_index].windows_bottom_to_top {
            window.set_activate(false);
            self.space.unmap_elem(window);
        }
        monitor.active_workspace_index = target_index;
        monitor.keep_workspaces_dynamic();

        self.retile_monitor(monitor_index);
        true
    }

    pub fn move_focused_window_to_workspace(&mut self, target: WorkspaceTarget) {
        if self.dragged_window.is_some() {
            self.switch_workspace(target);
            return;
        }
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(&window) else {
            return;
        };
        let monitor = &mut self.monitors[monitor_index];
        let target_index = monitor.workspace_index_for(target);
        if target_index == monitor.active_workspace_index {
            return;
        }

        self.space.unmap_elem(&window);
        monitor.active_workspace_mut().remove_window(&window);
        set_tiling_mode(&window, TilingMode::Mosaic);
        monitor.workspaces[target_index].add_window(window);
        self.show_workspace(monitor_index, target_index);
    }

    pub fn move_focused_window_to_monitor(&mut self, direction: MonitorDirection) {
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        let Some(source_index) = self.monitor_index_holding(&window) else {
            return;
        };
        let target_index = match direction {
            MonitorDirection::Left => source_index.checked_sub(1),
            MonitorDirection::Right => Some(source_index + 1),
        };
        let Some(target_index) = target_index.filter(|index| *index < self.monitors.len()) else {
            return;
        };

        self.transfer_window_between_monitors(&window, source_index, target_index);
        self.focus_window(Some(&window));
    }

    pub fn transfer_window_between_monitors(
        &mut self,
        window: &Window,
        source_index: usize,
        target_index: usize,
    ) {
        let starting_location = self.space.element_location(window);
        self.space.unmap_elem(window);
        self.monitors[source_index].forget_window(window);
        set_tiling_mode(window, TilingMode::Mosaic);
        let shown_before = self.shown_window_positions(source_index, window);
        self.retile_monitor(source_index);
        self.glide_aside_from_shown_positions(source_index, shown_before, Duration::ZERO);
        self.place_window_on_monitor(window.clone(), target_index);
        if let Some(starting_location) = starting_location
            && self.monitors[target_index].workspace_slide.is_none()
            && self.monitors[target_index]
                .active_workspace()
                .holds_window(window)
        {
            self.glide_window_in_from_another_monitor(target_index, window, starting_location);
        }
    }

    fn glide_window_in_from_another_monitor(
        &mut self,
        monitor_index: usize,
        window: &Window,
        starting_location: Point<i32, Logical>,
    ) {
        let monitor = &mut self.monitors[monitor_index];
        let mut animation = match monitor.window_swap_animation.take() {
            Some(running) if !running.is_finished() => running,
            _ => WindowSwapAnimation::across_monitors(Vec::new()),
        };
        animation.glide_window_in_from_another_monitor(window, starting_location);
        monitor.window_swap_animation = Some(animation);
        self.redraw_requested = true;
    }

    pub fn move_window_to_workspace_on(
        &mut self,
        window: &Window,
        target_monitor_index: usize,
        target_workspace_index: usize,
    ) {
        let Some(source_monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let source_workspace_index = self.monitors[source_monitor_index]
            .workspaces
            .iter()
            .position(|workspace| workspace.windows_bottom_to_top.contains(window));
        let stays_put = source_monitor_index == target_monitor_index
            && source_workspace_index == Some(target_workspace_index);
        if stays_put {
            return;
        }
        self.space.unmap_elem(window);
        for workspace in &mut self.monitors[source_monitor_index].workspaces {
            workspace.remove_window(window);
        }
        set_tiling_mode(window, TilingMode::Mosaic);
        self.monitors[target_monitor_index].workspaces[target_workspace_index]
            .add_window(window.clone());
        crate::output_scale::tell_window_its_scale(
            window,
            &self.monitors[target_monitor_index].output,
        );
        for monitor_index in [source_monitor_index, target_monitor_index] {
            self.retile_monitor(monitor_index);
            self.monitors[monitor_index].keep_workspaces_dynamic();
        }
        self.redraw_requested = true;
    }

    pub fn monitor_index_holding(&self, window: &Window) -> Option<usize> {
        self.monitors
            .iter()
            .position(|monitor| monitor.holds_window(window))
    }
}
