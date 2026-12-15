use smithay::utils::{Logical, Point, Rectangle, Size};

pub const WINDOW_SPACING: i32 = 8;
const SMART_RESIZE_MIN_WINDOW_WIDTH: i32 = 100;
const SMART_RESIZE_MIN_WINDOW_HEIGHT: i32 = 100;
const MINIATURE_TARGET_SIZE_PX: f64 = 256.0;
const MINIATURE_MAX_SCALE: f64 = 0.9;
const ALLOCATOR_MRU_RATE_SLOPE: f64 = 2.0;
const MINIATURE_RESTORE_HYSTERESIS_PX: f64 = 24.0;
const FIT_SCALE_SEARCH_TOLERANCE_PX: f64 = 8.0;
const LAYOUT_SEARCH_CANDIDATE_BUDGET: usize = 192;
const HOLLOW_CENTER_WEIGHT: f64 = 0.3;
const POSITION_STABILITY_WEIGHT: f64 = 40.0;
const GROUP_STABILITY_WEIGHT: f64 = 150.0;
const LAYOUT_REFLECTION_MIN_GAIN_PX: f64 = 1.0;

#[derive(Clone, Copy)]
pub struct WindowBounds {
    pub preferred: Size<i32, Logical>,
    pub client_minimum: Size<i32, Logical>,
    pub client_maximum: Size<i32, Logical>,
}

#[derive(Clone, Copy)]
pub struct MosaicCandidate {
    pub id: u64,
    pub bounds: WindowBounds,
    pub last_used: u64,
    pub current_size: Size<i32, Logical>,
    pub aspect_reference: Size<i32, Logical>,
    pub was_miniature: bool,
    pub cap_at_threshold: bool,
}

pub struct MosaicPlacement {
    pub region: Rectangle<i32, Logical>,
    pub is_miniature: bool,
}

#[derive(Clone, Default)]
pub struct LayoutHistory {
    pub order: Vec<u64>,
    pub centers: Vec<(u64, f64, f64)>,
    pub groups: Vec<Vec<u64>>,
}

pub struct MosaicAllocation {
    pub placements: Vec<MosaicPlacement>,
    pub history: LayoutHistory,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Window,
    Thumbnail,
}

#[derive(Clone)]
struct Participant {
    id: u64,
    mode: Mode,
    fixed: bool,
    cap_at_threshold: bool,
    mru_rank: usize,
    current: Size<i32, Logical>,
    preferred: Size<i32, Logical>,
    minimum: Size<i32, Logical>,
    threshold: Size<i32, Logical>,
    aspect_reference: Size<i32, Logical>,
    floor: Size<i32, Logical>,
}

#[derive(Clone)]
struct Entry {
    mode: Mode,
    size: Size<i32, Logical>,
    position: Option<f64>,
}

struct Allocation {
    fits: bool,
    entries: Vec<Entry>,
}

struct ParticipantAxes {
    total: f64,
    window_limit: f64,
}

struct AllocatorOptions {
    allow_restore: bool,
    restore_margin_px: f64,
}

pub fn allocate_mosaic(
    candidates: &[MosaicCandidate],
    area: Rectangle<i32, Logical>,
    previous: Option<&LayoutHistory>,
) -> Option<MosaicAllocation> {
    if candidates.is_empty() {
        return Some(MosaicAllocation {
            placements: Vec::new(),
            history: LayoutHistory::default(),
        });
    }
    let participants = participants_for(candidates, area);
    let entries = allocate_entries_with_defaults(&participants, |sizes| layout_fits(sizes, area))?;
    let sizes: Vec<_> = entries.iter().map(|entry| entry.size).collect();
    let ids: Vec<u64> = candidates.iter().map(|candidate| candidate.id).collect();
    let (layout, order) = place_layout(&sizes, &ids, area, previous)?;
    let placements = entries
        .into_iter()
        .zip(layout.regions.iter())
        .map(|(entry, region)| MosaicPlacement {
            region: region.unwrap_or_else(|| Rectangle::new((0, 0).into(), (0, 0).into())),
            is_miniature: entry.mode == Mode::Thumbnail,
        })
        .collect();
    let history = LayoutHistory {
        order: order.iter().map(|index| ids[*index]).collect(),
        centers: (0..ids.len())
            .map(|index| (ids[index], layout.center(index).0, layout.center(index).1))
            .collect(),
        groups: layout
            .levels
            .iter()
            .map(|level| {
                level
                    .rows
                    .iter()
                    .flat_map(|row| row.windows.iter())
                    .map(|index| ids[*index])
                    .collect()
            })
            .collect(),
    };
    Some(MosaicAllocation {
        placements,
        history,
    })
}

fn participants_for(
    candidates: &[MosaicCandidate],
    area: Rectangle<i32, Logical>,
) -> Vec<Participant> {
    let mut by_recency: Vec<usize> = (0..candidates.len()).collect();
    by_recency.sort_by(|first, second| {
        candidates[*second]
            .last_used
            .cmp(&candidates[*first].last_used)
            .then_with(|| candidates[*first].id.cmp(&candidates[*second].id))
    });
    let mut ranks = vec![0; candidates.len()];
    for (rank, index) in by_recency.into_iter().enumerate() {
        ranks[index] = rank;
    }
    candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            let minimum = Size::from((
                candidate
                    .bounds
                    .client_minimum
                    .w
                    .max(SMART_RESIZE_MIN_WINDOW_WIDTH),
                candidate
                    .bounds
                    .client_minimum
                    .h
                    .max(SMART_RESIZE_MIN_WINDOW_HEIGHT),
            ));
            let natural: Size<i32, Logical> = Size::from((
                candidate.bounds.preferred.w.max(minimum.w),
                candidate.bounds.preferred.h.max(minimum.h),
            ));
            let preferred = Size::from((
                natural.w.min(area.size.w).max(minimum.w),
                natural.h.min(area.size.h).max(minimum.h),
            ));
            let effective_max: Size<i32, Logical> = Size::from((
                match candidate.bounds.client_maximum.w {
                    0 => area.size.w,
                    maximum => maximum.min(area.size.w),
                },
                match candidate.bounds.client_maximum.h {
                    0 => area.size.h,
                    maximum => maximum.min(area.size.h),
                },
            ));
            let threshold = Size::from((
                (((minimum.w + effective_max.w) as f64) / 2.0)
                    .round()
                    .clamp(minimum.w as f64, preferred.w as f64) as i32,
                (((minimum.h + effective_max.h) as f64) / 2.0)
                    .round()
                    .clamp(minimum.h as f64, preferred.h as f64) as i32,
            ));
            let aspect_reference = candidate.aspect_reference;
            Participant {
                id: candidate.id,
                mode: match candidate.was_miniature {
                    true => Mode::Thumbnail,
                    false => Mode::Window,
                },
                fixed: false,
                cap_at_threshold: candidate.cap_at_threshold,
                mru_rank: ranks[index],
                current: candidate.current_size,
                preferred,
                minimum,
                threshold,
                aspect_reference,
                floor: size_at_longest_side(aspect_reference, MINIATURE_TARGET_SIZE_PX),
            }
        })
        .collect()
}

fn size_at_longest_side(reference: Size<i32, Logical>, target: f64) -> Size<i32, Logical> {
    let longest = reference.w.max(reference.h).max(1) as f64;
    let scale = target / longest;
    Size::from((
        (reference.w as f64 * scale).round() as i32,
        (reference.h as f64 * scale).round() as i32,
    ))
}

fn longest(size: Size<i32, Logical>) -> f64 {
    size.w.max(size.h) as f64
}

