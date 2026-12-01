//! The layout rule: where a tab's processes go in an area. Pure.

use std::num::NonZeroU16;

use wire::Path;

use crate::arrange::{Arrangement, Float, Split, Weight, panes, settle};
use crate::order::Ordered;

/// The fewest rows an area has, unless the tab's area has fewer: then each
/// area takes every row.
pub const MIN_ROWS: u16 = 5;
/// The fewest columns an area has, unless the tab's area has fewer: then only
/// the first top process is drawn, across every column.
pub const MIN_COLS: u16 = 20;
/// The cells a floating pane's border takes on each side.
const BORDER: u16 = 1;

/// A rectangle of terminal cells; never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    /// The first row.
    pub row: u16,
    /// The first column.
    pub col: u16,
    /// The height in rows.
    pub rows: NonZeroU16,
    /// The width in columns.
    pub cols: NonZeroU16,
}

/// Where processes go, and how many have no room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The processes drawn, each with its area, the floating ones last and
    /// bottom first.
    pub drawn: Vec<(Path, Area)>,
    /// How many of the last of `drawn` float, each area being the inside of
    /// its border.
    pub floating: usize,
    /// The processes at or below the tab that are left out.
    pub left: usize,
}

pub(crate) fn cells(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// Splits `total` into `n` equal parts, the remainder going to the last.
fn parts(total: u16, n: u16) -> impl Iterator<Item = (u16, u16)> {
    let each = total / n;
    (0..n).map(move |i| {
        let size = if i + 1 == n {
            total - each * (n - 1)
        } else {
            each
        };
        (each * i, size)
    })
}

/// The `processes` at or below `tab`, in label order.
pub(crate) fn members<'a>(tab: &Path, processes: &'a Ordered) -> Vec<&'a Path> {
    processes
        .paths()
        .iter()
        .filter(|p| p.is_at_or_below(tab))
        .collect()
}

/// Each top process among `members`, with the processes below it.
pub(crate) fn groups<'a>(members: &[&'a Path]) -> Vec<(&'a Path, Vec<&'a Path>)> {
    let tops = members
        .iter()
        .copied()
        .filter(|p| !members.iter().any(|q| p.is_below(q)));
    tops.map(|top| {
        let below = members
            .iter()
            .copied()
            .filter(|p| p.is_below(top))
            .collect();
        (top, below)
    })
    .collect()
}

/// The groups the default rule lays out: with `lead` among the `processes` at
/// or below `tab`, one group of the lead and the rest, those not below it
/// first, then those below it, each in label order; else each top process with
/// the processes below it.
pub(crate) fn grouped<'a>(
    tab: &Path,
    lead: Option<&Path>,
    processes: &'a Ordered,
) -> Vec<(&'a Path, Vec<&'a Path>)> {
    let members = members(tab, processes);
    let Some(lead) = lead.and_then(|lead| members.iter().copied().find(|p| *p == lead)) else {
        return groups(&members);
    };
    let others = members.iter().copied().filter(|p| !p.is_at_or_below(lead));
    let below = members.iter().copied().filter(|p| p.is_below(lead));
    vec![(lead, others.chain(below).collect())]
}

/// Lays out the `processes` at or below `tab` in `area`: by `arrangement`,
/// settled first, or by the default rule around `lead` if there is none.
pub fn layout(
    tab: &Path,
    lead: Option<&Path>,
    arrangement: Option<&Arrangement>,
    processes: &Ordered,
    area: Area,
) -> Layout {
    let Some(arrangement) = arrangement else {
        return by_default(tab, lead, processes, area);
    };
    let settled = settle(arrangement, tab, processes);
    let mut laid = Layout {
        drawn: Vec::new(),
        floating: settled.floating.len(),
        left: 0,
    };
    if let Some(split) = &settled.tiled {
        tile(split, area, &mut laid);
    }
    for float in &settled.floating {
        laid.drawn.push((float.path.clone(), placed(float, area)));
    }
    laid
}

/// Where `float` is drawn in `area`: what is stored, moved and shrunk to fit.
pub(crate) fn placed(float: &Float, area: Area) -> Area {
    let (row, rows) = fit(float.row, float.rows, area.rows);
    let (col, cols) = fit(float.col, float.cols, area.cols);
    Area {
        row: area.row.saturating_add(row),
        col: area.col.saturating_add(col),
        rows,
        cols,
    }
}

