//! Sizes the user sets: the lines the layout draws between tiled children,
//! moved by a drag or a key, and a float's edges, stretched. Pure.

use std::num::NonZeroU16;

use wire::Path;

use crate::arrange::{
    Arrangement, Direction, LEAST_FLOAT, NUDGE_COLS, NUDGE_ROWS, Split, Weight, trail,
};
use crate::layout::{Area, MIN_COLS, MIN_ROWS, cells, fit, placed, shares};

/// A line the layout draws between two neighbouring children of a split.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    /// The child indices from the root split down to the split it divides.
    pub split: Vec<usize>,
    /// The child before the line; the next child is after it.
    pub after: usize,
    /// Whether it divides an `Across`, so it runs down a column; else it
    /// divides a `Down` and runs along a row.
    pub across: bool,
    /// The column, or row, it is drawn on: the last of the child before it.
    pub at: u16,
    /// Its first row, or column.
    pub from: u16,
    /// How many rows, or columns, it runs.
    pub len: u16,
}

/// The sides of a float's border a drag holds: one, or two at a corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    /// The top border.
    pub top: bool,
    /// The bottom border.
    pub bottom: bool,
    /// The left border.
    pub left: bool,
    /// The right border.
    pub right: bool,
}

/// A split's children, with whether they lie across.
fn parts(split: &Split) -> Option<(bool, &[(Weight, Split)])> {
    match split {
        Split::Pane(_) => None,
        Split::Across(children) => Some((true, children)),
        Split::Down(children) => Some((false, children)),
    }
}

/// An area's first cell and its cells, across or down.
fn span(area: Area, across: bool) -> (u16, u16) {
    if across {
        (area.col, area.cols.get())
    } else {
        (area.row, area.rows.get())
    }
}

/// The fewest cells a pane is laid out in, across or down.
fn least_pane(across: bool) -> u16 {
    if across { MIN_COLS } else { MIN_ROWS }
}

/// The areas of the `children` that `area` draws, as the layout tiles them.
fn child_areas(children: &[(Weight, Split)], across: bool, area: Area) -> Vec<Area> {
    let (start, total) = span(area, across);
    shares(total, children, least_pane(across))
        .into_iter()
        .map(|(at, size)| {
            if across {
                Area {
                    col: start + at,
                    cols: cells(size),
                    ..area
                }
            } else {
                Area {
                    row: start + at,
                    rows: cells(size),
                    ..area
                }
            }
        })
        .collect()
}

/// Every line the layout draws between tiled children of `arrangement`, as
/// laid out in `area`, outer splits first. `arrangement` is the one laid out:
/// settled to the processes drawn.
pub fn edges(arrangement: &Arrangement, area: Area) -> Vec<Edge> {
    let mut found = Vec::new();
    if let Some(split) = &arrangement.tiled {
        collect(split, area, &mut Vec::new(), &mut found);
    }
    found
}

fn collect(split: &Split, area: Area, trail: &mut Vec<usize>, found: &mut Vec<Edge>) {
    let Some((across, children)) = parts(split) else {
        return;
    };
    let areas = child_areas(children, across, area);
    let (from, len) = span(area, !across);
    for (after, child) in areas.iter().enumerate().take(areas.len().saturating_sub(1)) {
        let (start, size) = span(*child, across);
        found.push(Edge {
            split: trail.clone(),
            after,
            across,
            at: start + size - 1,
            from,
            len,
        });
    }
    for (at, ((_, child), child_area)) in children.iter().zip(&areas).enumerate() {
        trail.push(at);
        collect(child, *child_area, trail, found);
        trail.pop();
    }
}

/// The split `trail` leads to from `split`, with its area.
fn split_at<'a>(split: &'a Split, trail: &[usize], area: Area) -> Option<(&'a Split, Area)> {
    let Some((at, rest)) = trail.split_first() else {
        return Some((split, area));
    };
    let (across, children) = parts(split)?;
    let child_area = *child_areas(children, across, area).get(*at)?;
    split_at(&children.get(*at)?.1, rest, child_area)
}