fn fit_into(reference: Size<i32, Logical>, bounds: Size<i32, Logical>) -> Size<i32, Logical> {
    let scale = 1.0_f64
        .min(bounds.w as f64 / reference.w.max(1) as f64)
        .min(bounds.h as f64 / reference.h.max(1) as f64);
    Size::from((
        (reference.w as f64 * scale).round() as i32,
        (reference.h as f64 * scale).round() as i32,
    ))
}

fn lerp_size(
    from: Size<i32, Logical>,
    to: Size<i32, Logical>,
    progress: f64,
) -> Size<i32, Logical> {
    Size::from((
        (from.w as f64 + (to.w - from.w) as f64 * progress).round() as i32,
        (from.h as f64 + (to.h - from.h) as f64 * progress).round() as i32,
    ))
}

fn shrink_legs(participant: &Participant) -> (f64, f64) {
    let leg_a = ((participant.preferred.w - participant.minimum.w)
        .max(participant.preferred.h - participant.minimum.h)) as f64;
    let leg_b = (longest(fit_into(participant.aspect_reference, participant.minimum))
        - longest(participant.floor))
    .max(0.0);
    (leg_a, leg_a + leg_b)
}

fn visible_shrink_at(participant: &Participant) -> f64 {
    let at = |preferred: i32, minimum: i32| {
        let span = (preferred - minimum) as f64;
        match span <= 0.0 {
            true => f64::INFINITY,
            false => (preferred as f64 - MINIATURE_MAX_SCALE * preferred as f64) / span,
        }
    };
    let threshold = at(participant.preferred.w, participant.minimum.w)
        .min(at(participant.preferred.h, participant.minimum.h));
    match threshold.is_finite() {
        true => threshold.clamp(0.0, 1.0),
        false => 0.0,
    }
}

fn participant_axes(participant: &Participant) -> ParticipantAxes {
    let (leg_a, total) = shrink_legs(participant);
    if total == 0.0 || leg_a == 0.0 {
        return ParticipantAxes {
            total,
            window_limit: 0.0,
        };
    }
    let cross_at = |preferred: i32, minimum: i32, threshold: i32| {
        let span = (preferred - minimum) as f64;
        match span > 0.0 {
            true => (preferred - threshold) as f64 / span,
            false => 1.0,
        }
    };
    let threshold = cross_at(
        participant.preferred.w,
        participant.minimum.w,
        participant.threshold.w,
    )
    .min(cross_at(
        participant.preferred.h,
        participant.minimum.h,
        participant.threshold.h,
    ))
    .clamp(0.0, 1.0);
    ParticipantAxes {
        total,
        window_limit: threshold.max(visible_shrink_at(participant)) * leg_a / total,
    }
}

fn visibly_shrunk(participant: &Participant, size: Size<i32, Logical>) -> Size<i32, Logical> {
    fit_into(
        size,
        Size::from((
            (MINIATURE_MAX_SCALE * participant.aspect_reference.w as f64).floor() as i32,
            (MINIATURE_MAX_SCALE * participant.aspect_reference.h as f64).floor() as i32,
        )),
    )
}

fn size_for(participant: &Participant, mode: Mode, position: f64) -> Size<i32, Logical> {
    let (leg_a, total) = shrink_legs(participant);
    let window_limit = match total > 0.0 {
        true => leg_a / total,
        false => 1.0,
    };
    if position <= window_limit || window_limit >= 1.0 {
        let progress = match window_limit > 0.0 {
            true => (position / window_limit).min(1.0),
            false => 0.0,
        };
        let fit = lerp_size(participant.preferred, participant.minimum, progress);
        return match mode {
            Mode::Window => fit,
            Mode::Thumbnail => {
                visibly_shrunk(participant, fit_into(participant.aspect_reference, fit))
            }
        };
    }
    let start = longest(fit_into(participant.aspect_reference, participant.minimum));
    let progress = (position - window_limit) / (1.0 - window_limit);
    let scale = (start + (longest(participant.floor) - start) * progress)
        / longest(participant.aspect_reference).max(1.0);
    visibly_shrunk(
        participant,
        Size::from((
            (participant.aspect_reference.w as f64 * scale).round() as i32,
            (participant.aspect_reference.h as f64 * scale).round() as i32,
        )),
    )
}

fn resolve_mode(participant: &Participant, position: f64, options: &AllocatorOptions) -> Mode {
    if participant.cap_at_threshold {
        return Mode::Window;
    }
    let axes = participant_axes(participant);
    if participant.mode != Mode::Thumbnail {
        return match position > axes.window_limit {
            true => Mode::Thumbnail,
            false => Mode::Window,
        };
    }
    if !options.allow_restore {
        return Mode::Thumbnail;
    }
    let restore_at = (axes.window_limit
        - match axes.total > 0.0 {
            true => options.restore_margin_px / axes.total,
            false => 0.0,
        })
    .max(0.0);
    match position <= restore_at {
        true => Mode::Window,
        false => Mode::Thumbnail,
    }
}

fn sorted_by_recency(participants: &[Participant]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..participants.len()).collect();
    order.sort_by(|first, second| {
        participants[*first]
            .mru_rank
            .cmp(&participants[*second].mru_rank)
            .then_with(|| participants[*first].id.cmp(&participants[*second].id))
    });
    order
}

fn rates_of(participants: &[Participant]) -> Vec<f64> {
    let eligible: Vec<usize> = sorted_by_recency(participants)
        .into_iter()
        .filter(|index| !participants[*index].fixed)
        .collect();
    let mut rates = vec![0.0; participants.len()];
    let count = eligible.len();
    for (position, index) in eligible.iter().enumerate() {
        let fraction = match count > 1 {
            true => position as f64 / (count - 1) as f64,
            false => 0.0,
        };
        rates[*index] = 1.0 + ALLOCATOR_MRU_RATE_SLOPE * fraction;
    }
    let thumbnails: Vec<usize> = eligible
        .into_iter()
        .filter(|index| {
            participants[*index].mode == Mode::Thumbnail && !participants[*index].cap_at_threshold
        })
        .collect();
    if !thumbnails.is_empty() {
        let shared =
            thumbnails.iter().map(|index| rates[*index]).sum::<f64>() / thumbnails.len() as f64;
        for index in thumbnails {
            rates[index] = shared;
        }
    }
    rates
}

fn entries_at(
    participants: &[Participant],
    rates: &[f64],
    scale: f64,
    options: &AllocatorOptions,
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = participants
        .iter()
        .enumerate()
        .map(|(index, participant)| {
            if participant.fixed {
                return Entry {
                    mode: participant.mode,
                    size: participant.current,
                    position: None,
                };
            }
            let mut position = (scale * rates[index]).min(1.0);
            if participant.cap_at_threshold {
                position = position.min(participant_axes(participant).window_limit);
            }
            let mode = resolve_mode(participant, position, options);
            Entry {
                mode,
                size: size_for(participant, mode, position),
                position: Some(position),
            }
        })
        .collect();
    hold_restores_to_recency(participants, &mut entries);
    entries
}

fn hold_restores_to_recency(participants: &[Participant], entries: &mut [Entry]) {
    let mut blocked = false;
    for index in sorted_by_recency(participants) {
        let participant = &participants[index];
        if participant.mode != Mode::Thumbnail || participant.fixed || participant.cap_at_threshold
        {
            continue;
        }
        if blocked && entries[index].mode == Mode::Window {
            entries[index].mode = Mode::Thumbnail;
            entries[index].size = size_for(
                participant,
                Mode::Thumbnail,
                entries[index].position.unwrap_or(0.0),
            );
        }
        if entries[index].mode == Mode::Thumbnail
            && participant_axes(participant).window_limit > 0.0
        {
            blocked = true;
        }
    }
}