/// The offset and size a floating pane's inside takes along one side of an area
/// of `total` cells, wanting offset `at` and `size`, so that it and its border
/// lie in `total`. Too few cells for a border on both sides leaves it none.
pub(crate) fn fit(at: u16, size: NonZeroU16, total: NonZeroU16) -> (u16, NonZeroU16) {
    let total = total.get();
    let border = if total > 2 * BORDER { BORDER } else { 0 };
    let room = total - 2 * border;
    let size = size.get().min(room);
    (at.clamp(border, border + room - size), cells(size))
}

/// Lays out `split` in `area`.
fn tile(split: &Split, area: Area, laid: &mut Layout) {
    match split {
        Split::Pane(path) => laid.drawn.push((path.clone(), area)),
        Split::Across(children) => {
            let part = |at, size| Area {
                col: area.col + at,
                cols: cells(size),
                ..area
            };
            tile_children(children, area.cols.get(), MIN_COLS, part, laid);
        }
        Split::Down(children) => {
            let part = |at, size| Area {
                row: area.row + at,
                rows: cells(size),
                ..area
            };
            tile_children(children, area.rows.get(), MIN_ROWS, part, laid);
        }
    }
}

/// Lays out the `children` that fit in `total` cells at `min` each, in the area
/// `part` gives at an offset and size; the panes of the rest are left out.
fn tile_children(
    children: &[(Weight, Split)],
    total: u16,
    min: u16,
    part: impl Fn(u16, u16) -> Area,
    laid: &mut Layout,
) {
    let shares = shares(total, children, min);
    for ((_, child), &(at, size)) in children.iter().zip(&shares) {
        tile(child, part(at, size), laid);
    }
    for (_, child) in &children[shares.len()..] {
        let mut left = Vec::new();
        panes(child, &mut left);
        laid.left += left.len();
    }
}

/// Each child's offset and size in `total` cells: its nominal share,
/// `⌊weight × total / Σweights⌋`, the remainder going to the last. While a
/// child's nominal share is under `min` and more than one is left, the last
/// goes and the split runs again. Testing it before the remainder is the
/// default rule's test, so an adopted tab leaves out the same panes.
pub(crate) fn shares(total: u16, children: &[(Weight, Split)], min: u16) -> Vec<(u16, u16)> {
    let nominal = |kept: &[(Weight, Split)]| -> Vec<u16> {
        let sum: u64 = kept.iter().map(|(weight, _)| u64::from(weight.get())).sum();
        kept.iter()
            .map(|(weight, _)| {
                let share = u64::from(weight.get()) * u64::from(total) / sum.max(1);
                u16::try_from(share).unwrap_or(total)
            })
            .collect()
    };

    let mut kept = children;
    while kept.len() > 1 && nominal(kept).iter().any(|share| *share < min) {
        kept = &kept[..kept.len() - 1];
    }
    let sizes = nominal(kept);
    let mut at = 0;
    sizes
        .iter()
        .enumerate()
        .map(|(i, nominal)| {
            let size = if i + 1 == sizes.len() {
                total - at
            } else {
                *nominal
            };
            let share = (at, size);
            at += size;
            share
        })
        .collect()
}

/// The default rule: the top processes side by side, each with those below it
/// stacked at its right, or the lead with the rest stacked at its right.
fn by_default(tab: &Path, lead: Option<&Path>, processes: &Ordered, area: Area) -> Layout {
    let groups = grouped(tab, lead, processes);
    let members: usize = groups.iter().map(|(_, below)| below.len() + 1).sum();

    let mut drawn = Vec::new();
    let fit = (area.cols.get() / MIN_COLS).clamp(1, groups.len().max(1) as u16);
    for ((top, children), (dx, width)) in groups.iter().zip(parts(area.cols.get(), fit)) {
        let col = area.col + dx;
        let third = width / 3;
        if children.is_empty() || third < MIN_COLS {
            drawn.push((
                (*top).clone(),
                Area {
                    col,
                    cols: cells(width),
                    ..area
                },
            ));
            continue;
        }
        // Two thirds as a split of weights 2 and 1 divides, so `adopt` draws
        // the same to the cell.
        let top_width = u16::try_from(u32::from(width) * 2 / 3).unwrap_or(third * 2);
        drawn.push((
            (*top).clone(),
            Area {
                col,
                cols: cells(top_width),
                ..area
            },
        ));
        let k = (area.rows.get() / MIN_ROWS).clamp(1, children.len() as u16);
        for (child, (dy, height)) in children.iter().zip(parts(area.rows.get(), k)) {
            let at = Area {
                row: area.row + dy,
                col: col + top_width,
                rows: cells(height),
                cols: cells(width - top_width),
            };
            drawn.push(((*child).clone(), at));
        }
    }
    Layout {
        left: members - drawn.len(),
        drawn,
        floating: 0,
    }
}
