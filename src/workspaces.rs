use smithay::{
    desktop::{Window, space::SpaceElement},
    output::Output,
    utils::{Logical, Point},
};

use crate::{state::Desktop, windows::set_maximized_pending_state};

const FIRST_MONITOR_INDEX: usize = 0;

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

#[derive(Default)]
pub struct Workspace {
    pub windows_bottom_to_top: Vec<Window>,
}

pub struct Monitor {
    pub output: Output,
    pub workspaces: Vec<Workspace>,
    pub active_workspace_index: usize,
}

impl Workspace {
    fn is_empty(&self) -> bool {
        self.windows_bottom_to_top.is_empty()
    }

    fn remove_window(&mut self, window: &Window) {
        self.windows_bottom_to_top
            .retain(|workspace_window| workspace_window != window);
    }
}

impl Monitor {
    fn new(output: Output) -> Self {
        Self {
            output,
            workspaces: vec![Workspace::default()],
            active_workspace_index: 0,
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

    pub fn forget_window(&mut self, window: &Window) {
        for workspace in &mut self.workspaces {
            workspace.remove_window(window);
        }
        self.keep_workspaces_dynamic();
    }

    fn keep_workspaces_dynamic(&mut self) {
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

    pub fn monitor_index_under_pointer(&self) -> usize {
        let pointer_location = self.seat.get_pointer().unwrap().current_location();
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
        let monitor = &mut self.monitors[monitor_index];
        monitor
            .active_workspace_mut()
            .windows_bottom_to_top
            .push(window.clone());
        monitor.keep_workspaces_dynamic();
        self.map_window_on_monitor(&window, monitor_index);
    }

    fn map_window_on_monitor(&mut self, window: &Window, monitor_index: usize) {
        let output = &self.monitors[monitor_index].output;
        let output_origin = self
            .space
            .output_geometry(output)
            .map(|geometry| geometry.loc)
            .unwrap_or_default();
        self.space.map_element(window.clone(), output_origin, false);
    }

    pub fn switch_workspace(&mut self, target: WorkspaceTarget) {
        let monitor_index = self.monitor_index_under_pointer();
        let target_index = self.monitors[monitor_index].workspace_index_for(target);
        self.show_workspace(monitor_index, target_index);
    }

    fn show_workspace(&mut self, monitor_index: usize, target_index: usize) {
        let monitor = &mut self.monitors[monitor_index];
        if target_index == monitor.active_workspace_index {
            return;
        }
        for window in &monitor.workspaces[monitor.active_workspace_index].windows_bottom_to_top {
            window.set_activate(false);
            self.space.unmap_elem(window);
        }
        monitor.active_workspace_index = target_index;
        monitor.keep_workspaces_dynamic();

        let shown_windows = monitor.active_workspace().windows_bottom_to_top.clone();
        for window in &shown_windows {
            self.map_window_on_monitor(window, monitor_index);
        }
        self.redraw_requested = true;

        let window_to_focus = shown_windows
            .last()
            .or_else(|| self.space.elements().last())
            .cloned();
        self.focus_window(window_to_focus.as_ref());
    }

    pub fn move_focused_window_to_workspace(&mut self, target: WorkspaceTarget) {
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
        monitor.workspaces[target_index]
            .windows_bottom_to_top
            .push(window);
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

        self.space.unmap_elem(&window);
        self.monitors[source_index].forget_window(&window);
        self.place_window_on_monitor(window.clone(), target_index);
        if let Some(toplevel) = window.toplevel() {
            set_maximized_pending_state(toplevel, self.monitor_size(target_index));
        }
        self.redraw_requested = true;
        self.focus_window(Some(&window));
    }

    pub fn monitor_index_holding(&self, window: &Window) -> Option<usize> {
        self.monitors
            .iter()
            .position(|monitor| monitor.holds_window(window))
    }
}