fn search_smallest_fit(
    mut probe: impl FnMut(&[Size<i32, Logical>]) -> bool,
    participants: &[Participant],
    rates: &[f64],
    options: &AllocatorOptions,
) -> Option<f64> {
    let span = participants
        .iter()
        .enumerate()
        .filter(|(_, participant)| !participant.fixed)
        .map(|(index, participant)| rates[index] * participant_axes(participant).total)
        .fold(1.0_f64, f64::max);
    let epsilon = FIT_SCALE_SEARCH_TOLERANCE_PX / span;
    let top = (1.0 / epsilon).ceil() as i64;
    let at = |grid: i64| (grid as f64 * epsilon).min(1.0);
    let mut test_grid = |grid: i64, low: &mut Option<i64>, high: &mut Option<i64>| {
        let sizes: Vec<_> = entries_at(participants, rates, at(grid), options)
            .into_iter()
            .map(|entry| entry.size)
            .collect();
        match probe(&sizes) {
            true => *high = Some(high.map_or(grid, |current| current.min(grid))),
            false => *low = Some(low.map_or(grid, |current| current.max(grid))),
        }
    };
    let mut low: Option<i64> = None;
    let mut high: Option<i64> = None;
    test_grid(0, &mut low, &mut high);
    if high == Some(0) {
        return Some(0.0);
    }
    if high.is_none() {
        test_grid(top, &mut low, &mut high);
        high?;
    }
    let mut high_grid = high?;
    let mut low_grid = low.unwrap_or(0);
    while high_grid - low_grid > 1 {
        test_grid((high_grid + low_grid) / 2, &mut low, &mut high);
        high_grid = high?;
        low_grid = low.unwrap_or(0);
    }
    Some(at(high_grid))
}

fn allocate_once(
    participants: &[Participant],
    fits: &mut impl FnMut(&[Size<i32, Logical>]) -> bool,
    options: &AllocatorOptions,
) -> Allocation {
    let rates = rates_of(participants);
    let scale = search_smallest_fit(|sizes| fits(sizes), participants, &rates, options);
    let entries = entries_at(participants, &rates, scale.unwrap_or(1.0), options);
    Allocation {
        fits: scale.is_some(),
        entries,
    }
}

fn settle_crossings(
    participants: &[Participant],
    fits: &mut impl FnMut(&[Size<i32, Logical>]) -> bool,
    options: &AllocatorOptions,
) -> Allocation {
    let first = allocate_once(participants, fits, options);
    if !first.fits {
        return first;
    }
    let crossed: Vec<usize> = participants
        .iter()
        .enumerate()
        .filter(|(index, participant)| {
            !participant.fixed
                && participant.mode == Mode::Window
                && first.entries[*index].mode == Mode::Thumbnail
        })
        .map(|(index, _)| index)
        .collect();
    if crossed.is_empty() {
        return first;
    }
    let mut pool = participants.to_vec();
    for index in &crossed {
        pool[*index].mode = Mode::Thumbnail;
    }
    let second = allocate_once(&pool, fits, options);
    let settled = second.fits
        && crossed
            .iter()
            .all(|index| second.entries[*index].mode == Mode::Thumbnail);
    match settled {
        true => second,
        false => first,
    }
}

fn hold_head_at_preferred(
    participants: &[Participant],
    fits: &mut impl FnMut(&[Size<i32, Logical>]) -> bool,
    options: &AllocatorOptions,
    free: &Allocation,
) -> Option<Allocation> {
    let head = *sorted_by_recency(participants).first()?;
    if participants[head].fixed || free.entries[head].mode != Mode::Window {
        return None;
    }
    let pool: Vec<Participant> = participants
        .iter()
        .enumerate()
        .map(|(index, participant)| match index == head {
            true => {
                let mut fixed = participant.clone();
                fixed.mode = Mode::Window;
                fixed.fixed = true;
                fixed.current = fixed.preferred;
                fixed
            }
            false => participant.clone(),
        })
        .collect();
    let held = settle_crossings(&pool, fits, options);
    if !held.fits {
        return None;
    }
    let costs_a_window = participants.iter().enumerate().any(|(index, _)| {
        free.entries[index].mode == Mode::Window && held.entries[index].mode == Mode::Thumbnail
    });
    match costs_a_window {
        true => None,
        false => Some(held),
    }
}

fn hold_one_as_window(
    participants: &[Participant],
    fits: &mut impl FnMut(&[Size<i32, Logical>]) -> bool,
    options: &AllocatorOptions,
    free: Allocation,
) -> Allocation {
    if free.entries.iter().any(|entry| entry.mode == Mode::Window) {
        return free;
    }
    if participants.iter().any(|participant| {
        participant.cap_at_threshold || (participant.fixed && participant.mode == Mode::Window)
    }) {
        return free;
    }
    for held in sorted_by_recency(participants) {
        if participants[held].fixed {
            continue;
        }
        let pool: Vec<Participant> = participants
            .iter()
            .enumerate()
            .map(|(index, participant)| {
                let mut participant = participant.clone();
                if index == held {
                    participant.cap_at_threshold = true;
                }
                participant
            })
            .collect();
        let held_allocation = settle_crossings(&pool, fits, options);
        if held_allocation.fits {
            return held_allocation;
        }
    }
    free
}

fn allocate_entries(
    participants: &[Participant],
    mut fits: impl FnMut(&[Size<i32, Logical>]) -> bool,
    options: &AllocatorOptions,
) -> Option<Vec<Entry>> {
    let free = settle_crossings(participants, &mut fits, options);
    if !free.fits {
        return None;
    }
    if let Some(held) = hold_head_at_preferred(participants, &mut fits, options, &free) {
        return Some(held.entries);
    }
    let held = hold_one_as_window(participants, &mut fits, options, free);
    Some(held.entries)
}

fn allocate_entries_with_defaults(
    participants: &[Participant],
    fits: impl FnMut(&[Size<i32, Logical>]) -> bool,
) -> Option<Vec<Entry>> {
    allocate_entries(
        participants,
        fits,
        &AllocatorOptions {
            allow_restore: true,
            restore_margin_px: MINIATURE_RESTORE_HYSTERESIS_PX,
        },
    )
}

#[derive(Clone)]
struct ShelfRow {
    windows: Vec<usize>,
    used: i32,
    height: i32,
}

#[derive(Clone)]
struct Level {
    rows: Vec<ShelfRow>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone)]
struct Layout {
    regions: Vec<Option<Rectangle<i32, Logical>>>,
    levels: Vec<Level>,
    vertical: bool,
    overflow: bool,
}

#[derive(Clone)]
struct LayoutScore {
    mean_pair: f64,
    density: f64,
    centralization: f64,
}

#[derive(Clone)]
struct RankedCandidate {
    order: Vec<usize>,
    layout: Layout,
    score: Option<LayoutScore>,
    position: f64,
    group: f64,
    same_order: bool,
}

impl Layout {
    fn new(window_count: usize, vertical: bool) -> Self {
        Self {
            regions: vec![None; window_count],
            levels: Vec::new(),
            vertical,
            overflow: false,
        }
    }

    fn region_of(&self, index: usize) -> Rectangle<i32, Logical> {
        self.regions[index].unwrap_or_else(|| Rectangle::new((0, 0).into(), (0, 0).into()))
    }

