use smithay::{
    desktop::Window,
    input::keyboard::Keysym,
    output::Output,
    utils::{Logical, Point, Rectangle},
    wayland::seat::WaylandFocus,
};

use crate::{
    overview::{
        OVERVIEW_BOTTOM_MARGIN, OVERVIEW_TOP_MARGIN, OverviewTransition, WORKSPACE_WIDTH_FRACTION,
        application_id, blended, shown_in_slot,
    },
    state::Desktop,
    tiling::{dialog_parent, is_dialog, last_used, miniature_region},
};

const EXPOSED_WINDOW_COUNT: usize = 4;
const GROUP_STACK_OFFSET: i32 = 8;
const EXPANDED_GROUP_GAP: i32 = 16;

#[derive(Clone, Copy, PartialEq)]
pub enum SwitcherInitiator {
    Alt,
    Super,
}

impl SwitcherInitiator {
    pub fn released(self, keysym: Keysym) -> bool {
        match self {
            Self::Alt => matches!(keysym, Keysym::Alt_L | Keysym::Alt_R),
            Self::Super => matches!(keysym, Keysym::Super_L | Keysym::Super_R),
        }
    }
}

pub enum SwitcherEntry {
    Window(Window),
    Group {
        app_id: Option<String>,
        windows: Vec<Window>,
    },
}

impl SwitcherEntry {
    fn contains(&self, window: &Window) -> bool {
        match self {
            Self::Window(candidate) => candidate == window,
            Self::Group { windows, .. } => windows.contains(window),
        }
    }

    fn representative(&self) -> Window {
        match self {
            Self::Window(window) => window.clone(),
            Self::Group { windows, .. } => windows[0].clone(),
        }
    }

    fn window_count(&self) -> usize {
        match self {
            Self::Window(_) => 1,
            Self::Group { windows, .. } => windows.len(),
        }
    }

    fn window_at(&self, index: usize) -> Option<Window> {
        match self {
            Self::Window(window) => (index == 0).then(|| window.clone()),
            Self::Group { windows, .. } => windows.get(index).cloned(),
        }
    }

    fn index_of(&self, window: &Window) -> Option<usize> {
        match self {
            Self::Window(candidate) => (candidate == window).then_some(0),
            Self::Group { windows, .. } => windows.iter().position(|candidate| candidate == window),
        }
    }
}

struct ExpandedGroup {
    entry_index: usize,
    selected_index: usize,
}

pub struct WindowSwitcher {
    entries: Vec<SwitcherEntry>,
    selected_entry: usize,
    expanded: Option<ExpandedGroup>,
    pub is_open: bool,
    transition: Option<OverviewTransition>,
    pub initiator: SwitcherInitiator,
    pub monitor_index: usize,
}

impl WindowSwitcher {
    pub fn selected_window(&self) -> Option<Window> {
        if let Some(expanded) = &self.expanded {
            let entry = self.entries.get(expanded.entry_index)?;
            return entry
                .window_at(expanded.selected_index)
                .or_else(|| Some(entry.representative()));
        }
        self.entries
            .get(self.selected_entry)
            .map(SwitcherEntry::representative)
    }

    fn progress(&self) -> f64 {
        self.transition.as_ref().map_or(
            if self.is_open { 1.0 } else { 0.0 },
            OverviewTransition::progress,
        )
    }

    fn transition_is_finished(&self) -> bool {
        self.transition
            .as_ref()
            .is_none_or(OverviewTransition::is_finished)
    }

    fn cycle_selection(&mut self, reverse: bool) {
        if let Some(expanded) = &mut self.expanded {
            let Some(entry) = self.entries.get(expanded.entry_index) else {
                self.expanded = None;
                return;
            };
            let count = entry.window_count();
            if count > 0 {
                expanded.selected_index = stepped(expanded.selected_index, count, reverse);
            }
            return;
        }
        if !self.entries.is_empty() {
            self.selected_entry = stepped(self.selected_entry, self.entries.len(), reverse);
        }
    }

