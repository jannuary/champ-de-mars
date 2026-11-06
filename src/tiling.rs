use std::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{Logical, Point, Rectangle, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelSurface},
    },
};

use crate::{
    mosaic::{MosaicCandidate, WINDOW_SPACING, WindowBounds, allocate_mosaic_with_miniatures},
    panel::below_panel_bar,
    state::Desktop,
    workspaces::{DragCandidate, DragPreview, WindowSwapAnimation, Workspace},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Half {
    Top,
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TilingMode {
    Mosaic,
    EdgeHalf(Side),
    EdgeQuarter(Side, Half),
    Maximized,
    Fullscreen,
    Dialog,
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
    last_used: u64,
    miniature_region: Option<Rectangle<i32, Logical>>,
    is_carried: bool,
    floating_offset: Option<Point<i32, Logical>>,
    floating_size: Option<Size<i32, Logical>>,
    dialog_parent: Option<Window>,
    rubber_frame: Option<Rectangle<i32, Logical>>,
    rubber_spring: Option<RubberSpring>,
    spawned_at: Option<Instant>,
}

impl WindowTiling {
    fn set_mode(&mut self, mode: TilingMode) {
        if self.mode != TilingMode::Dialog {
            self.mode = mode;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct EdgeSplits {
    column_fraction: f64,
    left_top_fraction: f64,
    right_top_fraction: f64,
}

static LAST_USE: AtomicU64 = AtomicU64::new(0);

struct Placement {
    window: Window,
    region: Rectangle<i32, Logical>,
    is_miniature: bool,
}

impl Placement {
    fn window(window: &Window, region: Rectangle<i32, Logical>) -> Self {
        Self {
            window: window.clone(),
            region,
            is_miniature: false,
        }
    }
}

const DROP_ZONE_QUARTER_FRACTION: f64 = 1.0 / 3.0;
const EVEN_SPLIT_FRACTION: f64 = 0.5;
const SMALLEST_SPLIT_FRACTION: f64 = 0.15;
const LARGEST_SPLIT_FRACTION: f64 = 1.0 - SMALLEST_SPLIT_FRACTION;

impl Default for EdgeSplits {
    fn default() -> Self {
        Self {
            column_fraction: EVEN_SPLIT_FRACTION,
            left_top_fraction: EVEN_SPLIT_FRACTION,
            right_top_fraction: EVEN_SPLIT_FRACTION,
        }
    }
}

fn split_fraction_within_limits(fraction: f64) -> f64 {
    fraction.clamp(SMALLEST_SPLIT_FRACTION, LARGEST_SPLIT_FRACTION)
}

impl EdgeSplits {
    pub fn move_column_divider(&mut self, fraction_change: f64) {
        self.column_fraction = split_fraction_within_limits(self.column_fraction + fraction_change);
    }

    pub fn move_quarter_divider(&mut self, side: Side, fraction_change: f64) {
        let top_fraction = self.top_fraction_mut(side);
        *top_fraction = split_fraction_within_limits(*top_fraction + fraction_change);
    }

    fn top_fraction(&self, side: Side) -> f64 {
        match side {
            Side::Left => self.left_top_fraction,
            Side::Right => self.right_top_fraction,
        }
    }

    fn top_fraction_mut(&mut self, side: Side) -> &mut f64 {
        match side {
            Side::Left => &mut self.left_top_fraction,
            Side::Right => &mut self.right_top_fraction,
        }
    }
}

impl Half {
    fn other(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

impl TilingMode {
    pub fn needs_whole_workspace(self) -> bool {
        matches!(self, Self::Maximized | Self::Fullscreen)
    }

    pub fn side(self) -> Option<Side> {
        match self {
            Self::EdgeHalf(side) | Self::EdgeQuarter(side, _) => Some(side),
            _ => None,
        }
    }

    fn quarter_stacked_against(self) -> Option<Self> {
        match self {
            Self::EdgeQuarter(side, half) => Some(Self::EdgeQuarter(side, half.other())),
            _ => None,
        }
    }
}

pub fn keyboard_zone_for_side(side: Side, others_on_side: &[TilingMode]) -> Option<TilingMode> {
    match others_on_side {
        [] => Some(TilingMode::EdgeHalf(side)),
        [TilingMode::EdgeQuarter(_, half)] => Some(TilingMode::EdgeQuarter(side, half.other())),
        [_] => Some(TilingMode::EdgeQuarter(side, Half::Bottom)),
        _ => None,
    }
}

pub fn drop_zone_for_side(
    side: Side,
    side_is_taken: bool,
    pointer_height_fraction: f64,
) -> TilingMode {
    if !side_is_taken {
        return TilingMode::EdgeHalf(side);
    }
    if pointer_height_fraction < DROP_ZONE_QUARTER_FRACTION {
        return TilingMode::EdgeQuarter(side, Half::Top);
    }
    if pointer_height_fraction > 1.0 - DROP_ZONE_QUARTER_FRACTION {
        return TilingMode::EdgeQuarter(side, Half::Bottom);
    }
    TilingMode::EdgeHalf(side)
}

fn mode_making_room_for(occupant: TilingMode, newcomer: TilingMode) -> TilingMode {
    match (occupant, newcomer) {
        (TilingMode::EdgeHalf(side), TilingMode::EdgeQuarter(_, half)) => {
            TilingMode::EdgeQuarter(side, half.other())
        }
        (TilingMode::EdgeQuarter(..), TilingMode::EdgeQuarter(..)) if occupant != newcomer => {
            occupant
        }
        _ => TilingMode::Mosaic,
    }
}

fn widen_lone_quarters(modes: &mut [TilingMode]) {
    for side in [Side::Left, Side::Right] {
        let mut on_side = modes.iter_mut().filter(|mode| mode.side() == Some(side));
        let (Some(only), None) = (on_side.next(), on_side.next()) else {
            continue;
        };
        if matches!(only, TilingMode::EdgeQuarter(..)) {
            *only = TilingMode::EdgeHalf(side);
        }
    }
}

fn with_tiling<Output>(window: &Window, read: impl FnOnce(&mut WindowTiling) -> Output) -> Output {
    let tiling = window.user_data().get_or_insert(|| {
        RefCell::new(WindowTiling {
            mode: TilingMode::Mosaic,
            preferred_size: window.geometry().size,
            moved_out_to_be_alone: false,
            last_used: 0,
            miniature_region: None,
            is_carried: false,
            floating_offset: None,
            floating_size: None,
            dialog_parent: None,
            rubber_frame: None,
            rubber_spring: None,
            spawned_at: None,
        })
    });
    read(&mut tiling.borrow_mut())
}

pub fn tiling_mode(window: &Window) -> TilingMode {
    with_tiling(window, |tiling| tiling.mode)
}

pub fn set_tiling_mode(window: &Window, mode: TilingMode) {
    with_tiling(window, |tiling| tiling.set_mode(mode));
}

pub fn make_dialog(window: &Window, parent: Option<Window>) {
    with_tiling(window, |tiling| {
        tiling.mode = TilingMode::Dialog;
        tiling.dialog_parent = parent;
    });
}

pub fn is_dialog(window: &Window) -> bool {
    tiling_mode(window) == TilingMode::Dialog
}

pub fn dialog_parent(window: &Window) -> Option<Window> {
    with_tiling(window, |tiling| tiling.dialog_parent.clone())
}

pub fn mark_recently_used(window: &Window) {
    let now = LAST_USE.fetch_add(1, Ordering::Relaxed) + 1;
    with_tiling(window, |tiling| tiling.last_used = now);
}

pub fn miniature_region(window: &Window) -> Option<Rectangle<i32, Logical>> {
    with_tiling(window, |tiling| tiling.miniature_region)
}

pub fn remember_preferred_size(window: &Window) {
    let natural_size = window.geometry().size;
    with_tiling(window, |tiling| tiling.preferred_size = natural_size);
}

pub fn set_preferred_size(window: &Window, size: Size<i32, Logical>) {
    with_tiling(window, |tiling| tiling.preferred_size = size);
}

const RUBBER_SPRING_DURATION: Duration = Duration::from_millis(350);
const OVERSHOOT_TENSION: f64 = 1.70158;

#[derive(Clone, Copy)]
struct RubberSpring {
    from: Rectangle<i32, Logical>,
    to: Rectangle<i32, Logical>,
    started_at: Instant,
}

impl RubberSpring {
    fn is_finished(&self) -> bool {
        self.started_at.elapsed() >= RUBBER_SPRING_DURATION
    }

    fn frame_now(&self) -> Rectangle<i32, Logical> {
        let progress = (self.started_at.elapsed().as_secs_f64()
            / RUBBER_SPRING_DURATION.as_secs_f64())
        .min(1.0);
        let eased = ease_out_back(progress);
        let between =
            |from: i32, to: i32| (from as f64 + (to - from) as f64 * eased).round() as i32;
        Rectangle::new(
            (
                between(self.from.loc.x, self.to.loc.x),
                between(self.from.loc.y, self.to.loc.y),
            )
                .into(),
            (
                between(self.from.size.w, self.to.size.w),
                between(self.from.size.h, self.to.size.h),
            )
                .into(),
        )
    }
}

fn ease_out_back(progress: f64) -> f64 {
    let shifted = progress - 1.0;
    1.0 + (OVERSHOOT_TENSION + 1.0) * shifted.powi(3) + OVERSHOOT_TENSION * shifted.powi(2)
}

pub fn set_rubber_frame(window: &Window, frame: Option<Rectangle<i32, Logical>>) {
    with_tiling(window, |tiling| tiling.rubber_frame = frame);
}

pub fn take_rubber_frame(window: &Window) -> Option<Rectangle<i32, Logical>> {
    with_tiling(window, |tiling| tiling.rubber_frame.take())
}

pub fn start_rubber_spring(
    window: &Window,
    from: Rectangle<i32, Logical>,
    to: Rectangle<i32, Logical>,
) {
    with_tiling(window, |tiling| {
        tiling.rubber_spring = Some(RubberSpring {
            from,
            to,
            started_at: Instant::now(),
        })
    });
}

pub fn clear_rubber_band(window: &Window) {
    with_tiling(window, |tiling| {
        tiling.rubber_frame = None;
        tiling.rubber_spring = None;
    });
}

pub fn rubber_band_frame(window: &Window) -> Option<Rectangle<i32, Logical>> {
    with_tiling(window, |tiling| {
        let spring = tiling.rubber_spring;
        match spring {
            Some(spring) if spring.is_finished() => {
                tiling.rubber_spring = None;
                None
            }
            Some(spring) => Some(spring.frame_now()),
            None => tiling.rubber_frame,
        }
    })
}

const SPAWN_SPRING_FREQUENCY_PER_SECOND: f64 = 3.5;
const SPAWN_SPRING_DAMPING_RATIO: f64 = 0.75;
const SPAWN_FADE_DURATION: Duration = Duration::from_millis(150);
pub const SPAWN_ANIMATION_DURATION: Duration = Duration::from_millis(380);

pub struct SpawnAppearance {
    pub scale: f64,
    pub alpha: f32,
}

pub fn spawn_spring_scale(elapsed_seconds: f64) -> f64 {
    damped_spring_response(
        elapsed_seconds,
        SPAWN_SPRING_FREQUENCY_PER_SECOND,
        SPAWN_SPRING_DAMPING_RATIO,
    )
}

pub fn damped_spring_response(
    elapsed_seconds: f64,
    frequency_per_second: f64,
    damping_ratio: f64,
) -> f64 {
    let angular_frequency = std::f64::consts::TAU * frequency_per_second;
    let damped_frequency = angular_frequency * (1.0 - damping_ratio * damping_ratio).sqrt();
    let decay = (-damping_ratio * angular_frequency * elapsed_seconds).exp();
    let oscillation = (damped_frequency * elapsed_seconds).cos()
        + (damping_ratio * angular_frequency / damped_frequency)
            * (damped_frequency * elapsed_seconds).sin();
    1.0 - decay * oscillation
}

pub fn start_spawn_animation(window: &Window) {
    with_tiling(window, |tiling| tiling.spawned_at = Some(Instant::now()));
}

fn spawn_appearance_at(elapsed: Duration) -> SpawnAppearance {
    let fade_progress = (elapsed.as_secs_f64() / SPAWN_FADE_DURATION.as_secs_f64()).min(1.0);
    SpawnAppearance {
        scale: spawn_spring_scale(elapsed.as_secs_f64()).max(0.0),
        alpha: (1.0 - (1.0 - fade_progress).powi(2)) as f32,
    }
}

pub fn closing_appearance(elapsed: Duration) -> SpawnAppearance {
    let progress = (elapsed.as_secs_f64() / SPAWN_ANIMATION_DURATION.as_secs_f64()).min(1.0);
    let remaining = 1.0 - progress * progress;
    SpawnAppearance {
        scale: remaining,
        alpha: remaining as f32,
    }
}

pub fn spawn_appearance(window: &Window) -> Option<SpawnAppearance> {
    with_tiling(window, |tiling| {
        let elapsed = tiling.spawned_at?.elapsed();
        if elapsed >= SPAWN_ANIMATION_DURATION {
            tiling.spawned_at = None;
            return None;
        }
        Some(spawn_appearance_at(elapsed))
    })
}

pub fn spawn_animation_is_running(window: &Window) -> bool {
    with_tiling(window, |tiling| {
        tiling
            .spawned_at
            .is_some_and(|started_at| started_at.elapsed() < SPAWN_ANIMATION_DURATION)
    })
}

pub fn rubber_band_is_moving(window: &Window) -> bool {
    with_tiling(window, |tiling| {
        tiling.rubber_frame.is_some()
            || tiling
                .rubber_spring
                .is_some_and(|spring| !spring.is_finished())
    })
}

pub fn start_carrying_window(window: &Window) {
    with_tiling(window, |tiling| {
        tiling.set_mode(TilingMode::Mosaic);
        tiling.moved_out_to_be_alone = false;
        tiling.is_carried = true;
    });
}

pub fn stop_carrying_window(window: &Window) -> bool {
    with_tiling(window, |tiling| std::mem::take(&mut tiling.is_carried))
}

fn is_carried(window: &Window) -> bool {
    with_tiling(window, |tiling| tiling.is_carried)
}

pub fn client_maximum_size(window: &Window) -> Size<i32, Logical> {
    if let Some(surface) = window.x11_surface() {
        return surface.max_size().unwrap_or_default();
    }
    window.toplevel().map_or_else(Size::default, |toplevel| {
        with_states(toplevel.wl_surface(), |states| {
            states
                .cached_state
                .get::<SurfaceCachedState>()
                .current()
                .max_size
        })
    })
}

pub fn client_minimum_size(window: &Window) -> Size<i32, Logical> {
    if let Some(surface) = window.x11_surface() {
        return surface.min_size().unwrap_or_default();
    }
    window.toplevel().map_or_else(Size::default, |toplevel| {
        with_states(toplevel.wl_surface(), |states| {
            states
                .cached_state
                .get::<SurfaceCachedState>()
                .current()
                .min_size
        })
    })
}

fn window_bounds(window: &Window) -> WindowBounds {
    WindowBounds {
        preferred: with_tiling(window, |tiling| tiling.preferred_size),
        client_minimum: client_minimum_size(window),
    }
}

pub fn inset_by_spacing(area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        (area.loc.x + WINDOW_SPACING, area.loc.y + WINDOW_SPACING).into(),
        (
            area.size.w - 2 * WINDOW_SPACING,
            area.size.h - 2 * WINDOW_SPACING,
        )
            .into(),
    )
}

fn left_column_width(area: Rectangle<i32, Logical>, splits: EdgeSplits) -> i32 {
    ((area.size.w - WINDOW_SPACING) as f64 * splits.column_fraction).round() as i32
}

fn left_column(area: Rectangle<i32, Logical>, splits: EdgeSplits) -> Rectangle<i32, Logical> {
    Rectangle::new(
        area.loc,
        (left_column_width(area, splits), area.size.h).into(),
    )
}

fn right_column(area: Rectangle<i32, Logical>, splits: EdgeSplits) -> Rectangle<i32, Logical> {
    let width = area.size.w - WINDOW_SPACING - left_column_width(area, splits);
    Rectangle::new(
        (area.loc.x + area.size.w - width, area.loc.y).into(),
        (width, area.size.h).into(),
    )
}

fn side_column(
    area: Rectangle<i32, Logical>,
    splits: EdgeSplits,
    side: Side,
) -> Rectangle<i32, Logical> {
    match side {
        Side::Left => left_column(area, splits),
        Side::Right => right_column(area, splits),
    }
}

fn quarters(
    area: Rectangle<i32, Logical>,
    splits: EdgeSplits,
    side: Side,
    top_minimum_height: i32,
    bottom_minimum_height: i32,
) -> Option<(Rectangle<i32, Logical>, Rectangle<i32, Logical>)> {
    let column = side_column(area, splits, side);
    let available_height = column.size.h - WINDOW_SPACING;
    if top_minimum_height + bottom_minimum_height > available_height {
        return None;
    }
    let top_height = (available_height as f64 * splits.top_fraction(side)).round() as i32;
    let top_height = top_height
        .max(top_minimum_height)
        .min(available_height - bottom_minimum_height);
    let bottom_height = available_height - top_height;
    let top = Rectangle::new(column.loc, (column.size.w, top_height).into());
    let bottom = Rectangle::new(
        (column.loc.x, column.loc.y + column.size.h - bottom_height).into(),
        (column.size.w, bottom_height).into(),
    );
    Some((top, bottom))
}

fn quarter_minimum_height(windows: &[Window], zone: TilingMode) -> i32 {
    windows
        .iter()
        .find(|window| tiling_mode(window) == zone)
        .map_or(0, |window| client_minimum_size(window).h)
}

fn quarter_region(
    area: Rectangle<i32, Logical>,
    splits: EdgeSplits,
    windows: &[Window],
    side: Side,
    half: Half,
) -> Rectangle<i32, Logical> {
    let top_minimum = quarter_minimum_height(windows, TilingMode::EdgeQuarter(side, Half::Top));
    let bottom_minimum =
        quarter_minimum_height(windows, TilingMode::EdgeQuarter(side, Half::Bottom));
    let (top, bottom) = quarters(area, splits, side, top_minimum, bottom_minimum)
        .or_else(|| quarters(area, splits, side, 0, 0))
        .unwrap();
    match half {
        Half::Top => top,
        Half::Bottom => bottom,
    }
}

#[derive(Clone, Copy)]
pub struct MonitorAreas {
    pub whole: Rectangle<i32, Logical>,
    pub usable: Rectangle<i32, Logical>,
}

fn regions_for_workspace(workspace: &Workspace, areas: MonitorAreas) -> Option<Vec<Placement>> {
    let area = inset_by_spacing(areas.usable);
    let splits = workspace.splits;
    let side_is_taken = |side: Side| {
        workspace
            .mosaic_order
            .iter()
            .any(|window| tiling_mode(window).side() == Some(side))
    };

    let mut regions = Vec::with_capacity(workspace.mosaic_order.len());
    let mut mosaic_windows = Vec::new();
    for window in workspace
        .mosaic_order
        .iter()
        .filter(|window| !is_carried(window))
    {
        match tiling_mode(window) {
            TilingMode::Mosaic => mosaic_windows.push(window.clone()),
            TilingMode::EdgeHalf(side) => {
                regions.push(Placement::window(window, side_column(area, splits, side)))
            }
            TilingMode::EdgeQuarter(side, half) => regions.push(Placement::window(
                window,
                quarter_region(area, splits, &workspace.mosaic_order, side, half),
            )),
            TilingMode::Maximized => {
                regions.push(Placement::window(window, below_panel_bar(areas.usable)))
            }
            TilingMode::Fullscreen => regions.push(Placement::window(window, areas.whole)),
            TilingMode::Dialog => regions.push(Placement::window(
                window,
                floating_region(window, areas.usable),
            )),
        }
    }

    let mosaic_area = match (side_is_taken(Side::Left), side_is_taken(Side::Right)) {
        (true, true) if !mosaic_windows.is_empty() => return None,
        (true, _) => right_column(area, splits),
        (_, true) => left_column(area, splits),
        _ => area,
    };
    let candidates: Vec<_> = mosaic_windows
        .iter()
        .map(|window| MosaicCandidate {
            bounds: window_bounds(window),
            last_used: with_tiling(window, |tiling| tiling.last_used),
        })
        .collect();
    let mosaic_placements = allocate_mosaic_with_miniatures(&candidates, mosaic_area)?;
    regions.extend(
        mosaic_windows
            .into_iter()
            .zip(mosaic_placements)
            .map(|(window, placement)| Placement {
                window,
                region: placement.region,
                is_miniature: placement.is_miniature,
            }),
    );
    Some(regions)
}

fn floating_region(window: &Window, area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let natural_size = with_tiling(window, |tiling| tiling.floating_size)
        .unwrap_or_else(|| window.geometry().size);
    let size: Size<i32, Logical> = (
        natural_size.w.min(area.size.w),
        natural_size.h.min(area.size.h),
    )
        .into();
    let centered_offset: Point<i32, Logical> =
        ((area.size.w - size.w) / 2, (area.size.h - size.h) / 2).into();
    let offset = with_tiling(window, |tiling| tiling.floating_offset).unwrap_or(centered_offset);
    let offset_within_area: Point<i32, Logical> = (
        offset.x.clamp(0, area.size.w - size.w),
        offset.y.clamp(0, area.size.h - size.h),
    )
        .into();
    Rectangle::new(area.loc + offset_within_area, size)
}

pub fn workspace_fits(workspace: &Workspace, areas: MonitorAreas) -> bool {
    regions_for_workspace(workspace, areas).is_some_and(|placements| {
        placements.iter().all(|placement| {
            let minimum = client_minimum_size(&placement.window);
            placement.is_miniature
                || (placement.region.size.w >= minimum.w && placement.region.size.h >= minimum.h)
        })
    })
}

fn forget_unused_splits(workspace: &mut Workspace) {
    let modes: Vec<_> = workspace.mosaic_order.iter().map(tiling_mode).collect();
    if !modes.iter().any(|mode| mode.side().is_some()) {
        workspace.splits.column_fraction = EVEN_SPLIT_FRACTION;
    }
    for side in [Side::Left, Side::Right] {
        let side_has_quarters = modes
            .iter()
            .any(|mode| matches!(mode, TilingMode::EdgeQuarter(quarter_side, _) if *quarter_side == side));
        if !side_has_quarters {
            *workspace.splits.top_fraction_mut(side) = EVEN_SPLIT_FRACTION;
        }
    }
}

fn apply_region_to_window(window: &Window, mode: TilingMode, region: Rectangle<i32, Logical>) {
    if let Some(toplevel) = window.toplevel() {
        let client_keeps_its_size =
            mode == TilingMode::Dialog && window.geometry().size == region.size;
        apply_region_to_toplevel(toplevel, mode, region, client_keeps_its_size);
    }
    let Some(surface) = window.x11_surface() else {
        return;
    };
    let is_maximized = mode == TilingMode::Maximized;
    if surface.is_maximized() != is_maximized {
        let _ = surface.set_maximized(is_maximized);
    }
    let is_fullscreen = mode == TilingMode::Fullscreen;
    if surface.is_fullscreen() != is_fullscreen {
        let _ = surface.set_fullscreen(is_fullscreen);
    }
    if surface.geometry() != region
        && let Err(configure_error) = surface.configure(region)
    {
        tracing::warn!("failed to place an X11 window: {configure_error}");
    }
}

fn apply_region_to_toplevel(
    toplevel: &ToplevelSurface,
    mode: TilingMode,
    region: Rectangle<i32, Logical>,
    client_keeps_its_size: bool,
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
        (
            xdg_toplevel::State::TiledLeft,
            mode.side() == Some(Side::Left),
        ),
        (
            xdg_toplevel::State::TiledRight,
            mode.side() == Some(Side::Right),
        ),
        (
            xdg_toplevel::State::TiledTop,
            matches!(mode, TilingMode::EdgeQuarter(_, Half::Top)),
        ),
        (
            xdg_toplevel::State::TiledBottom,
            matches!(mode, TilingMode::EdgeQuarter(_, Half::Bottom)),
        ),
    ];
    toplevel.with_pending_state(|pending_state| {
        if !client_keeps_its_size {
            pending_state.size = Some(region.size);
        }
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
    /// Where every window of a workspace sits when it is shown, front to back,
    /// whether or not that workspace is the one on screen.
    pub fn workspace_layout(
        &self,
        monitor_index: usize,
        workspace_index: usize,
    ) -> Vec<(Window, Rectangle<i32, Logical>)> {
        let Some(workspace) = self.monitors[monitor_index].workspaces.get(workspace_index) else {
            return Vec::new();
        };
        let placements = self
            .monitor_areas(monitor_index)
            .and_then(|areas| regions_for_workspace(workspace, areas))
            .unwrap_or_default();
        workspace
            .windows_bottom_to_top
            .iter()
            .rev()
            .filter_map(|window| {
                let placed = placements
                    .iter()
                    .find(|placement| placement.window == *window);
                let region = placed
                    .map(|placement| placement.region)
                    .or_else(|| self.space.element_geometry(window))?;
                Some((window.clone(), region))
            })
            .collect()
    }

    pub fn monitor_areas(&self, monitor_index: usize) -> Option<MonitorAreas> {
        let output = &self.monitors[monitor_index].output;
        Some(MonitorAreas {
            whole: self.space.output_geometry(output)?,
            usable: self.usable_area(output)?,
        })
    }

    pub fn remember_dialog_location(&self, window: &Window, monitor_index: usize) {
        let (Some(areas), Some(location)) = (
            self.monitor_areas(monitor_index),
            self.space.element_location(window),
        ) else {
            return;
        };
        let offset: Point<i32, Logical> = (
            location.x - areas.usable.loc.x,
            location.y - areas.usable.loc.y,
        )
            .into();
        with_tiling(window, |tiling| tiling.floating_offset = Some(offset));
    }

    pub fn center_dialog_over_parent(&self, dialog: &Window, monitor_index: usize) {
        let Some(parent) = dialog_parent(dialog) else {
            return;
        };
        let (Some(areas), Some(parent_geometry)) = (
            self.monitor_areas(monitor_index),
            self.space.element_geometry(&parent),
        ) else {
            return;
        };
        let dialog_size = dialog.geometry().size;
        let offset: Point<i32, Logical> = (
            parent_geometry.loc.x + (parent_geometry.size.w - dialog_size.w) / 2
                - areas.usable.loc.x,
            parent_geometry.loc.y + (parent_geometry.size.h - dialog_size.h) / 2
                - areas.usable.loc.y,
        )
            .into();
        with_tiling(dialog, |tiling| tiling.floating_offset = Some(offset));
    }

    pub fn resize_dialog(
        &mut self,
        dialog: &Window,
        monitor_index: usize,
        location: Point<i32, Logical>,
        size: Size<i32, Logical>,
    ) {
        let Some(areas) = self.monitor_areas(monitor_index) else {
            return;
        };
        let offset: Point<i32, Logical> = (
            location.x - areas.usable.loc.x,
            location.y - areas.usable.loc.y,
        )
            .into();
        with_tiling(dialog, |tiling| {
            tiling.floating_offset = Some(offset);
            tiling.floating_size = Some(size);
        });
        self.retile_monitor(monitor_index);
    }

    pub fn retile_monitor(&mut self, monitor_index: usize) {
        let Some(areas) = self.monitor_areas(monitor_index) else {
            return;
        };

        self.widen_lone_quarters(monitor_index);
        forget_unused_splits(self.monitors[monitor_index].active_workspace_mut());
        let regions = loop {
            let monitor = &self.monitors[monitor_index];
            if let Some(regions) = regions_for_workspace(monitor.active_workspace(), areas) {
                break regions;
            }
            self.overflow_newest_window_to_next_workspace(monitor_index);
        };

        let stacked_windows = self.monitors[monitor_index]
            .active_workspace()
            .windows_bottom_to_top
            .clone();
        let area = inset_by_spacing(areas.usable);
        for window in stacked_windows {
            let Some(placement) = regions.iter().find(|placed| placed.window == window) else {
                continue;
            };
            let region = placement.region;
            with_tiling(&window, |tiling| {
                tiling.miniature_region = placement.is_miniature.then_some(region)
            });
            if placement.is_miniature {
                self.show_as_miniature(&window, area);
                continue;
            }
            apply_region_to_window(&window, tiling_mode(&window), region);
            self.space.map_element(window, region.loc, false);
        }

        self.monitors[monitor_index].keep_workspaces_dynamic();
        self.tell_surfaces_their_scale(monitor_index);
        self.redraw_requested = true;
        self.refresh_pointer_focus();
    }

    pub fn glide_window_from(
        &mut self,
        monitor_index: usize,
        window: &Window,
        starting_location: Point<i32, Logical>,
    ) {
        let monitor = &mut self.monitors[monitor_index];
        let mut animation = match monitor.window_swap_animation.take() {
            Some(running) if !running.is_finished() => running,
            _ => WindowSwapAnimation::returning_to_mosaic(Vec::new()),
        };
        animation
            .starting_positions
            .push((window.clone(), starting_location));
        monitor.window_swap_animation = Some(animation);
        self.redraw_requested = true;
    }

    fn show_as_miniature(&mut self, window: &Window, area: Rectangle<i32, Logical>) {
        let preferred_size = with_tiling(window, |tiling| tiling.preferred_size);
        let natural_size = Size::from((
            preferred_size.w.min(area.size.w),
            preferred_size.h.min(area.size.h),
        ));
        let natural_region = Rectangle::new(area.loc, natural_size);
        apply_region_to_window(window, TilingMode::Mosaic, natural_region);
        self.space.unmap_elem(window);
    }

    pub fn miniature_under(&self, location: Point<f64, Logical>) -> Option<Window> {
        let monitor = &self.monitors[self.monitor_index_under_pointer()];
        monitor
            .active_workspace()
            .windows_bottom_to_top
            .iter()
            .rev()
            .find(|window| {
                miniature_region(window).is_some_and(|region| region.to_f64().contains(location))
            })
            .cloned()
    }

    fn widen_lone_quarters(&mut self, monitor_index: usize) {
        let windows = &self.monitors[monitor_index].active_workspace().mosaic_order;
        let mut modes: Vec<_> = windows.iter().map(tiling_mode).collect();
        widen_lone_quarters(&mut modes);
        for (window, mode) in windows.iter().zip(modes) {
            set_tiling_mode(window, mode);
        }
    }

    fn overflow_newest_window_to_next_workspace(&mut self, monitor_index: usize) {
        let monitor = &mut self.monitors[monitor_index];
        let laid_out_windows: Vec<&Window> = monitor
            .active_workspace()
            .mosaic_order
            .iter()
            .filter(|window| !is_carried(window))
            .collect();
        let newest_mosaic_window = laid_out_windows
            .iter()
            .rev()
            .find(|window| tiling_mode(window) == TilingMode::Mosaic);
        let Some(newest_window) = newest_mosaic_window
            .or(laid_out_windows.last())
            .map(|window| (*window).clone())
        else {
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
        if is_dialog(window) {
            return;
        }
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let monitor = &mut self.monitors[monitor_index];
        let already_alone = monitor
            .active_workspace()
            .mosaic_order
            .iter()
            .filter(|held_window| !is_dialog(held_window))
            .count()
            == 1;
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
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        if matches!(
            tiling_mode(&window),
            TilingMode::EdgeQuarter(_, Half::Bottom)
        ) && self.swap_with_stacked_quarter(&window)
        {
            return;
        }
        self.give_window_whole_workspace(&window, TilingMode::Maximized);
    }

    pub fn restore_focused_window(&mut self) {
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        if matches!(tiling_mode(&window), TilingMode::EdgeQuarter(_, Half::Top))
            && self.swap_with_stacked_quarter(&window)
        {
            return;
        }
        if tiling_mode(&window) != TilingMode::Mosaic {
            self.return_window_to_mosaic(&window);
        }
    }

    fn swap_with_stacked_quarter(&mut self, window: &Window) -> bool {
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return false;
        };
        let Some(stacked_zone) = tiling_mode(window).quarter_stacked_against() else {
            return false;
        };
        let stacked_window = self.monitors[monitor_index]
            .active_workspace()
            .mosaic_order
            .iter()
            .find(|candidate| tiling_mode(candidate) == stacked_zone)
            .cloned();
        let Some(stacked_window) = stacked_window else {
            return false;
        };
        self.swap_places(monitor_index, window, &stacked_window);
        self.retile_monitor(monitor_index);
        true
    }

    pub fn tile_focused_window_toward(&mut self, side: Side) {
        let Some(window) = self.focused_window.clone() else {
            return;
        };
        if tiling_mode(&window).side() == Some(side) {
            set_tiling_mode(&window, TilingMode::Mosaic);
            if let Some(monitor_index) = self.monitor_index_holding(&window) {
                self.retile_monitor(monitor_index);
            }
            return;
        }
        if tiling_mode(&window).needs_whole_workspace() {
            self.return_window_to_mosaic(&window);
        }
        let Some(monitor_index) = self.monitor_index_holding(&window) else {
            return;
        };
        let others_on_side: Vec<_> = self
            .windows_on_side(monitor_index, side, &window)
            .into_iter()
            .map(|occupant| tiling_mode(&occupant))
            .collect();
        if let Some(zone) = keyboard_zone_for_side(side, &others_on_side) {
            self.tile_window_to_zone(&window, zone);
        }
    }

    pub fn windows_on_side(
        &self,
        monitor_index: usize,
        side: Side,
        excluded: &Window,
    ) -> Vec<Window> {
        self.monitors[monitor_index]
            .active_workspace()
            .mosaic_order
            .iter()
            .filter(|occupant| *occupant != excluded && tiling_mode(occupant).side() == Some(side))
            .cloned()
            .collect()
    }

    pub fn tile_window_to_zone(&mut self, window: &Window, zone: TilingMode) {
        if is_dialog(window) {
            return;
        }
        let Some(side) = zone.side() else {
            return;
        };
        let Some(monitor_index) = self.monitor_index_holding(window) else {
            return;
        };
        let mut new_modes: Vec<_> = self
            .windows_on_side(monitor_index, side, window)
            .into_iter()
            .map(|occupant| {
                let making_room = mode_making_room_for(tiling_mode(&occupant), zone);
                (occupant, making_room)
            })
            .collect();
        new_modes.push((window.clone(), zone));
        if self.quarters_fit(monitor_index, side, &new_modes) {
            for (tiled_window, mode) in new_modes {
                set_tiling_mode(&tiled_window, mode);
            }
        }
        self.retile_monitor(monitor_index);
    }

    fn quarters_fit(
        &self,
        monitor_index: usize,
        side: Side,
        new_modes: &[(Window, TilingMode)],
    ) -> bool {
        let Some(areas) = self.monitor_areas(monitor_index) else {
            return false;
        };
        let minimum_height_in = |half| {
            new_modes
                .iter()
                .find(|(_, mode)| *mode == TilingMode::EdgeQuarter(side, half))
                .map_or(0, |(window, _)| client_minimum_size(window).h)
        };
        let area = inset_by_spacing(areas.usable);
        let splits = self.monitors[monitor_index].active_workspace().splits;
        quarters(
            area,
            splits,
            side,
            minimum_height_in(Half::Top),
            minimum_height_in(Half::Bottom),
        )
        .is_some()
    }

    pub fn update_mosaic_drag_preview(
        &mut self,
        dragged_window: &Window,
        pointer: Point<f64, Logical>,
        edge_zone: bool,
    ) {
        let Some(monitor_index) = self.monitor_index_holding(dragged_window) else {
            return;
        };
        if edge_zone
            || self.monitor_index_at(pointer) != Some(monitor_index)
            || tiling_mode(dragged_window) != TilingMode::Mosaic
            || !self.monitors[monitor_index]
                .active_workspace()
                .holds_window(dragged_window)
        {
            self.clear_mosaic_drag_preview(monitor_index);
            return;
        }
        let Some(areas) = self.monitor_areas(monitor_index) else {
            return;
        };
        let monitor = &self.monitors[monitor_index];
        let workspace = monitor.active_workspace();
        let old_preview = monitor
            .drag_preview
            .as_ref()
            .filter(|preview| preview.dragged_window == *dragged_window);
        let candidates = old_preview
            .map(|preview| preview.candidates.clone())
            .unwrap_or_else(|| {
                std::iter::once(None)
                    .chain(
                        workspace
                            .mosaic_order
                            .iter()
                            .filter(|window| {
                                *window != dragged_window
                                    && tiling_mode(window) == TilingMode::Mosaic
                            })
                            .map(|window| Some(window.clone())),
                    )
                    .filter_map(|target| {
                        let mut candidate_workspace = workspace.clone();
                        if let Some(window) = &target {
                            candidate_workspace.swap_windows(dragged_window, window);
                        }
                        let placements = regions_for_workspace(&candidate_workspace, areas)?;
                        let placeholder = placements
                            .iter()
                            .find(|placement| {
                                placement.window == *dragged_window && !placement.is_miniature
                            })?
                            .region;
                        if placements.iter().any(|placement| {
                            placement.window != *dragged_window
                                && placement.is_miniature
                                    != miniature_region(&placement.window).is_some()
                        }) {
                            return None;
                        }
                        let target_regions = placements
                            .into_iter()
                            .filter(|placement| placement.window != *dragged_window)
                            .map(|placement| (placement.window, placement.region))
                            .collect();
                        Some(DragCandidate {
                            swap_with: target,
                            placeholder,
                            target_regions,
                        })
                    })
                    .collect()
            });
        let distance = |candidate: &DragCandidate| {
            let region = candidate.placeholder;
            let center = Point::<f64, Logical>::from((
                region.loc.x as f64 + region.size.w as f64 / 2.0,
                region.loc.y as f64 + region.size.h as f64 / 2.0,
            ));
            (pointer.x - center.x).powi(2) + (pointer.y - center.y).powi(2)
        };
        let Some(best) = candidates
            .iter()
            .min_by(|first, second| distance(first).total_cmp(&distance(second)))
        else {
            self.clear_mosaic_drag_preview(monitor_index);
            return;
        };
        if let Some(old) = old_preview {
            if old.swap_with == best.swap_with {
                return;
            }
            let current_distance = candidates
                .iter()
                .find(|candidate| candidate.swap_with == old.swap_with)
                .map(&distance)
                .unwrap_or(f64::INFINITY);
            const SWITCH_DISTANCE_RATIO_SQUARED: f64 = 0.25;
            if distance(best) > current_distance * SWITCH_DISTANCE_RATIO_SQUARED {
                return;
            }
        }
        let starting_positions = best
            .target_regions
            .iter()
            .filter_map(|(window, _)| {
                let location = self
                    .space
                    .element_location(window)
                    .or_else(|| miniature_region(window).map(|region| region.loc))?;
                let location = old_preview.map_or_else(
                    || {
                        monitor
                            .window_swap_animation
                            .as_ref()
                            .map_or(location, |animation| animation.position(window, location))
                    },
                    |preview| preview.position(window, location),
                );
                Some((window.clone(), location))
            })
            .collect();
        apply_region_to_window(dragged_window, TilingMode::Mosaic, best.placeholder);
        for (window, region) in &best.target_regions {
            if miniature_region(window).is_none() {
                apply_region_to_window(window, tiling_mode(window), *region);
            }
        }
        self.monitors[monitor_index].drag_preview = Some(DragPreview {
            dragged_window: dragged_window.clone(),
            candidates: candidates.clone(),
            swap_with: best.swap_with.clone(),
            placeholder: best.placeholder,
            target_regions: best.target_regions.clone(),
            animation: WindowSwapAnimation::swap(starting_positions),
        });
        self.redraw_requested = true;
    }

    pub fn clear_mosaic_drag_preview(&mut self, monitor_index: usize) {
        let Some(preview) = self.monitors[monitor_index].drag_preview.take() else {
            return;
        };
        if let Some(areas) = self.monitor_areas(monitor_index)
            && let Some(placements) =
                regions_for_workspace(self.monitors[monitor_index].active_workspace(), areas)
        {
            for placement in placements {
                if !placement.is_miniature {
                    apply_region_to_window(
                        &placement.window,
                        tiling_mode(&placement.window),
                        placement.region,
                    );
                }
            }
        }
        let monitor = &mut self.monitors[monitor_index];
        let starting_positions = preview
            .target_regions
            .iter()
            .filter_map(|(window, _)| {
                let location = self
                    .space
                    .element_location(window)
                    .or_else(|| miniature_region(window).map(|region| region.loc))?;
                Some((window.clone(), preview.position(window, location)))
            })
            .collect();
        monitor.window_swap_animation = Some(WindowSwapAnimation::swap(starting_positions));
        self.redraw_requested = true;
    }

    pub fn swap_places(&mut self, monitor_index: usize, first: &Window, second: &Window) {
        if is_dialog(first) || is_dialog(second) {
            return;
        }
        let monitor = &self.monitors[monitor_index];
        if tiling_mode(first) == TilingMode::Mosaic && tiling_mode(second) == TilingMode::Mosaic {
            let mut animated_windows = vec![first.clone(), second.clone()];
            if let Some(animation) = &monitor.window_swap_animation {
                for (window, _) in &animation.starting_positions {
                    if !animated_windows.contains(window) {
                        animated_windows.push(window.clone());
                    }
                }
            }
            let starting_positions = animated_windows
                .into_iter()
                .filter_map(|window| {
                    let location = self
                        .space
                        .element_location(&window)
                        .or_else(|| miniature_region(&window).map(|region| region.loc))?;
                    let location = monitor
                        .window_swap_animation
                        .as_ref()
                        .map_or(location, |animation| animation.position(&window, location));
                    Some((window, location))
                })
                .collect();
            self.monitors[monitor_index].window_swap_animation =
                Some(WindowSwapAnimation::swap(starting_positions));
        }
        self.monitors[monitor_index]
            .active_workspace_mut()
            .swap_windows(first, second);
        let (first_mode, second_mode) = (tiling_mode(first), tiling_mode(second));
        if !first_mode.needs_whole_workspace() && !second_mode.needs_whole_workspace() {
            set_tiling_mode(first, second_mode);
            set_tiling_mode(second, first_mode);
        }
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
        self.swap_places(monitor_index, &window, &neighbor);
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
            .filter(|candidate| *candidate != window && !is_dialog(candidate))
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

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT_HALF: TilingMode = TilingMode::EdgeHalf(Side::Left);
    const TOP_LEFT: TilingMode = TilingMode::EdgeQuarter(Side::Left, Half::Top);
    const BOTTOM_LEFT: TilingMode = TilingMode::EdgeQuarter(Side::Left, Half::Bottom);
    const TOP_RIGHT: TilingMode = TilingMode::EdgeQuarter(Side::Right, Half::Top);

    #[test]
    fn keyboard_takes_the_free_half_then_splits_it() {
        assert_eq!(keyboard_zone_for_side(Side::Left, &[]), Some(LEFT_HALF));
        assert_eq!(
            keyboard_zone_for_side(Side::Left, &[LEFT_HALF]),
            Some(BOTTOM_LEFT)
        );
        assert_eq!(
            keyboard_zone_for_side(Side::Left, &[BOTTOM_LEFT]),
            Some(TOP_LEFT)
        );
        assert_eq!(
            keyboard_zone_for_side(Side::Left, &[TOP_LEFT, BOTTOM_LEFT]),
            None
        );
    }

    #[test]
    fn drop_offers_quarters_only_on_a_taken_side() {
        assert_eq!(drop_zone_for_side(Side::Left, false, 0.1), LEFT_HALF);
        assert_eq!(drop_zone_for_side(Side::Left, true, 0.1), TOP_LEFT);
        assert_eq!(drop_zone_for_side(Side::Left, true, 0.5), LEFT_HALF);
        assert_eq!(drop_zone_for_side(Side::Left, true, 0.9), BOTTOM_LEFT);
    }

    #[test]
    fn a_quarter_pushes_the_half_into_the_other_quarter() {
        assert_eq!(mode_making_room_for(LEFT_HALF, BOTTOM_LEFT), TOP_LEFT);
        assert_eq!(mode_making_room_for(TOP_LEFT, BOTTOM_LEFT), TOP_LEFT);
        assert_eq!(
            mode_making_room_for(BOTTOM_LEFT, BOTTOM_LEFT),
            TilingMode::Mosaic
        );
        assert_eq!(
            mode_making_room_for(TOP_LEFT, LEFT_HALF),
            TilingMode::Mosaic
        );
    }

    #[test]
    fn a_lone_quarter_widens_to_the_half() {
        let mut modes = [TOP_LEFT, TOP_RIGHT, TilingMode::Mosaic];
        widen_lone_quarters(&mut modes);
        assert_eq!(
            modes,
            [
                LEFT_HALF,
                TilingMode::EdgeHalf(Side::Right),
                TilingMode::Mosaic
            ]
        );

        let mut pair = [TOP_LEFT, BOTTOM_LEFT];
        widen_lone_quarters(&mut pair);
        assert_eq!(pair, [TOP_LEFT, BOTTOM_LEFT]);
    }

    #[test]
    fn quarters_split_the_half_with_spacing_between() {
        let area = Rectangle::new((8, 8).into(), (784, 784).into());
        let (top, bottom) = quarters(area, EdgeSplits::default(), Side::Right, 0, 0).unwrap();
        assert_eq!(top, Rectangle::new((404, 8).into(), (388, 388).into()));
        assert_eq!(bottom, Rectangle::new((404, 404).into(), (388, 388).into()));
    }

    #[test]
    fn quarters_make_room_for_a_tall_minimum() {
        let area = Rectangle::new((8, 8).into(), (784, 784).into());
        let (top, bottom) = quarters(area, EdgeSplits::default(), Side::Left, 500, 0).unwrap();
        assert_eq!(top.size.h, 500);
        assert_eq!(bottom.size.h, 776 - 500);
        assert_eq!(bottom.loc.y + bottom.size.h, 792);

        let (top, _) = quarters(area, EdgeSplits::default(), Side::Left, 0, 600).unwrap();
        assert_eq!(top.size.h, 776 - 600);

        assert!(quarters(area, EdgeSplits::default(), Side::Left, 400, 400).is_none());
    }
}