    fn set_position(
        &mut self,
        index: usize,
        location: Point<i32, Logical>,
        size: Size<i32, Logical>,
    ) {
        self.regions[index] = Some(Rectangle::new(location, size));
    }

    fn center(&self, index: usize) -> (f64, f64) {
        let region = self.region_of(index);
        (
            region.loc.x as f64 + region.size.w as f64 / 2.0,
            region.loc.y as f64 + region.size.h as f64 / 2.0,
        )
    }
}

fn outward_offset(level_start: i32, level_extent: i32, window_extent: i32, origin: f64) -> i32 {
    let slack = level_extent - window_extent;
    if slack <= 0 {
        return 0;
    }
    let offset = origin - window_extent as f64 / 2.0 - level_start as f64;
    offset.clamp(0.0, slack as f64).round() as i32
}

fn neighbor_origin(
    level_start: i32,
    level_extent: i32,
    index: usize,
    count: usize,
    origin: f64,
) -> f64 {
    if count < 2 {
        return origin;
    }
    if index == 0 {
        return (level_start + level_extent) as f64;
    }
    if index + 1 == count {
        return level_start as f64;
    }
    level_start as f64 + level_extent as f64 / 2.0
}

fn unit_box(
    windows: &[usize],
    regions: &[Option<Rectangle<i32, Logical>>],
    vertical: bool,
) -> (i32, i32, i32, i32) {
    let lead = |index: usize| {
        let region = regions[index].unwrap_or_else(|| Rectangle::new((0, 0).into(), (0, 0).into()));
        match vertical {
            true => region.loc.x,
            false => region.loc.y,
        }
    };
    let perpendicular = |index: usize| {
        let region = regions[index].unwrap_or_else(|| Rectangle::new((0, 0).into(), (0, 0).into()));
        match vertical {
            true => region.loc.y,
            false => region.loc.x,
        }
    };
    let size = |index: usize| {
        let region = regions[index].unwrap_or_else(|| Rectangle::new((0, 0).into(), (0, 0).into()));
        match vertical {
            true => region.size.w,
            false => region.size.h,
        }
    };
    let lead_start = windows.iter().map(|index| lead(*index)).min().unwrap_or(0);
    let lead_end = windows
        .iter()
        .map(|index| lead(*index) + size(*index))
        .max()
        .unwrap_or(0);
    let perp_start = windows
        .iter()
        .map(|index| perpendicular(*index))
        .min()
        .unwrap_or(0);
    let perp_end = windows
        .iter()
        .map(|index| perpendicular(*index) + size(*index))
        .max()
        .unwrap_or(0);
    (lead_start, lead_end, perp_start, perp_end)
}

fn slide_floor(
    unit: (i32, i32, i32, i32),
    placed: &[(i32, i32, i32, i32)],
    spacing: i32,
    floor: i32,
) -> i32 {
    let mut floor = floor;
    for other in placed {
        let apart = unit.2 >= other.3 + spacing || other.2 >= unit.3 + spacing;
        if !apart {
            floor = floor.max(other.1 + spacing);
        }
    }
    floor
}

fn slide_toward_neighbors(
    layout: &mut Layout,
    levels_units: &[Vec<Vec<usize>>],
    vertical: bool,
    area: Rectangle<i32, Logical>,
    spacing: i32,
) {
    let mut boxes: Vec<Vec<(i32, i32, i32, i32)>> = levels_units
        .iter()
        .map(|units| {
            units
                .iter()
                .map(|unit| unit_box(unit, &layout.regions, vertical))
                .collect()
        })
        .collect();
    let level_floors: Vec<i32> = boxes
        .iter()
        .map(|units| match units.len() > 1 {
            true => units.iter().map(|unit| unit.0).min().unwrap_or(i32::MAX),
            false => i32::MIN / 2,
        })
        .collect();
    let mut placed: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut previous_lead: Option<i32> = None;
    let mut recovered = 0;
    for (level_index, units) in boxes.iter_mut().enumerate() {
        let mut level_lead = i32::MAX;
        for (unit_index, unit) in units.iter_mut().enumerate() {
            let floor = previous_lead
                .unwrap_or(unit.0)
                .max(level_floors[level_index]);
            let slack = unit.0 - slide_floor(*unit, &placed, spacing, floor);
            if slack > 0 {
                recovered += slack;
                unit.0 -= slack;
                unit.1 -= slack;
                for index in &levels_units[level_index][unit_index] {
                    if let Some(region) = layout.regions[*index].as_mut() {
                        match vertical {
                            true => region.loc.x -= slack,
                            false => region.loc.y -= slack,
                        }
                    }
                }
            }
            level_lead = level_lead.min(unit.0);
        }
        placed.extend(units.iter().copied());
        previous_lead = Some(level_lead);
    }
    if recovered > 0 {
        recenter_along_axis(layout, vertical, area);
    }
}

fn recenter_along_axis(layout: &mut Layout, vertical: bool, area: Rectangle<i32, Logical>) {
    let lead = |region: &Rectangle<i32, Logical>| match vertical {
        true => region.loc.x,
        false => region.loc.y,
    };
    let size = |region: &Rectangle<i32, Logical>| match vertical {
        true => region.size.w,
        false => region.size.h,
    };
    let start = match vertical {
        true => area.loc.x,
        false => area.loc.y,
    };
    let extent = match vertical {
        true => area.size.w,
        false => area.size.h,
    };
    let mut low = i32::MAX;
    let mut high = i32::MIN;
    for region in layout.regions.iter().flatten() {
        low = low.min(lead(region));
        high = high.max(lead(region) + size(region));
    }
    if high - low > extent {
        return;
    }
    let shift = start + (extent - (high - low)) / 2 - low;
    if shift == 0 {
        return;
    }
    for region in layout.regions.iter_mut().flatten() {
        match vertical {
            true => region.loc.x += shift,
            false => region.loc.y += shift,
        }
    }
    for level in &mut layout.levels {
        match vertical {
            true => level.x += shift,
            false => level.y += shift,
        }
    }
}

fn simple_centered_row(sizes: &[Size<i32, Logical>], area: Rectangle<i32, Logical>) -> Layout {
    let count = sizes.len();
    let mut layout = Layout::new(count, false);
    let total_width = sizes.iter().map(|size| size.w).sum::<i32>()
        + (count.saturating_sub(1) as i32) * WINDOW_SPACING;
    let max_height = sizes.iter().map(|size| size.h).max().unwrap_or(0);
    let level_x = area.loc.x + (area.size.w - total_width) / 2;
    let level_y = area.loc.y + (area.size.h - max_height) / 2;
    let origin = area.loc.y as f64 + area.size.h as f64 / 2.0;
    let mut x = level_x;
    let mut windows = Vec::new();
    for (index, size) in sizes.iter().enumerate() {
        let y = level_y + outward_offset(level_y, max_height, size.h, origin);
        layout.set_position(index, (x, y).into(), *size);
        windows.push(index);
        x += size.w + WINDOW_SPACING;
    }
    layout.overflow = total_width > area.size.w || max_height > area.size.h;
    layout.levels.push(Level {
        rows: vec![ShelfRow {
            windows,
            used: total_width,
            height: max_height,
        }],
        x: level_x,
        y: level_y,
        width: total_width,
        height: max_height,
    });
    layout
}