/// The children of the split `trail` leads to from `split`.
fn children_mut<'a>(split: &'a mut Split, trail: &[usize]) -> Option<&'a mut Vec<(Weight, Split)>> {
    let children = match split {
        Split::Pane(_) => return None,
        Split::Across(children) | Split::Down(children) => children,
    };
    match trail.split_first() {
        None => Some(children),
        Some((at, rest)) => children_mut(&mut children.get_mut(*at)?.1, rest),
    }
}

/// The fewest cells, across or down, in which `split` draws every pane in it:
/// a pane's minimum; along a split of that kind, enough that each child's
/// share by weight holds what it needs; across one of the other kind, what its
/// neediest child needs.
fn least(split: &Split, across: bool) -> u16 {
    let Some((kind, children)) = parts(split) else {
        return least_pane(across);
    };
    if kind != across {
        return children
            .iter()
            .map(|(_, child)| least(child, across))
            .max()
            .unwrap_or(0);
    }
    let sum: u64 = children.iter().map(|(w, _)| u64::from(w.get())).sum();
    let needed = children
        .iter()
        .map(|(weight, child)| {
            (u64::from(least(child, across)) * sum).div_ceil(u64::from(weight.get()))
        })
        .max()
        .unwrap_or(0);
    u16::try_from(needed).unwrap_or(u16::MAX)
}

/// `arrangement` with the line `edge` moved to column or row `to`, as near as
/// the panes on each side allow: neither gets less than it needs to draw
/// every pane in it, or than it has, if that is less. The split's weights
/// become its children's sizes in cells, so it draws to the cell here and in
/// proportion on any other screen; a child it leaves out for room takes
/// `left_out_weight`.
/// Unchanged when the line does not move.
pub fn drag(arrangement: &Arrangement, edge: &Edge, to: u16, area: Area) -> Arrangement {
    let unchanged = || arrangement.clone();
    let Some((split, split_area)) = arrangement
        .tiled
        .as_ref()
        .and_then(|root| split_at(root, &edge.split, area))
    else {
        return unchanged();
    };
    let Some((across, children)) = parts(split).filter(|(across, _)| *across == edge.across) else {
        return unchanged();
    };
    let (start, total) = span(split_area, across);
    let mut sizes: Vec<u16> = shares(total, children, least_pane(across))
        .into_iter()
        .map(|(_, size)| size)
        .collect();
    let (Some(&before), Some(&next)) = (sizes.get(edge.after), sizes.get(edge.after + 1)) else {
        return unchanged();
    };
    let first: u16 = sizes[..edge.after].iter().sum();
    let pair = before + next;
    let least_before = least(&children[edge.after].1, across).min(before);
    let least_next = least(&children[edge.after + 1].1, across).min(next);
    let want = to.saturating_sub(start + first).saturating_add(1);
    let size = want.clamp(least_before, pair - least_next);
    if size == before {
        return unchanged();
    }
    sizes[edge.after] = size;
    sizes[edge.after + 1] = pair - size;
    let mut changed = arrangement.clone();
    let Some(children) = changed
        .tiled
        .as_mut()
        .and_then(|root| children_mut(root, &edge.split))
    else {
        return unchanged();
    };
    let left_out = left_out_weight(&sizes, total, least_pane(across));
    for (at, (weight, _)) in children.iter_mut().enumerate() {
        *weight = sizes
            .get(at)
            .and_then(|size| Weight::new(*size))
            .unwrap_or(left_out);
    }
    changed
}

/// The weight a child left out for room takes beside drawn children of
/// `sizes` in cells, out of `total`, a pane needing `min`: their mean, so it
/// comes back where there is room, but under what would draw it here, so the
/// sizes just set stay as set. Its share beside them, `w·total / (total + w)`,
/// is under `min` exactly when `w·(total − min) < min·total`.
fn left_out_weight(sizes: &[u16], total: u16, min: u16) -> Weight {
    let count = u32::try_from(sizes.len()).unwrap_or(u32::MAX).max(1);
    let mean = u32::from(total) / count;
    let most = match u32::from(total).checked_sub(u32::from(min)) {
        Some(room) if room > 0 => (u32::from(min) * u32::from(total) - 1) / room,
        _ => mean,
    };
    u16::try_from(mean.min(most))
        .ok()
        .and_then(Weight::new)
        .unwrap_or(Weight::MIN)
}

