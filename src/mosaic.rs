use smithay::utils::{Logical, Point, Rectangle, Size};

pub const WINDOW_SPACING: i32 = 8;
const MINIATURE_LONGEST_SIDE: i32 = 256;
const MIN_WINDOW_WIDTH: i32 = 400;
const MIN_WINDOW_HEIGHT: i32 = 300;
const MAX_WINDOWS_TRYING_EVERY_ROW_SPLIT: usize = 8;
const SHRINK_SEARCH_STEPS: u32 = 10;
const FULL_PREFERRED_SIZE: f64 = 1.0;
const SMALLEST_ALLOWED_SIZE: f64 = 0.0;

#[derive(Clone, Copy)]
pub struct WindowBounds {
    pub preferred: Size<i32, Logical>,
    pub client_minimum: Size<i32, Logical>,
}

pub struct MosaicCandidate {
    pub bounds: WindowBounds,
    pub last_used: u64,
}

pub struct MosaicPlacement {
    pub region: Rectangle<i32, Logical>,
    pub is_miniature: bool,
}

pub fn miniature_size(window_size: Size<i32, Logical>) -> Size<i32, Logical> {
    let longest_side = window_size.w.max(window_size.h).max(1);
    let scale = (MINIATURE_LONGEST_SIDE as f64 / longest_side as f64).min(1.0);
    let scaled = |length: i32| ((length as f64 * scale).round() as i32).max(1);
    (scaled(window_size.w), scaled(window_size.h)).into()
}

impl WindowBounds {
    fn as_miniature(&self) -> Self {
        let size = miniature_size(self.preferred);
        Self {
            preferred: size,
            client_minimum: size,
        }
    }

    fn size_at(&self, scale: f64, area: Size<i32, Logical>) -> Size<i32, Logical> {
        let minimum_width = self
            .client_minimum
            .w
            .max(MIN_WINDOW_WIDTH.min(self.preferred.w));
        let minimum_height = self
            .client_minimum
            .h
            .max(MIN_WINDOW_HEIGHT.min(self.preferred.h));
        let width = ((self.preferred.w as f64 * scale) as i32).max(minimum_width);
        let height = ((self.preferred.h as f64 * scale) as i32).max(minimum_height);
        (width.min(area.w), height.min(area.h)).into()
    }
}

pub fn allocate_mosaic(
    windows: &[WindowBounds],
    area: Rectangle<i32, Logical>,
) -> Option<Vec<Rectangle<i32, Logical>>> {
    let pack_at = |scale: f64| {
        let sizes: Vec<_> = windows
            .iter()
            .map(|window| window.size_at(scale, area.size))
            .collect();
        pack(&sizes, area)
    };
    if let Some(regions) = pack_at(FULL_PREFERRED_SIZE) {
        return Some(regions);
    }

    let mut largest_fitting_regions = pack_at(SMALLEST_ALLOWED_SIZE)?;
    let mut fitting_scale = SMALLEST_ALLOWED_SIZE;
    let mut overflowing_scale = FULL_PREFERRED_SIZE;
    for _ in 0..SHRINK_SEARCH_STEPS {
        let scale = (fitting_scale + overflowing_scale) / 2.0;
        match pack_at(scale) {
            Some(regions) => {
                largest_fitting_regions = regions;
                fitting_scale = scale;
            }
            None => overflowing_scale = scale,
        }
    }
    Some(largest_fitting_regions)
}

pub fn allocate_mosaic_with_miniatures(
    candidates: &[MosaicCandidate],
    area: Rectangle<i32, Logical>,
) -> Option<Vec<MosaicPlacement>> {
    let mut least_recent_first: Vec<usize> = (0..candidates.len()).collect();
    least_recent_first.sort_by_key(|index| candidates[*index].last_used);
    let most_miniatures = candidates.len().saturating_sub(1);

    (0..=most_miniatures).find_map(|miniature_count| {
        let miniatures = &least_recent_first[..miniature_count];
        let bounds: Vec<_> = candidates
            .iter()
            .enumerate()
            .map(|(index, candidate)| match miniatures.contains(&index) {
                true => candidate.bounds.as_miniature(),
                false => candidate.bounds,
            })
            .collect();
        let regions = allocate_mosaic(&bounds, area)?;
        Some(
            regions
                .into_iter()
                .enumerate()
                .map(|(index, region)| MosaicPlacement {
                    region,
                    is_miniature: miniatures.contains(&index),
                })
                .collect(),
        )
    })
}

fn pack(
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
) -> Option<Vec<Rectangle<i32, Logical>>> {
    let transposed_sizes: Vec<_> = sizes.iter().map(|size| transpose_size(*size)).collect();
    let transposed_area = Rectangle::new(transpose_point(area.loc), transpose_size(area.size));

    let row_layouts = row_splits(sizes.len())
        .into_iter()
        .filter_map(|row_lengths| place_in_rows(sizes, area, &row_lengths));
    let column_layouts = row_splits(sizes.len())
        .into_iter()
        .filter_map(|row_lengths| {
            let transposed = place_in_rows(&transposed_sizes, transposed_area, &row_lengths)?;
            Some(transposed.into_iter().map(transpose_rectangle).collect())
        });

    row_layouts
        .chain(column_layouts)
        .min_by(|first: &Vec<_>, second: &Vec<_>| {
            spread(first, area).total_cmp(&spread(second, area))
        })
}

fn transpose_size(size: Size<i32, Logical>) -> Size<i32, Logical> {
    (size.h, size.w).into()
}