fn simple_centered_column(sizes: &[Size<i32, Logical>], area: Rectangle<i32, Logical>) -> Layout {
    let count = sizes.len();
    let mut layout = Layout::new(count, true);
    let total_height = sizes.iter().map(|size| size.h).sum::<i32>()
        + (count.saturating_sub(1) as i32) * WINDOW_SPACING;
    let max_width = sizes.iter().map(|size| size.w).max().unwrap_or(0);
    if total_height > area.size.h && count == 2 {
        let total_width = sizes[0].w + WINDOW_SPACING + sizes[1].w;
        let start_x = area.loc.x + (area.size.w - total_width) / 2;
        let mut x = start_x;
        for (index, size) in sizes.iter().enumerate() {
            let y = area.loc.y + (area.size.h - size.h) / 2;
            layout.set_position(index, (x, y).into(), *size);
            layout.levels.push(Level {
                rows: vec![ShelfRow {
                    windows: vec![index],
                    used: size.w,
                    height: size.h,
                }],
                x,
                y,
                width: size.w,
                height: size.h,
            });
            x += size.w + WINDOW_SPACING;
        }
        layout.overflow = total_width > area.size.w;
        return layout;
    }
    let level_x = area.loc.x + (area.size.w - max_width) / 2;
    let level_y = area.loc.y + (area.size.h - total_height) / 2;
    let origin = area.loc.x as f64 + area.size.w as f64 / 2.0;
    let mut y = level_y;
    for (index, size) in sizes.iter().enumerate() {
        let x = level_x + outward_offset(level_x, max_width, size.w, origin);
        layout.set_position(index, (x, y).into(), *size);
        y += size.h + WINDOW_SPACING;
    }
    layout.overflow = max_width > area.size.w || total_height > area.size.h;
    let rows = (0..count)
        .map(|index| ShelfRow {
            windows: vec![index],
            used: sizes[index].w,
            height: sizes[index].h,
        })
        .collect();
    layout.levels.push(Level {
        rows,
        x: level_x,
        y: level_y,
        width: max_width,
        height: total_height,
    });
    layout
}

fn distribute_windows_per_row(window_count: usize, rows: usize) -> Vec<usize> {
    let mut counts = vec![window_count / rows; rows];
    let mut remainder = window_count % rows;
    if remainder > 0 {
        let center = rows / 2;
        let mut left = center as isize;
        let mut right = center as isize;
        while remainder > 0 {
            if left >= 0 && (left as usize) < rows {
                counts[left as usize] += 1;
                remainder -= 1;
            }
            if remainder > 0 && right != left && right >= 0 && (right as usize) < rows {
                counts[right as usize] += 1;
                remainder -= 1;
            }
            left -= 1;
            right += 1;
        }
    }
    counts
}

fn row_split_variants(windows_per_row: Vec<usize>) -> Vec<Vec<usize>> {
    let mut mirrored = windows_per_row.clone();
    mirrored.reverse();
    match mirrored == windows_per_row {
        true => vec![windows_per_row],
        false => vec![windows_per_row, mirrored],
    }
}

fn place_horizontal_shelves(
    order: &[usize],
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    windows_per_row: &[usize],
) -> Layout {
    let mut layout = Layout::new(sizes.len(), false);
    let mut levels = Vec::new();
    let mut total_height = 0;
    let mut window_index = 0;
    for (row_index, row_count) in windows_per_row.iter().enumerate() {
        let mut windows = Vec::new();
        let mut width = 0;
        let mut height = 0;
        for _ in 0..*row_count {
            let Some(&index) = order.get(window_index) else {
                break;
            };
            window_index += 1;
            let size = sizes[index];
            if width
                + size.w
                + match width > 0 {
                    true => WINDOW_SPACING,
                    false => 0,
                }
                > area.size.w
            {
                layout.overflow = true;
            }
            if width > 0 {
                width += WINDOW_SPACING;
            }
            width += size.w;
            height = height.max(size.h);
            windows.push(index);
        }
        let x = area.loc.x + (area.size.w - width) / 2;
        if height
            + match row_index > 0 {
                true => total_height + WINDOW_SPACING,
                false => 0,
            }
            > area.size.h
        {
            layout.overflow = true;
        }
        if row_index > 0 {
            total_height += WINDOW_SPACING;
        }
        total_height += height;
        levels.push(Level {
            rows: vec![ShelfRow {
                windows,
                used: width,
                height,
            }],
            x,
            y: 0,
            width,
            height,
        });
    }
    let mut y = area.loc.y + (area.size.h - total_height).max(0) / 2;
    let origin = area.loc.y as f64 + area.size.h as f64 / 2.0;
    let row_count = levels.len();
    for (row_index, level) in levels.iter_mut().enumerate() {
        level.y = y;
        let lean = neighbor_origin(level.y, level.height, row_index, row_count, origin);
        let mut x = level.x;
        let windows = level.rows[0].windows.clone();
        for index in windows {
            let size = sizes[index];
            let window_y = level.y + outward_offset(level.y, level.height, size.h, lean);
            layout.set_position(index, (x, window_y).into(), size);
            x += size.w + WINDOW_SPACING;
        }
        y += level.height + WINDOW_SPACING;
    }
    layout.levels = levels;
    let units: Vec<Vec<Vec<usize>>> = layout
        .levels
        .iter()
        .map(|level| vec![level.rows[0].windows.clone()])
        .collect();
    slide_toward_neighbors(&mut layout, &units, false, area, WINDOW_SPACING);
    layout
}

fn place_vertical_shelves(
    order: &[usize],
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    allow_rows: bool,
) -> Layout {
    #[derive(Clone)]
    struct Column {
        rows: Vec<ShelfRow>,
        width: i32,
        height: i32,
    }
    fn open_row(column: &mut Column, index: usize, size: Size<i32, Logical>) {
        if !column.rows.is_empty() {
            column.height += WINDOW_SPACING;
        }
        column.height += size.h;
        column.width = column.width.max(size.w);
        column.rows.push(ShelfRow {
            windows: vec![index],
            used: size.w,
            height: size.h,
        });
    }
    fn join_row(
        column: &mut Column,
        index: usize,
        size: Size<i32, Logical>,
        max_height: i32,
    ) -> bool {
        for row in &mut column.rows {
            if row.used + WINDOW_SPACING + size.w > column.width {
                continue;
            }
            let grown = row.height.max(size.h);
            if column.height - row.height + grown > max_height {
                continue;
            }
            column.height += grown - row.height;
            row.height = grown;
            row.used += WINDOW_SPACING + size.w;
            row.windows.push(index);
            return true;
        }
        false
    }
    let mut columns: Vec<Column> = Vec::new();
    for &index in order {
        let size = sizes[index];
        let tallest = columns
            .iter()
            .map(|column| column.height)
            .max()
            .unwrap_or(0);
        let mut placed = false;
        for column in &mut columns {
            if allow_rows && join_row(column, index, size, tallest) {
                placed = true;
                break;
            }
            if column.height + WINDOW_SPACING + size.h <= area.size.h {
                open_row(column, index, size);
                placed = true;
                break;
            }
        }
        if placed {
            continue;
        }
        let total_width = columns.iter().map(|column| column.width).sum::<i32>()
            + columns.len() as i32 * WINDOW_SPACING
            + size.w;
        if total_width <= area.size.w || columns.is_empty() {
            let mut column = Column {
                rows: Vec::new(),
                width: 0,
                height: 0,
            };
            open_row(&mut column, index, size);
            columns.push(column);
        } else if let Some(column) = columns.iter_mut().min_by_key(|column| column.height) {
            if !allow_rows || !join_row(column, index, size, i32::MAX) {
                open_row(column, index, size);
            }
        }
    }

    let mut layout = Layout::new(sizes.len(), true);
    let mut levels = Vec::new();
    let mut total_width = 0;
    for (column_index, column) in columns.into_iter().enumerate() {
        let width = column.rows.iter().map(|row| row.used).max().unwrap_or(0);
        let height = column.height;
        if height > area.size.h {
            layout.overflow = true;
        }
        if column_index > 0 {
            total_width += WINDOW_SPACING;
        }
        total_width += width;
        let y = area.loc.y + (area.size.h - height) / 2;
        levels.push(Level {
            rows: column.rows,
            x: 0,
            y,
            width,
            height,
        });
    }
    if total_width > area.size.w {
        layout.overflow = true;
    }
    let start_x = area.loc.x + (area.size.w - total_width).max(0) / 2;
    let origin_x = area.loc.x as f64 + area.size.w as f64 / 2.0;
    let origin_y = area.loc.y as f64 + area.size.h as f64 / 2.0;
    let mut x = start_x;
    let column_count = levels.len();
    for (column_index, level) in levels.iter_mut().enumerate() {
        level.x = x;
        let lean_x = neighbor_origin(level.x, level.width, column_index, column_count, origin_x);
        let mut y = area.loc.y + (area.size.h - level.height).max(0) / 2;
        let row_count = level.rows.len();
        for (row_index, row) in level.rows.iter_mut().enumerate() {
            let row_x = x + outward_offset(level.x, level.width, row.used, lean_x);
            let lean_y = neighbor_origin(y, row.height, row_index, row_count, origin_y);
            let mut window_x = row_x;
            let windows = row.windows.clone();
            for index in windows {
                let size = sizes[index];
                let window_y = y + outward_offset(y, row.height, size.h, lean_y);
                layout.set_position(index, (window_x, window_y).into(), size);
                window_x += size.w + WINDOW_SPACING;
            }
            y += row.height + WINDOW_SPACING;
        }
        x += level.width + WINDOW_SPACING;
    }
    layout.levels = levels;
    let units: Vec<Vec<Vec<usize>>> = layout
        .levels
        .iter()
        .map(|level| level.rows.iter().map(|row| row.windows.clone()).collect())
        .collect();
    slide_toward_neighbors(&mut layout, &units, true, area, WINDOW_SPACING);
    layout
}