/// `arrangement` with `pane` a step bigger or smaller by an arrow: for a tiled
/// pane, the line at its right or bottom, or at its left or top when it has
/// none there, of the nearest split along the arrow holding it, moved the way
/// the arrow points, 2 columns or 1 row; for a floating pane, its right or
/// bottom border so moved. Unchanged when nothing can move.
pub fn resize(
    arrangement: &Arrangement,
    pane: &Path,
    direction: Direction,
    area: Area,
) -> Arrangement {
    let across = matches!(direction, Direction::Left | Direction::Right);
    let step = if across { NUDGE_COLS } else { NUDGE_ROWS };
    let forward = matches!(direction, Direction::Right | Direction::Down);
    let moved = |at: u16| {
        if forward {
            at.saturating_add(step)
        } else {
            at.saturating_sub(step)
        }
    };
    if let Some(float) = arrangement.floating.iter().find(|f| f.path == *pane) {
        let inside = placed(float, area);
        let (bottom, right) = (
            inside.row + inside.rows.get(),
            inside.col + inside.cols.get(),
        );
        let (sides, row, col) = if across {
            (
                Sides {
                    right: true,
                    ..Sides::default()
                },
                bottom,
                moved(right),
            )
        } else {
            (
                Sides {
                    bottom: true,
                    ..Sides::default()
                },
                moved(bottom),
                right,
            )
        };
        return stretch(arrangement, pane, sides, row, col, area);
    }
    let Some(trail) = arrangement
        .tiled
        .as_ref()
        .and_then(|root| trail(root, pane))
    else {
        return arrangement.clone();
    };
    let lines = edges(arrangement, area);
    for depth in (0..trail.len()).rev() {
        let (split, child) = (&trail[..depth], trail[depth]);
        let line = |after: Option<usize>| {
            lines
                .iter()
                .find(|e| e.split == split && e.across == across && Some(e.after) == after)
        };
        if let Some(edge) = line(Some(child)).or_else(|| line(child.checked_sub(1))) {
            return drag(arrangement, edge, moved(edge.at), area);
        }
    }
    arrangement.clone()
}

/// `arrangement` with the floating `pane`'s border `sides` dragged to the
/// cell at `row` and `col`, from where `area` draws it: its inside never
/// under 3 by 3, or its size if less, and its border inside the tab. Only a
/// side that moves is stored; unchanged for a pane not floating.
pub fn stretch(
    arrangement: &Arrangement,
    pane: &Path,
    sides: Sides,
    row: u16,
    col: u16,
    area: Area,
) -> Arrangement {
    let mut changed = arrangement.clone();
    let Some(float) = changed.floating.iter_mut().find(|f| f.path == *pane) else {
        return changed;
    };
    let rel_row = row.saturating_sub(area.row);
    let rel_col = col.saturating_sub(area.col);
    if let Some((at, size)) = stretched(
        float.row,
        float.rows,
        area.rows,
        sides.top,
        sides.bottom,
        rel_row,
    ) {
        (float.row, float.rows) = (at, size);
    }
    if let Some((at, size)) = stretched(
        float.col,
        float.cols,
        area.cols,
        sides.left,
        sides.right,
        rel_col,
    ) {
        (float.col, float.cols) = (at, size);
    }
    changed
}

/// Along one side of a tab of `total` cells, a float's inside drawn from `at`
/// and `size` with its first border, if `start`, or its last, if `end`, moved
/// to cell `to`; none when it does not move.
fn stretched(
    at: u16,
    size: NonZeroU16,
    total: NonZeroU16,
    start: bool,
    end: bool,
    to: u16,
) -> Option<(u16, NonZeroU16)> {
    if !(start || end) || total.get() <= 2 {
        return None;
    }
    let (at, size) = fit(at, size, total);
    let least = LEAST_FLOAT.min(size.get());
    let (mut first, mut last) = (at, at + size.get());
    if start {
        first = to.saturating_add(1).clamp(1, last - least);
    }
    if end {
        last = to.clamp(first + least, total.get() - 1);
    }
    let moved = (first, cells(last - first));
    (moved != (at, size)).then_some(moved)
}