    fn forget(&mut self, window: &Window) {
        let selected_before = self.selected_window();
        let expanded_before = self.expanded.as_ref().and_then(|expanded| {
            let entry = self.entries.get(expanded.entry_index)?;
            Some((
                entry.window_at(expanded.selected_index),
                entry_windows(entry),
            ))
        });
        let old_selected_entry = self.selected_entry;

        let old_entries = std::mem::take(&mut self.entries);
        for entry in old_entries {
            match entry {
                SwitcherEntry::Window(candidate) if candidate == *window => {}
                SwitcherEntry::Window(candidate) => {
                    self.entries.push(SwitcherEntry::Window(candidate));
                }
                SwitcherEntry::Group {
                    app_id,
                    mut windows,
                } => {
                    windows.retain(|candidate| candidate != window);
                    if !windows.is_empty() {
                        self.entries.push(SwitcherEntry::Group { app_id, windows });
                    }
                }
            }
        }
        if self.entries.is_empty() {
            return;
        }

        self.expanded = None;
        if let Some((expanded_window, group_windows_before)) = &expanded_before {
            let restored = self.entries.iter().enumerate().find_map(|(index, entry)| {
                group_windows_before
                    .iter()
                    .find(|candidate| entry.contains(candidate))?;
                let selected_index = expanded_window
                    .as_ref()
                    .and_then(|window| entry.index_of(window))
                    .unwrap_or(0);
                Some((index, selected_index))
            });
            if let Some((entry_index, selected_index)) = restored {
                self.expanded = Some(ExpandedGroup {
                    entry_index,
                    selected_index,
                });
                self.selected_entry = entry_index;
                return;
            }
        }

        self.selected_entry = selected_before
            .as_ref()
            .and_then(|window| self.entries.iter().position(|entry| entry.contains(window)))
            .unwrap_or_else(|| old_selected_entry.min(self.entries.len() - 1));
    }
}

fn entry_windows(entry: &SwitcherEntry) -> Vec<Window> {
    match entry {
        SwitcherEntry::Window(window) => vec![window.clone()],
        SwitcherEntry::Group { windows, .. } => windows.clone(),
    }
}

fn stepped(index: usize, count: usize, reverse: bool) -> usize {
    match reverse {
        true => (index + count - 1) % count,
        false => (index + 1) % count,
    }
}

pub struct SwitcherPlacement {
    pub window: Window,
    pub region: Rectangle<i32, Logical>,
    pub show_icon: bool,
}

struct SwitcherTarget {
    window: Window,
    target: Rectangle<i32, Logical>,
    at_full_size: Rectangle<i32, Logical>,
    show_icon: bool,
}

impl Desktop {
    pub fn switcher_is_open(&self) -> bool {
        self.window_switcher
            .as_ref()
            .is_some_and(|switcher| switcher.is_open)
    }

    pub fn switcher_is_active(&self) -> bool {
        self.window_switcher.is_some()
    }

    pub fn switcher_progress(&self) -> f64 {
        self.window_switcher
            .as_ref()
            .map_or(0.0, WindowSwitcher::progress)
    }

    pub fn switcher_transition_is_finished(&self) -> bool {
        self.window_switcher
            .as_ref()
            .is_none_or(WindowSwitcher::transition_is_finished)
    }

    pub fn switcher_selected_window(&self) -> Option<Window> {
        self.window_switcher
            .as_ref()
            .and_then(WindowSwitcher::selected_window)
    }

    pub fn switcher_on_output(&self, output: &Output) -> bool {
        self.window_switcher.as_ref().is_some_and(|switcher| {
            self.monitors
                .get(switcher.monitor_index)
                .is_some_and(|monitor| &monitor.output == output)
        })
    }

    pub fn switcher_candidate_count(&self) -> usize {
        self.switcher_candidates(self.switcher_monitor_index())
            .len()
    }

    fn switcher_monitor_index(&self) -> usize {
        if let Some(focused) = &self.focused_window
            && let Some(monitor_index) = self.monitor_index_holding(focused)
        {
            return monitor_index;
        }
        self.monitor_index_under_pointer()
    }

    fn switcher_candidates(&self, monitor_index: usize) -> Vec<Window> {
        let Some(monitor) = self.monitors.get(monitor_index) else {
            return Vec::new();
        };
        let mut candidates: Vec<Window> = monitor
            .active_workspace()
            .windows_bottom_to_top
            .iter()
            .rev()
            .filter(|window| window.wl_surface().is_some() && !is_dialog(window))
            .cloned()
            .collect();
        candidates.sort_by_key(|window| std::cmp::Reverse(last_used(window)));
        candidates
    }