fn place_shelf_layout(
    order: &[usize],
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    vertical: bool,
) -> Layout {
    if sizes.len() <= 2 {
        return match vertical {
            true => simple_centered_column(sizes, area),
            false => simple_centered_row(sizes, area),
        };
    }
    match vertical {
        true => place_vertical_shelves(order, sizes, area, false),
        false => {
            let rows = optimal_row_count(order, sizes, area);
            let windows_per_row = distribute_windows_per_row(sizes.len(), rows);
            let variants = row_split_variants(windows_per_row);
            choose_best_horizontal_variant(order, sizes, area, variants)
        }
    }
}

fn horizontal_variants(window_count: usize) -> Vec<Vec<usize>> {
    let mut variants = Vec::new();
    for rows in 1..=window_count {
        for split in row_split_variants(distribute_windows_per_row(window_count, rows)) {
            if !variants.contains(&split) {
                variants.push(split);
            }
        }
    }
    variants
}

fn choose_best_horizontal_variant(
    order: &[usize],
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    variants: Vec<Vec<usize>>,
) -> Layout {
    let mut best: Option<Layout> = None;
    for variant in variants {
        let layout = place_horizontal_shelves(order, sizes, area, &variant);
        let replace = match &best {
            None => true,
            Some(current) => match (layout.overflow, current.overflow) {
                (false, true) => true,
                (true, false) => false,
                _ => layout_score(&layout, area)
                    .zip(layout_score(current, area))
                    .is_some_and(|(new, old)| new.mean_pair < old.mean_pair),
            },
        };
        if replace {
            best = Some(layout);
        }
    }
    best.unwrap_or_else(|| place_horizontal_shelves(order, sizes, area, &[sizes.len()]))
}

fn optimal_row_count(
    order: &[usize],
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
) -> usize {
    let count = sizes.len();
    if count <= 2 {
        return 1;
    }
    let aspect = area.size.w as f64 / area.size.h.max(1) as f64;
    let mut best_rows = 1;
    let mut best_score = f64::INFINITY;
    let mut best_overflow = true;
    for rows in 1..=count {
        let columns = count.div_ceil(rows);
        let windows_per_row = distribute_windows_per_row(count, rows);
        let layout = place_horizontal_shelves(order, sizes, area, &windows_per_row);
        let width = layout
            .levels
            .iter()
            .map(|level| level.width)
            .max()
            .unwrap_or(0);
        let height: i32 = layout.levels.iter().map(|level| level.height).sum::<i32>()
            + (layout.levels.len().saturating_sub(1) as i32) * WINDOW_SPACING;
        let aspect_difference = (width as f64 / height.max(1) as f64 - aspect).abs();
        let empty_spaces = rows * columns - count;
        let score = aspect_difference
            + empty_spaces as f64 * 0.3
            + match layout.overflow {
                true => 1000.0,
                false => 0.0,
            };
        if (!layout.overflow && best_overflow)
            || (layout.overflow == best_overflow && score < best_score)
        {
            best_score = score;
            best_rows = rows;
            best_overflow = layout.overflow;
        }
    }
    best_rows
}

fn use_vertical_shelves(sizes: &[Size<i32, Logical>], area: Rectangle<i32, Logical>) -> bool {
    let max_height = sizes.iter().map(|size| size.h).max().unwrap_or(0) as f64;
    let max_width = sizes.iter().map(|size| size.w).max().unwrap_or(0) as f64;
    let narrow = area.size.w < area.size.h;
    let too_wide = max_width > area.size.w as f64 * 0.9;
    let too_tall = max_height > area.size.h as f64 * 0.65;
    too_tall || narrow || too_wide
}

fn shelf_layouts(
    order: &[usize],
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    vertical: bool,
) -> Vec<Layout> {
    if sizes.len() <= 2 {
        return vec![place_shelf_layout(order, sizes, area, vertical)];
    }
    match vertical {
        true => vec![
            place_vertical_shelves(order, sizes, area, false),
            place_vertical_shelves(order, sizes, area, true),
        ],
        false => horizontal_variants(sizes.len())
            .into_iter()
            .map(|split| place_horizontal_shelves(order, sizes, area, &split))
            .collect(),
    }
}