fn transpose_point(point: Point<i32, Logical>) -> Point<i32, Logical> {
    (point.y, point.x).into()
}

fn transpose_rectangle(rectangle: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        transpose_point(rectangle.loc),
        transpose_size(rectangle.size),
    )
}

fn row_splits(window_count: usize) -> Vec<Vec<usize>> {
    if window_count == 0 {
        return vec![Vec::new()];
    }
    if window_count > MAX_WINDOWS_TRYING_EVERY_ROW_SPLIT {
        return (1..=window_count)
            .map(|row_count| even_row_split(window_count, row_count))
            .collect();
    }

    let gap_count = window_count - 1;
    (0..1_usize << gap_count)
        .map(|gaps_starting_a_new_row| {
            let mut row_lengths = vec![1];
            for gap in 0..gap_count {
                match gaps_starting_a_new_row & (1 << gap) != 0 {
                    true => row_lengths.push(1),
                    false => *row_lengths.last_mut().unwrap() += 1,
                }
            }
            row_lengths
        })
        .collect()
}

fn even_row_split(window_count: usize, row_count: usize) -> Vec<usize> {
    (0..row_count)
        .map(|row| window_count / row_count + usize::from(row < window_count % row_count))
        .collect()
}

fn place_in_rows(
    sizes: &[Size<i32, Logical>],
    area: Rectangle<i32, Logical>,
    row_lengths: &[usize],
) -> Option<Vec<Rectangle<i32, Logical>>> {
    let mut rows = Vec::new();
    let mut remaining_sizes = sizes;
    for row_length in row_lengths {
        let (row, rest) = remaining_sizes.split_at(*row_length);
        rows.push(row);
        remaining_sizes = rest;
    }

    let row_height = |row: &[Size<i32, Logical>]| row.iter().map(|size| size.h).max().unwrap_or(0);
    let row_width = |row: &[Size<i32, Logical>]| {
        row.iter().map(|size| size.w).sum::<i32>() + total_spacing(row.len())
    };
    let total_height =
        rows.iter().map(|row| row_height(row)).sum::<i32>() + total_spacing(rows.len());
    let every_row_fits = rows.iter().all(|row| row_width(row) <= area.size.w);
    if total_height > area.size.h || !every_row_fits {
        return None;
    }

    let mut regions = Vec::with_capacity(sizes.len());
    let mut row_y = area.loc.y + (area.size.h - total_height) / 2;
    for row in rows {
        let mut window_x = area.loc.x + (area.size.w - row_width(row)) / 2;
        for size in row {
            let window_y = row_y + (row_height(row) - size.h) / 2;
            regions.push(Rectangle::new((window_x, window_y).into(), *size));
            window_x += size.w + WINDOW_SPACING;
        }
        row_y += row_height(row) + WINDOW_SPACING;
    }
    Some(regions)
}

fn total_spacing(item_count: usize) -> i32 {
    item_count.saturating_sub(1) as i32 * WINDOW_SPACING
}

fn spread(regions: &[Rectangle<i32, Logical>], area: Rectangle<i32, Logical>) -> f64 {
    let centers: Vec<(f64, f64)> = regions
        .iter()
        .map(|region| {
            (
                (region.loc.x as f64 + region.size.w as f64 / 2.0) / area.size.w as f64,
                (region.loc.y as f64 + region.size.h as f64 / 2.0) / area.size.h as f64,
            )
        })
        .collect();

    let mut widest_distance: f64 = 0.0;
    for (index, first) in centers.iter().enumerate() {
        for second in &centers[index + 1..] {
            widest_distance = widest_distance.max((first.0 - second.0).hypot(first.1 - second.1));
        }
    }
    widest_distance
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(width: i32, height: i32, last_used: u64) -> MosaicCandidate {
        MosaicCandidate {
            bounds: WindowBounds {
                preferred: (width, height).into(),
                client_minimum: (width, height).into(),
            },
            last_used,
        }
    }

    fn miniatures(placements: &[MosaicPlacement]) -> Vec<bool> {
        placements
            .iter()
            .map(|placement| placement.is_miniature)
            .collect()
    }

    #[test]
    fn windows_that_fit_stay_windows() {
        let area = Rectangle::new((0, 0).into(), (1600, 900).into());
        let placements = allocate_mosaic_with_miniatures(
            &[candidate(700, 500, 1), candidate(700, 500, 2)],
            area,
        )
        .unwrap();
        assert_eq!(miniatures(&placements), [false, false]);
    }

    #[test]
    fn the_least_recently_used_window_becomes_a_miniature_first() {
        let area = Rectangle::new((0, 0).into(), (1600, 900).into());
        let placements = allocate_mosaic_with_miniatures(
            &[
                candidate(680, 800, 3),
                candidate(680, 800, 1),
                candidate(680, 800, 2),
            ],
            area,
        )
        .unwrap();
        assert_eq!(miniatures(&placements), [false, true, false]);
        assert_eq!(placements[1].region.size, Size::from((218, 256)));
    }

    #[test]
    fn the_most_recently_used_window_never_becomes_a_miniature() {
        let area = Rectangle::new((0, 0).into(), (1200, 900).into());
        let placements = allocate_mosaic_with_miniatures(
            &[candidate(900, 800, 1), candidate(900, 800, 2)],
            area,
        )
        .unwrap();
        assert_eq!(miniatures(&placements), [true, false]);
    }

    #[test]
    fn miniatures_keep_the_window_shape() {
        assert_eq!(miniature_size((1024, 512).into()), Size::from((256, 128)));
        assert_eq!(miniature_size((200, 100).into()), Size::from((200, 100)));
    }
}