    pub fn cycle_window_switcher(&mut self, reverse: bool, initiator: SwitcherInitiator) {
        if let Some(switcher) = self.window_switcher.as_mut() {
            let progress = switcher.progress();
            switcher.is_open = true;
            switcher.initiator = initiator;
            switcher.transition = Some(OverviewTransition::towards(progress, 1.0));
            switcher.cycle_selection(reverse);
            self.overview_super_pressed_at = None;
            self.redraw_requested = true;
            return;
        }

        let monitor_index = self.switcher_monitor_index();
        let candidates = self.switcher_candidates(monitor_index);
        if candidates.len() < 2 {
            return;
        }
        let entries = switcher_entries(&candidates);
        let selected_entry = initial_selection(&entries, self.focused_window.as_ref(), reverse);
        self.window_switcher = Some(WindowSwitcher {
            entries,
            selected_entry,
            expanded: None,
            is_open: true,
            transition: Some(OverviewTransition::towards(0.0, 1.0)),
            initiator,
            monitor_index,
        });
        self.overview_super_pressed_at = None;
        self.overview_transition = None;
        self.workspace_scroll_amount = 0.0;
        self.refresh_pointer_focus();
        self.redraw_requested = true;
    }

    pub fn cycle_switcher_selection(&mut self, reverse: bool) {
        let Some(switcher) = self.window_switcher.as_mut() else {
            return;
        };
        switcher.cycle_selection(reverse);
        self.redraw_requested = true;
    }

    pub fn expand_switcher_group(&mut self) {
        let Some(switcher) = self.window_switcher.as_mut() else {
            return;
        };
        if switcher.expanded.is_some() {
            switcher.cycle_selection(false);
            self.redraw_requested = true;
            return;
        }
        let can_expand = switcher
            .entries
            .get(switcher.selected_entry)
            .is_some_and(|entry| entry.window_count() > 1);
        if can_expand {
            switcher.expanded = Some(ExpandedGroup {
                entry_index: switcher.selected_entry,
                selected_index: 0,
            });
            self.redraw_requested = true;
        } else {
            switcher.cycle_selection(false);
            self.redraw_requested = true;
        }
    }

    pub fn collapse_switcher_group(&mut self) {
        let Some(switcher) = self.window_switcher.as_mut() else {
            return;
        };
        if switcher.expanded.is_some() {
            switcher.expanded = None;
            self.redraw_requested = true;
        } else {
            switcher.cycle_selection(true);
            self.redraw_requested = true;
        }
    }

    pub fn commit_window_switcher(&mut self) {
        let Some(switcher) = self.window_switcher.as_mut() else {
            return;
        };
        if !switcher.is_open {
            return;
        }
        let selected_window = switcher.selected_window();
        let progress = switcher.progress();
        switcher.is_open = false;
        switcher.transition = Some(OverviewTransition::towards(progress, 0.0));
        self.overview_super_pressed_at = None;
        self.workspace_scroll_amount = 0.0;
        self.focus_window(selected_window.as_ref());
        self.redraw_requested = true;
    }

    pub fn cancel_window_switcher(&mut self) {
        let Some(switcher) = self.window_switcher.as_mut() else {
            return;
        };
        if !switcher.is_open {
            return;
        }
        let progress = switcher.progress();
        switcher.is_open = false;
        switcher.transition = Some(OverviewTransition::towards(progress, 0.0));
        self.overview_super_pressed_at = None;
        self.workspace_scroll_amount = 0.0;
        self.redraw_requested = true;
    }

    pub fn forget_window_in_switcher(&mut self, window: &Window) {
        let is_empty = {
            let Some(switcher) = self.window_switcher.as_mut() else {
                return;
            };
            switcher.forget(window);
            switcher.entries.is_empty()
        };
        if is_empty {
            self.window_switcher = None;
        }
    }

    pub fn clear_window_switcher(&mut self) {
        self.window_switcher = None;
    }

    pub fn finish_switcher_transition(&mut self) {
        if let Some(switcher) = self.window_switcher.as_mut()
            && switcher.transition_is_finished()
        {
            switcher.transition = None;
        }
    }

    pub fn follow_pointer_in_switcher(&mut self, location: Point<f64, Logical>) {
        if !self.switcher_is_open() {
            return;
        }
        if let Some(window) = self.window_in_switcher_at(location) {
            self.select_window_in_switcher(&window);
        }
    }

    pub fn press_in_switcher(&mut self, location: Point<f64, Logical>) {
        match self.window_in_switcher_at(location) {
            Some(window) => {
                self.select_window_in_switcher(&window);
                self.commit_window_switcher();
            }
            None => self.cancel_window_switcher(),
        }
    }

    fn select_window_in_switcher(&mut self, window: &Window) {
        let Some(switcher) = self.window_switcher.as_mut() else {
            return;
        };
        if let Some(expanded) = &mut switcher.expanded
            && let Some(entry) = switcher.entries.get(expanded.entry_index)
            && let Some(index) = entry.index_of(window)
        {
            if expanded.selected_index != index {
                expanded.selected_index = index;
                self.redraw_requested = true;
            }
            return;
        }
        let Some(entry_index) = switcher
            .entries
            .iter()
            .position(|entry| entry.contains(window))
        else {
            return;
        };
        if switcher.expanded.is_some() || switcher.selected_entry != entry_index {
            switcher.expanded = None;
            switcher.selected_entry = entry_index;
            self.redraw_requested = true;
        }
    }

