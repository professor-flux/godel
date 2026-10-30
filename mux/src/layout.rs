//! The layout rule: where a tab's processes go in an area. Pure.

use std::num::NonZeroU16;

use wire::Path;

/// The fewest rows an area has, unless the tab's area has fewer: then each
/// area takes every row.
pub const MIN_ROWS: u16 = 5;
/// The fewest columns an area has, unless the tab's area has fewer: then only
/// the first top process is drawn, across every column.
pub const MIN_COLS: u16 = 20;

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
    /// The processes drawn, each with its area.
    pub drawn: Vec<(Path, Area)>,
    /// The processes at or below the workspace that are left out.
    pub left: usize,
}

fn cells(n: u16) -> NonZeroU16 {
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

/// Lays out the `processes` at or below `workspace` in `area`.
pub fn layout(workspace: &Path, processes: &[Path], area: Area) -> Layout {
    let mut tab: Vec<&Path> = processes
        .iter()
        .filter(|p| p.is_at_or_below(workspace))
        .collect();
    tab.sort();
    tab.dedup();

    let tops: Vec<&Path> = tab
        .iter()
        .copied()
        .filter(|p| !tab.iter().any(|q| p.is_below(q)))
        .collect();
    let groups: Vec<(&Path, Vec<&Path>)> = tops
        .iter()
        .map(|&top| {
            let below = tab.iter().copied().filter(|p| p.is_below(top)).collect();
            (top, below)
        })
        .collect();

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
        let top_width = third * 2;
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
        left: tab.len() - drawn.len(),
        drawn,
    }
}