fn layout_score(layout: &Layout, area: Rectangle<i32, Logical>) -> Option<LayoutScore> {
    let count = layout.regions.len();
    if count == 0 {
        return None;
    }
    let centers: Vec<(f64, f64)> = (0..count).map(|index| layout.center(index)).collect();
    let mut max_pair: f64 = 0.0;
    let mut sum = 0.0;
    let mut pairs = 0usize;
    for first in 0..centers.len() {
        for second in first + 1..centers.len() {
            let distance = ((centers[first].0 - centers[second].0) / area.size.w.max(1) as f64)
                .hypot((centers[first].1 - centers[second].1) / area.size.h.max(1) as f64);
            max_pair = max_pair.max(distance);
            sum += distance;
            pairs += 1;
        }
    }
    let mean_pair = match pairs > 0 {
        true => sum / pairs as f64,
        false => 0.0,
    };
    let min_x = centers
        .iter()
        .map(|center| center.0)
        .fold(f64::INFINITY, f64::min);
    let max_x = centers
        .iter()
        .map(|center| center.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let min_y = centers
        .iter()
        .map(|center| center.1)
        .fold(f64::INFINITY, f64::min);
    let max_y = centers
        .iter()
        .map(|center| center.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let center_distance = ((min_x + max_x) / 2.0 - (area.loc.x as f64 + area.size.w as f64 / 2.0))
        .hypot((min_y + max_y) / 2.0 - (area.loc.y as f64 + area.size.h as f64 / 2.0));
    let max_distance = (area.size.w as f64).hypot(area.size.h as f64) / 2.0;
    let hollow = hollow_center(layout, area);
    Some(LayoutScore {
        mean_pair,
        density: max_pair + HOLLOW_CENTER_WEIGHT * hollow,
        centralization: 1.0 - center_distance / max_distance,
    })
}

fn hollow_center(layout: &Layout, area: Rectangle<i32, Logical>) -> f64 {
    if layout.levels.len() < 3 {
        return 0.0;
    }
    let vertical = layout.vertical;
    let axis = match vertical {
        true => area.size.w,
        false => area.size.h,
    } as f64;
    let origin = match vertical {
        true => area.loc.x,
        false => area.loc.y,
    } as f64
        + axis / 2.0;
    let boxes: Vec<(i32, i32, i32, i32)> = layout
        .levels
        .iter()
        .map(|level| {
            let mut x0 = i32::MAX;
            let mut y0 = i32::MAX;
            let mut x1 = i32::MIN;
            let mut y1 = i32::MIN;
            for row in &level.rows {
                for index in &row.windows {
                    let region = layout.region_of(*index);
                    x0 = x0.min(region.loc.x);
                    y0 = y0.min(region.loc.y);
                    x1 = x1.max(region.loc.x + region.size.w);
                    y1 = y1.max(region.loc.y + region.size.h);
                }
            }
            (x0, y0, x1, y1)
        })
        .collect();
    let depth = |b: &(i32, i32, i32, i32)| match vertical {
        true => (b.3 - b.1) as f64,
        false => (b.2 - b.0) as f64,
    };
    let along = |b: &(i32, i32, i32, i32)| match vertical {
        true => (b.0 + b.2) as f64 / 2.0,
        false => (b.1 + b.3) as f64 / 2.0,
    };
    let deepest = boxes.iter().map(depth).fold(0.0_f64, f64::max);
    let hollow: f64 = boxes
        .iter()
        .map(|b| {
            let centered = (1.0 - (along(b) - origin).abs() / (axis / 2.0)).max(0.0);
            (deepest - depth(b)) * centered
        })
        .sum();
    hollow
        / match vertical {
            true => area.size.h,
            false => area.size.w,
        } as f64
}

fn for_each_order(window_count: usize, mut visit: impl FnMut(&[usize]) -> bool) -> bool {
    if window_count == 0 {
        return true;
    }
    let mut order: Vec<usize> = (0..window_count).collect();
    let mut visited = 0;
    fn heap(
        size: usize,
        order: &mut [usize],
        visited: &mut usize,
        limit: usize,
        visit: &mut impl FnMut(&[usize]) -> bool,
    ) -> bool {
        if size == 1 {
            *visited += 1;
            let keep_going = visit(order);
            return keep_going && *visited < limit;
        }
        for index in 0..size {
            if !heap(size - 1, order, visited, limit, visit) {
                return false;
            }
            if size.is_multiple_of(2) {
                order.swap(index, size - 1);
            } else {
                order.swap(0, size - 1);
            }
        }
        true
    }
    heap(
        window_count,
        &mut order,
        &mut visited,
        LAYOUT_SEARCH_CANDIDATE_BUDGET,
        &mut visit,
    )
}

fn find_fitting_layout(
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    vertical: bool,
) -> bool {
    let count = sizes.len();
    let mut found = false;
    for_each_order(count, |order| {
        let layouts = shelf_layouts(order, sizes, area, vertical);
        if layouts.iter().any(|layout| !layout.overflow) {
            found = true;
            return false;
        }
        true
    });
    found
}

fn layout_fits(sizes: &[Size<i32, Logical>], area: Rectangle<i32, Logical>) -> bool {
    let vertical = use_vertical_shelves(sizes, area);
    if find_fitting_layout(sizes, area, vertical) {
        return true;
    }
    find_fitting_layout(sizes, area, !vertical)
}

fn current_order_ids(ids: &[u64], previous: Option<&LayoutHistory>) -> Vec<u64> {
    match previous {
        Some(history) if !history.order.is_empty() => history.order.clone(),
        _ => ids.to_vec(),
    }
}

fn preserving_order(ids: &[u64], previous: Option<&LayoutHistory>) -> Option<Vec<usize>> {
    let history = previous?;
    if history.order.is_empty() {
        return None;
    }
    let mut order: Vec<usize> = Vec::new();
    for id in &history.order {
        if let Some(index) = ids.iter().position(|candidate| candidate == id)
            && !order.contains(&index)
        {
            order.push(index);
        }
    }
    if order.is_empty() {
        return None;
    }
    for index in 0..ids.len() {
        if !order.contains(&index) {
            order.push(index);
        }
    }
    Some(order)
}

fn position_stability_bonus(
    layout: &Layout,
    ids: &[u64],
    area: Rectangle<i32, Logical>,
    previous: Option<&LayoutHistory>,
) -> f64 {
    let Some(history) = previous else {
        return 0.0;
    };
    let mut total = 0.0;
    let mut count = 0usize;
    for (index, id) in ids.iter().enumerate() {
        let Some((_, center_x, center_y)) = history
            .centers
            .iter()
            .find(|(history_id, _, _)| history_id == id)
        else {
            continue;
        };
        let (x, y) = layout.center(index);
        total += (x - center_x).hypot(y - center_y);
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    let mean = total / count as f64;
    let max_diagonal = (area.size.w as f64).hypot(area.size.h as f64);
    (1.0 - (mean / max_diagonal).min(1.0)) * POSITION_STABILITY_WEIGHT
}

fn co_membership_pairs(groups: &[Vec<u64>]) -> Vec<(u64, u64)> {
    let mut pairs = Vec::new();
    for group in groups {
        let mut ids = group.clone();
        ids.sort_unstable();
        for first in 0..ids.len() {
            for second in first + 1..ids.len() {
                pairs.push((ids[first], ids[second]));
            }
        }
    }
    pairs
}

fn group_stability_bonus(layout: &Layout, ids: &[u64], previous: Option<&LayoutHistory>) -> f64 {
    let Some(history) = previous else {
        return 0.0;
    };
    if history.groups.is_empty() {
        return 0.0;
    }
    let tracked: Vec<u64> = history.groups.iter().flatten().copied().collect();
    let groups: Vec<Vec<u64>> = layout
        .levels
        .iter()
        .map(|level| {
            level
                .rows
                .iter()
                .flat_map(|row| row.windows.iter())
                .filter_map(|index| ids.get(*index).copied())
                .filter(|id| tracked.contains(id))
                .collect()
        })
        .collect();
    let alive: Vec<u64> = groups.iter().flatten().copied().collect();
    if alive.len() < 2 {
        return 0.0;
    }
    let previous_pairs: Vec<(u64, u64)> = co_membership_pairs(&history.groups)
        .into_iter()
        .filter(|(first, second)| alive.contains(first) && alive.contains(second))
        .collect();
    let now_pairs = co_membership_pairs(&groups);
    let mut changed = 0usize;
    for pair in &previous_pairs {
        if !now_pairs.contains(pair) {
            changed += 1;
        }
    }
    for pair in &now_pairs {
        if !previous_pairs.contains(pair) {
            changed += 1;
        }
    }
    let total_pairs = alive.len() * (alive.len() - 1) / 2;
    if total_pairs == 0 {
        return 0.0;
    }
    (1.0 - (changed as f64 / total_pairs as f64).min(1.0)) * GROUP_STABILITY_WEIGHT
}

fn mean_displacement(
    layout: &Layout,
    ids: &[u64],
    previous: &LayoutHistory,
    mirror: Option<(bool, bool)>,
    area: Rectangle<i32, Logical>,
) -> Option<f64> {
    let center_x = 2.0 * area.loc.x as f64 + area.size.w as f64;
    let center_y = 2.0 * area.loc.y as f64 + area.size.h as f64;
    let mut total = 0.0;
    let mut count = 0usize;
    for (index, id) in ids.iter().enumerate() {
        let Some((_, previous_x, previous_y)) = previous
            .centers
            .iter()
            .find(|(history_id, _, _)| history_id == id)
        else {
            continue;
        };
        let (mut x, mut y) = layout.center(index);
        if let Some((flip_x, flip_y)) = mirror {
            if flip_x {
                x = center_x - x;
            }
            if flip_y {
                y = center_y - y;
            }
        }
        total += (x - previous_x).hypot(y - previous_y);
        count += 1;
    }
    match count > 0 {
        true => Some(total / count as f64),
        false => None,
    }
}

fn reflect_layout(layout: &mut Layout, area: Rectangle<i32, Logical>, flip: (bool, bool)) {
    let mirror = |on: bool, start: i32, extent: i32, position: i32, size: i32| match on {
        true => 2 * start + extent - position - size,
        false => position,
    };
    for region in layout.regions.iter_mut().flatten() {
        if flip.0 {
            region.loc.x = mirror(true, area.loc.x, area.size.w, region.loc.x, region.size.w);
        }
        if flip.1 {
            region.loc.y = mirror(true, area.loc.y, area.size.h, region.loc.y, region.size.h);
        }
    }
    for level in &mut layout.levels {
        if flip.0 {
            level.x = mirror(true, area.loc.x, area.size.w, level.x, level.width);
        }
        if flip.1 {
            level.y = mirror(true, area.loc.y, area.size.h, level.y, level.height);
        }
    }
}

fn closest_reflection(
    mut layout: Layout,
    ids: &[u64],
    area: Rectangle<i32, Logical>,
    previous: Option<&LayoutHistory>,
) -> Layout {
    let Some(history) = previous else {
        return layout;
    };
    let Some(base) = mean_displacement(&layout, ids, history, None, area) else {
        return layout;
    };
    let mut best = base - LAYOUT_REFLECTION_MIN_GAIN_PX;
    let mut pick: Option<(bool, bool)> = None;
    for mirror in [(true, false), (false, true), (true, true)] {
        if let Some(displacement) = mean_displacement(&layout, ids, history, Some(mirror), area)
            && displacement < best
        {
            best = displacement;
            pick = Some(mirror);
        }
    }
    if let Some(flip) = pick {
        reflect_layout(&mut layout, area, flip);
    }
    layout
}

fn search_layout(
    sizes: &[Size<i32, Logical>],
    ids: &[u64],
    area: Rectangle<i32, Logical>,
    vertical: bool,
    previous: Option<&LayoutHistory>,
) -> Option<RankedCandidate> {
    let count = sizes.len();
    let current_ids = current_order_ids(ids, previous);
    let preserving = preserving_order(ids, previous);
    let settling = previous.is_some_and(|history| {
        history.centers.len() == count
            && ids.iter().all(|id| {
                history
                    .centers
                    .iter()
                    .any(|(history_id, _, _)| history_id == id)
            })
    });
    let mut candidates: Vec<RankedCandidate> = Vec::new();
    let mut evaluated = 0usize;
    let mut accepting = true;
    let visit_order = |order: &[usize],
                       candidates: &mut Vec<RankedCandidate>,
                       evaluated: &mut usize,
                       accepting: &mut bool| {
        if !*accepting {
            return;
        }
        let layouts = shelf_layouts(order, sizes, area, vertical);
        if !candidates.is_empty() && *evaluated + layouts.len() > LAYOUT_SEARCH_CANDIDATE_BUDGET {
            *accepting = false;
            return;
        }
        let order_ids: Vec<u64> = order.iter().map(|index| ids[*index]).collect();
        let same_order = order_ids == current_ids;
        for layout in layouts {
            *evaluated += 1;
            let position = position_stability_bonus(&layout, ids, area, previous);
            let group = group_stability_bonus(&layout, ids, previous);
            candidates.push(RankedCandidate {
                order: order.to_vec(),
                score: layout_score(&layout, area),
                layout,
                position,
                group,
                same_order,
            });
        }
    };
    if let Some(order) = &preserving {
        visit_order(order, &mut candidates, &mut evaluated, &mut accepting);
    }
    if accepting {
        for_each_order(count, |order| {
            if preserving.as_deref() == Some(order) {
                return true;
            }
            visit_order(order, &mut candidates, &mut evaluated, &mut accepting);
            accepting
        });
    }
    if candidates.is_empty() {
        return None;
    }
    let fitting: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| !candidate.layout.overflow)
        .map(|(index, _)| index)
        .collect();
    let pool: Vec<usize> = match fitting.is_empty() {
        true => (0..candidates.len()).collect(),
        false => fitting,
    };
    let mut finalists: Vec<usize> = match settling {
        true => pool
            .iter()
            .copied()
            .filter(|index| candidates[*index].score.is_some())
            .collect(),
        false => {
            let tightest = pool
                .iter()
                .filter_map(|index| candidates[*index].score.as_ref().map(|score| score.density))
                .fold(f64::INFINITY, f64::min);
            pool.iter()
                .copied()
                .filter(|index| {
                    candidates[*index]
                        .score
                        .as_ref()
                        .is_none_or(|score| score.density <= tightest + 1e-12)
                })
                .collect()
        }
    };
    if finalists.is_empty() {
        finalists = pool;
    }
    let mut best_index = finalists[0];
    for index in finalists.into_iter().skip(1) {
        if beats_candidate(&candidates[index], &candidates[best_index]) {
            best_index = index;
        }
    }
    let winner = candidates.swap_remove(best_index);
    let layout = closest_reflection(winner.layout.clone(), ids, area, previous);
    Some(RankedCandidate { layout, ..winner })
}

fn beats_candidate(candidate: &RankedCandidate, best: &RankedCandidate) -> bool {
    if candidate.position != best.position {
        return candidate.position > best.position;
    }
    if candidate.group != best.group {
        return candidate.group > best.group;
    }
    if candidate.same_order != best.same_order {
        return candidate.same_order;
    }
    match (&candidate.score, &best.score) {
        (Some(candidate_score), Some(best_score)) => {
            if candidate_score.mean_pair != best_score.mean_pair {
                return candidate_score.mean_pair < best_score.mean_pair;
            }
            candidate_score.centralization > best_score.centralization
        }
        _ => false,
    }
}

fn place_layout(
    sizes: &[Size<i32, Logical>],
    ids: &[u64],
    area: Rectangle<i32, Logical>,
    previous: Option<&LayoutHistory>,
) -> Option<(Layout, Vec<usize>)> {
    let vertical = use_vertical_shelves(sizes, area);
    let primary = search_layout(sizes, ids, area, vertical, previous)?;
    if !primary.layout.overflow {
        return Some((primary.layout, primary.order));
    }
    let opposite = search_layout(sizes, ids, area, !vertical, previous);
    match opposite {
        Some(candidate) if !candidate.layout.overflow => Some((candidate.layout, candidate.order)),
        _ => Some((primary.layout, primary.order)),
    }
}