    fn window_in_switcher_at(&self, location: Point<f64, Logical>) -> Option<Window> {
        let switcher = self.window_switcher.as_ref()?;
        let monitor = self.monitors.get(switcher.monitor_index)?;
        let output = &monitor.output;
        let output_under_pointer = self.space.output_under(location).next()?;
        if output_under_pointer != output {
            return None;
        }
        switcher_targets(self, output)
            .into_iter()
            .find(|target| {
                !is_dialog(&target.window)
                    && thumbnail_rect(target.target, target.window.geometry().size)
                        .to_f64()
                        .contains(location)
            })
            .map(|target| target.window)
    }
}

fn switcher_entries(candidates: &[Window]) -> Vec<SwitcherEntry> {
    let exposed_count = EXPOSED_WINDOW_COUNT.min(candidates.len());
    let mut entries: Vec<SwitcherEntry> = candidates[..exposed_count]
        .iter()
        .cloned()
        .map(SwitcherEntry::Window)
        .collect();

    let mut groups: Vec<(Option<String>, Vec<Window>)> = Vec::new();
    for window in &candidates[exposed_count..] {
        let app_id = application_id(window);
        let existing = app_id.as_ref().and_then(|app_id| {
            groups
                .iter()
                .position(|(candidate_id, _)| candidate_id.as_ref() == Some(app_id))
        });
        match existing {
            Some(index) => groups[index].1.push(window.clone()),
            None => groups.push((app_id, vec![window.clone()])),
        }
    }
    entries.extend(
        groups
            .into_iter()
            .map(|(app_id, windows)| SwitcherEntry::Group { app_id, windows }),
    );
    entries
}

fn initial_selection(
    entries: &[SwitcherEntry],
    focused_window: Option<&Window>,
    reverse: bool,
) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let focused_entry =
        focused_window.and_then(|focused| entries.iter().position(|entry| entry.contains(focused)));
    match (focused_entry, reverse) {
        (Some(index), false) => stepped(index, entries.len(), false),
        (Some(index), true) => stepped(index, entries.len(), true),
        (None, false) => 0,
        (None, true) => entries.len() - 1,
    }
}

fn switcher_slot(geometry: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let width = (geometry.size.w as f64 * WORKSPACE_WIDTH_FRACTION).round() as i32;
    let height = (geometry.size.h - OVERVIEW_TOP_MARGIN - OVERVIEW_BOTTOM_MARGIN).max(1);
    Rectangle::new(
        (
            geometry.loc.x + (geometry.size.w - width) / 2,
            geometry.loc.y + OVERVIEW_TOP_MARGIN,
        )
            .into(),
        (width, height).into(),
    )
}

fn expanded_cells(slot: Rectangle<i32, Logical>, count: usize) -> Vec<Rectangle<i32, Logical>> {
    if count == 0 {
        return Vec::new();
    }
    let columns = ((count as f64 * slot.size.w as f64 / slot.size.h.max(1) as f64)
        .sqrt()
        .ceil() as i32)
        .max(1);
    let rows = ((count as i32 + columns - 1) / columns).max(1);
    let cell_width = ((slot.size.w - EXPANDED_GROUP_GAP * (columns - 1)) / columns).max(1);
    let cell_height = ((slot.size.h - EXPANDED_GROUP_GAP * (rows - 1)) / rows).max(1);
    (0..count)
        .map(|index| {
            let row = index as i32 / columns;
            let column_in_row = index as i32 % columns;
            let in_this_row = (count as i32 - row * columns).min(columns);
            let row_width = in_this_row * cell_width + (in_this_row - 1) * EXPANDED_GROUP_GAP;
            let row_left = slot.loc.x + (slot.size.w - row_width) / 2;
            Rectangle::new(
                (
                    row_left + column_in_row * (cell_width + EXPANDED_GROUP_GAP),
                    slot.loc.y + row * (cell_height + EXPANDED_GROUP_GAP),
                )
                    .into(),
                (cell_width, cell_height).into(),
            )
        })
        .collect()
}

fn switcher_targets(desktop: &Desktop, output: &Output) -> Vec<SwitcherTarget> {
    let Some(switcher) = desktop.window_switcher.as_ref() else {
        return Vec::new();
    };
    let Some(geometry) = desktop.space.output_geometry(output) else {
        return Vec::new();
    };
    let monitor_index = switcher.monitor_index;
    let Some(monitor) = desktop.monitors.get(monitor_index) else {
        return Vec::new();
    };
    if &monitor.output != output {
        return Vec::new();
    }
    let active_workspace_index = monitor.active_workspace_index;
    let layout = desktop.workspace_layout(monitor_index, active_workspace_index);
    let region_of = |window: &Window| {
        layout
            .iter()
            .find(|(candidate, _)| candidate == window)
            .map(|(_, region)| *region)
    };
    let slot = switcher_slot(geometry);

    let mut targets = Vec::new();
    let expanded_windows: Vec<Window> = switcher
        .expanded
        .as_ref()
        .and_then(|expanded| switcher.entries.get(expanded.entry_index))
        .map(entry_windows)
        .unwrap_or_default();

    if !expanded_windows.is_empty() {
        let cells = expanded_cells(slot, expanded_windows.len());
        for (window, cell) in expanded_windows.iter().zip(cells) {
            if let Some(region) = region_of(window) {
                targets.push(SwitcherTarget {
                    window: window.clone(),
                    target: cell,
                    at_full_size: region,
                    show_icon: true,
                });
            }
        }
    }

    for entry in &switcher.entries {
        if switcher.expanded.is_some()
            && expanded_windows
                .first()
                .is_some_and(|window| entry.contains(window))
        {
            continue;
        }
        match entry {
            SwitcherEntry::Window(window) => {
                if let Some(region) = region_of(window) {
                    targets.push(SwitcherTarget {
                        window: window.clone(),
                        target: shown_in_slot(region, geometry, slot),
                        at_full_size: region,
                        show_icon: true,
                    });
                }
            }
            SwitcherEntry::Group { windows, .. } => {
                let Some(representative) = windows.first() else {
                    continue;
                };
                let Some(region) = region_of(representative) else {
                    continue;
                };
                let representative_target = shown_in_slot(region, geometry, slot);
                for (index, window) in windows.iter().enumerate() {
                    let Some(member_region) = region_of(window) else {
                        continue;
                    };
                    let mut target = representative_target;
                    target.loc.x += GROUP_STACK_OFFSET * index as i32;
                    target.loc.y += GROUP_STACK_OFFSET * index as i32;
                    targets.push(SwitcherTarget {
                        window: window.clone(),
                        target,
                        at_full_size: member_region,
                        show_icon: index == 0,
                    });
                }
            }
        }
    }

    let entry_window_list: Vec<Window> = switcher.entries.iter().flat_map(entry_windows).collect();
    let mut dialog_targets = Vec::new();
    for (candidate, region) in &layout {
        let belongs_to_an_entry =
            dialog_parent(candidate).is_some_and(|parent| entry_window_list.contains(&parent));
        if is_dialog(candidate) && belongs_to_an_entry {
            dialog_targets.push(SwitcherTarget {
                window: candidate.clone(),
                target: shown_in_slot(*region, geometry, slot),
                at_full_size: *region,
                show_icon: false,
            });
        }
    }
    dialog_targets.extend(targets);
    dialog_targets
}

pub fn animated_switcher_placements(
    desktop: &Desktop,
    output: &Output,
    progress: f64,
) -> Vec<SwitcherPlacement> {
    switcher_targets(desktop, output)
        .into_iter()
        .map(|target| {
            let source = desktop
                .space
                .element_geometry(&target.window)
                .or_else(|| miniature_region(&target.window))
                .unwrap_or(target.at_full_size);
            SwitcherPlacement {
                window: target.window,
                region: blended(source, target.target, progress),
                show_icon: target.show_icon,
            }
        })
        .collect()
}

pub fn thumbnail_rect(
    region: Rectangle<i32, Logical>,
    window_size: smithay::utils::Size<i32, Logical>,
) -> Rectangle<i32, Logical> {
    if region.size.w <= 0 || region.size.h <= 0 || window_size.w <= 0 || window_size.h <= 0 {
        return region;
    }
    let scale = (region.size.w as f64 / window_size.w as f64)
        .min(region.size.h as f64 / window_size.h as f64);
    let shown_width = (window_size.w as f64 * scale).round().max(1.0) as i32;
    let shown_height = (window_size.h as f64 * scale).round().max(1.0) as i32;
    Rectangle::new(
        (
            region.loc.x + (region.size.w - shown_width) / 2,
            region.loc.y + (region.size.h - shown_height) / 2,
        )
            .into(),
        (shown_width, shown_height).into(),
    )
}
