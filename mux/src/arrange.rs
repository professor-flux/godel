//! How a tab arranges its panes: the types, the one check that says an
//! arrangement is well formed, and the rules that make and keep one.

use std::collections::HashSet;
use std::num::NonZeroU16;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use wire::Path;

use crate::layout::{Area, cells, fit, grouped, members};
use crate::order::Ordered;
use crate::view::Refused;

/// A child's share of its split, relative to its siblings.
pub type Weight = NonZeroU16;

/// The fewest rows or columns a pane starts floating with.
pub(crate) const LEAST_FLOAT: u16 = 3;
/// How far a floating pane moves at a time: a cell is about twice as tall as
/// it is wide.
pub(crate) const NUDGE_ROWS: u16 = 1;
pub(crate) const NUDGE_COLS: u16 = 2;

/// The share of a top process with children.
const TOP: Weight = Weight::MIN.saturating_add(1);
/// The share of a top process with none, beside one with children: all three
/// of its group's.
const GROUP: Weight = Weight::MIN.saturating_add(2);

/// A tab's panes: those tiled, those floating over them, and those hidden.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Arrangement {
    /// The tiled panes, or none.
    pub tiled: Option<Split>,
    /// The floating panes, the last on top.
    pub floating: Vec<Float>,
    /// The panes kept out of sight.
    pub hidden: Vec<Path>,
}

/// How the tiled area is divided: a pane, or children side by side (`Across`)
/// or stacked (`Down`), each with its weight.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Split {
    /// One pane.
    Pane(Path),
    /// Children left to right.
    Across(Vec<(Weight, Split)>),
    /// Children top to bottom.
    Down(Vec<(Weight, Split)>),
}

/// A pane floating over the tiles, in a one-cell border, since panes have none
/// and it could not otherwise be told from what is under it. All four numbers
/// are of the inside, which is the process's size: the border lies around them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Float {
    /// The pane.
    pub path: Path,
    /// Rows from the top of the tab to the inside's first.
    pub row: u16,
    /// Columns from the left of the tab to the inside's first.
    pub col: u16,
    /// The inside's height in rows.
    pub rows: NonZeroU16,
    /// The inside's width in columns.
    pub cols: NonZeroU16,
}

/// A way a pane can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Toward the top.
    Up,
    /// Toward the bottom.
    Down,
    /// Toward the left.
    Left,
    /// Toward the right.
    Right,
}

impl Direction {
    /// The kind of split this direction runs along.
    fn axis(self) -> Axis {
        match self {
            Self::Up | Self::Down => Axis::Down,
            Self::Left | Self::Right => Axis::Across,
        }
    }

    /// Whether this direction runs toward a split's later children.
    fn forward(self) -> bool {
        matches!(self, Self::Down | Self::Right)
    }
}

/// Whether `arrangement` is well formed for the tab at `tab`: no path repeats
/// anywhere in it, every path is at or below the tab, and every split is
/// normal. A split is normal when `Across` and `Down` hold at least two
/// children and neither directly holds its own kind.
pub fn check(tab: &Path, arrangement: &Arrangement) -> Result<(), Refused> {
    if let Some(split) = &arrangement.tiled
        && !is_normal(split, None)
    {
        return Err(Refused::BadArrangement);
    }
    let mut seen = HashSet::new();
    let sound = paths(arrangement)
        .into_iter()
        .all(|path| path.is_at_or_below(tab) && seen.insert(path));
    if sound {
        Ok(())
    } else {
        Err(Refused::BadArrangement)
    }
}

/// The arrangement the default rule draws for the `processes` at or below
/// `tab` around `lead`: one top, or the lead, with the rest to its right, or
/// several tops side by side. Tops of which only some have children are flattened to stay normal,
/// each group keeping its three shares, so that tab's rounding differs from
/// the default's; no tab the levels allow is one.
pub fn adopt(tab: &Path, lead: Option<&Path>, processes: &Ordered) -> Arrangement {
    let groups = grouped(tab, lead, processes);
    let alone = if groups.iter().all(|(_, below)| below.is_empty()) {
        Weight::MIN
    } else {
        GROUP
    };
    let mut children = Vec::new();
    for (top, below) in groups {
        let top = Split::Pane(top.clone());
        if below.is_empty() {
            children.push((alone, top));
        } else {
            children.push((TOP, top));
            children.push((Weight::MIN, Split::Down(tiles(below))));
        }
    }
    Arrangement {
        tiled: normal(Split::Across(children)),
        ..Arrangement::default()
    }
}

/// `arrangement` for the `processes` at or below `tab` as they are now: paths
/// gone are dropped, and new ones tiled at the end of the root split, in label
/// order. A path hidden or floating is not new.
pub fn settle(arrangement: &Arrangement, tab: &Path, processes: &Ordered) -> Arrangement {
    let live = members(tab, processes);
    let placed = paths(arrangement);
    let new = live.iter().copied().filter(|path| !placed.contains(path));
    let kept = arrangement
        .tiled
        .as_ref()
        .and_then(|split| prune(split, &|path| live.contains(&path)));
    Arrangement {
        tiled: at_end(kept, new),
        floating: arrangement
            .floating
            .iter()
            .filter(|float| live.contains(&&float.path))
            .cloned()
            .collect(),
        hidden: arrangement
            .hidden
            .iter()
            .filter(|path| live.contains(path))
            .cloned()
            .collect(),
    }
}

/// `arrangement` with the tiled `pane` moved by `direction`: along its split it
/// swaps with its neighbour, across it leaves for the split's parent, and
/// across the root it joins a neighbour in a new split. Unchanged at an edge,
/// for a root pane, and for a pane not tiled.
pub fn move_pane(arrangement: &Arrangement, pane: &Path, direction: Direction) -> Arrangement {
    let tiled = arrangement
        .tiled
        .as_ref()
        .and_then(|root| moved(root.clone(), pane, direction));
    Arrangement {
        tiled: tiled.or_else(|| arrangement.tiled.clone()),
        ..arrangement.clone()
    }
}

impl Arrangement {
    /// Whether `path` has a place in it, tiled, floating or hidden.
    pub fn holds(&self, path: &Path) -> bool {
        paths(self).contains(&path)
    }
}

/// `arrangement` with `new` in every place `old` had, tiled, floating or
/// hidden; as it was when it holds `new` already, or does not hold `old`.
pub fn seat(arrangement: &Arrangement, old: &Path, new: &Path) -> Arrangement {
    let held = paths(arrangement);
    if !held.contains(&old) || held.contains(&new) {
        return arrangement.clone();
    }
    let put = |path: &Path| {
        if path == old {
            new.clone()
        } else {
            path.clone()
        }
    };
    Arrangement {
        tiled: arrangement.tiled.as_ref().map(|split| renamed(split, &put)),
        floating: arrangement
            .floating
            .iter()
            .map(|float| Float {
                path: put(&float.path),
                ..float.clone()
            })
            .collect(),
        hidden: arrangement.hidden.iter().map(put).collect(),
    }
}

/// `split` with each pane's path as `put` gives it.
fn renamed(split: &Split, put: &impl Fn(&Path) -> Path) -> Split {
    let each = |children: &[(Weight, Split)]| {
        children
            .iter()
            .map(|(weight, child)| (*weight, renamed(child, put)))
            .collect()
    };
    match split {
        Split::Pane(path) => Split::Pane(put(path)),
        Split::Across(children) => Split::Across(each(children)),
        Split::Down(children) => Split::Down(each(children)),
    }
}

/// `arrangement` with `pane` hidden, wherever it was.
pub fn hide(arrangement: &Arrangement, pane: &Path) -> Arrangement {
    let mut hidden = without(arrangement, pane);
    hidden.hidden.push(pane.clone());
    hidden
}

/// `arrangement` with `pane` floating last, wherever it was, at half of `area`,
/// centred, and never under 3 by 3.
pub fn float(arrangement: &Arrangement, pane: &Path, area: Area) -> Arrangement {
    let half = |total: NonZeroU16| {
        let size = (total.get() / 2).max(LEAST_FLOAT);
        (total.get().saturating_sub(size) / 2, size)
    };
    let (row, rows) = half(area.rows);
    let (col, cols) = half(area.cols);
    let mut floating = without(arrangement, pane);
    floating.floating.push(Float {
        path: pane.clone(),
        row,
        col,
        rows: cells(rows),
        cols: cells(cols),
    });
    floating
}

/// `arrangement` with `pane` tiled at the end of the root split, wherever it
/// was.
pub fn tile(arrangement: &Arrangement, pane: &Path) -> Arrangement {
    beside(arrangement, None, pane)
}

/// `arrangement` with the floating `pane` a step on from where `area` draws it,
/// and still inside. Unchanged at an edge and for a pane not floating, and only
/// the offset the step runs along is stored.
pub fn nudge(
    arrangement: &Arrangement,
    pane: &Path,
    direction: Direction,
    area: Area,
) -> Arrangement {
    let step = |at, size, total, by| {
        let (drawn, _) = fit(at, size, total);
        let stepped = if direction.forward() {
            drawn.saturating_add(by)
        } else {
            drawn.saturating_sub(by)
        };
        let (to, _) = fit(stepped, size, total);
        if to == drawn { at } else { to }
    };
    let mut nudged = arrangement.clone();
    if let Some(float) = nudged.floating.iter_mut().find(|f| f.path == *pane) {
        match direction.axis() {
            Axis::Down => float.row = step(float.row, float.rows, area.rows, NUDGE_ROWS),
            Axis::Across => float.col = step(float.col, float.cols, area.cols, NUDGE_COLS),
        }
    }
    nudged
}

/// `arrangement` with `new` tiled, wherever it was: after `focus` in its split,
/// or at the end of the root split if `focus` is the root or is not tiled; at
/// the mean weight of the split it joins.
pub fn beside(arrangement: &Arrangement, focus: Option<&Path>, new: &Path) -> Arrangement {
    let mut placed = without(arrangement, new);
    let root = placed.tiled.take();
    let after_focus = root
        .clone()
        .zip(focus)
        .and_then(|(root, focus)| after(root, focus, new));
    placed.tiled = after_focus.or_else(|| at_end(root, [new]));
    placed
}

/// `root` after the move of `pane`, normal; none if the move does nothing or
/// `pane` is not in it.
fn moved(mut root: Split, pane: &Path, direction: Direction) -> Option<Split> {
    let mut trail = trail(&root, pane)?;
    let at = trail.pop()?;
    let forward = direction.forward();
    let (axis, children) = children_at(&mut root, &trail)?;
    if axis == direction.axis() {
        let neighbour = if forward { at + 1 } else { at.checked_sub(1)? };
        children.get(neighbour)?;
        children.swap(at, neighbour);
    } else if let Some(split_at) = trail.pop() {
        children.remove(at);
        let (_, parent) = children_at(&mut root, &trail)?;
        let beside_split = split_at + usize::from(forward);
        let weight = mean(parent);
        parent.insert(beside_split, (weight, Split::Pane(pane.clone())));
    } else {
        children.remove(at);
        let (_, neighbour) = children.get_mut(at.saturating_sub(1))?;
        let joined = child(neighbour.clone());
        let leaving = child(Split::Pane(pane.clone()));
        let pair = if forward {
            vec![joined, leaving]
        } else {
            vec![leaving, joined]
        };
        *neighbour = direction.axis().split(pair);
    }
    normal(root)
}

/// `root` with `new` after `focus` in `focus`'s split; none if `focus` is the
/// root or is not in it.
fn after(mut root: Split, focus: &Path, new: &Path) -> Option<Split> {
    let mut trail = trail(&root, focus)?;
    let at = trail.pop()?;
    let (_, children) = children_at(&mut root, &trail)?;
    let weight = mean(children);
    children.insert(at + 1, (weight, Split::Pane(new.clone())));
    Some(root)
}

/// `root` with the panes `new` at the end of its split, each at the mean
/// weight of the children there before them, normal, wrapping `root` in
/// `Across` if it is a `Down` or a pane.
fn at_end<'a>(root: Option<Split>, new: impl IntoIterator<Item = &'a Path>) -> Option<Split> {
    let mut children = match root {
        Some(Split::Across(children)) => children,
        Some(root) => vec![child(root)],
        None => Vec::new(),
    };
    let weight = mean(&children);
    children.extend(
        new.into_iter()
            .map(|path| (weight, Split::Pane(path.clone()))),
    );
    normal(Split::Across(children))
}

/// The weight a pane joining `children` takes: their mean, rounded down, and
/// 1 when there are none. Where the user sized a split in cells, a pane of
/// weight 1 would get no room.
fn mean(children: &[(Weight, Split)]) -> Weight {
    let sum: u64 = children.iter().map(|(w, _)| u64::from(w.get())).sum();
    let count = u64::try_from(children.len()).unwrap_or(u64::MAX).max(1);
    u16::try_from(sum / count)
        .ok()
        .and_then(Weight::new)
        .unwrap_or(Weight::MIN)
}

/// `arrangement` with `pane` nowhere in it, normal.
fn without(arrangement: &Arrangement, pane: &Path) -> Arrangement {
    let others = |path: &Path| path != pane;
    Arrangement {
        tiled: arrangement
            .tiled
            .as_ref()
            .and_then(|split| prune(split, &others))
            .and_then(normal),
        floating: arrangement
            .floating
            .iter()
            .filter(|float| others(&float.path))
            .cloned()
            .collect(),
        hidden: arrangement
            .hidden
            .iter()
            .filter(|path| others(path))
            .cloned()
            .collect(),
    }
}

/// The child indices from `split` down to the tile of `pane`.
pub(crate) fn trail(split: &Split, pane: &Path) -> Option<Vec<usize>> {
    match split {
        Split::Pane(path) => (path == pane).then(Vec::new),
        Split::Across(children) | Split::Down(children) => {
            children.iter().enumerate().find_map(|(at, (_, child))| {
                let mut below = trail(child, pane)?;
                below.insert(0, at);
                Some(below)
            })
        }
    }
}

/// The axis and children of the split `trail` leads to from `split`; none if it
/// leads to a pane or nowhere.
fn children_at<'a>(
    split: &'a mut Split,
    trail: &[usize],
) -> Option<(Axis, &'a mut Vec<(Weight, Split)>)> {
    let (axis, children) = match split {
        Split::Pane(_) => return None,
        Split::Across(children) => (Axis::Across, children),
        Split::Down(children) => (Axis::Down, children),
    };
    match trail.split_first() {
        None => Some((axis, children)),
        Some((at, rest)) => children_at(&mut children.get_mut(*at)?.1, rest),
    }
}

/// `split` as a child of weight 1.
fn child(split: Split) -> (Weight, Split) {
    (Weight::MIN, split)
}

/// Each path as a pane of weight 1.
fn tiles<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<(Weight, Split)> {
    paths
        .into_iter()
        .map(|path| child(Split::Pane(path.clone())))
        .collect()
}

/// `split` with only the panes `keep` says, not yet normal; none if it is a
/// pane not kept.
fn prune(split: &Split, keep: &impl Fn(&Path) -> bool) -> Option<Split> {
    let kept = |children: &[(Weight, Split)]| {
        children
            .iter()
            .filter_map(|(weight, child)| Some((*weight, prune(child, keep)?)))
            .collect()
    };
    match split {
        Split::Pane(path) => keep(path).then(|| split.clone()),
        Split::Across(children) => Some(Split::Across(kept(children))),
        Split::Down(children) => Some(Split::Down(kept(children))),
    }
}

/// `split` made normal, or none if it holds no pane: a split with one child
/// left collapses to it, and that child takes the weight of the split it
/// replaces, so the space that split held stays put; a child of its parent's
/// kind is spliced in, its children keeping their own weights.
fn normal(split: Split) -> Option<Split> {
    let (axis, children) = match split {
        Split::Pane(_) => return Some(split),
        Split::Across(children) => (Axis::Across, children),
        Split::Down(children) => (Axis::Down, children),
    };
    let mut kept = Vec::new();
    for (weight, child) in children {
        match (axis, normal(child)) {
            (Axis::Across, Some(Split::Across(inner))) | (Axis::Down, Some(Split::Down(inner))) => {
                kept.extend(inner)
            }
            (_, Some(child)) => kept.push((weight, child)),
            (_, None) => {}
        }
    }
    if kept.len() > 1 {
        Some(axis.split(kept))
    } else {
        kept.pop().map(|(_, child)| child)
    }
}

/// The kind of split a child sits directly in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Across,
    Down,
}

impl Axis {
    /// A split of this kind holding `children`.
    fn split(self, children: Vec<(Weight, Split)>) -> Split {
        match self {
            Self::Across => Split::Across(children),
            Self::Down => Split::Down(children),
        }
    }
}

/// Whether `split` is normal, given the axis of the split holding it.
fn is_normal(split: &Split, parent: Option<Axis>) -> bool {
    let (axis, children) = match split {
        Split::Pane(_) => return true,
        Split::Across(children) => (Axis::Across, children),
        Split::Down(children) => (Axis::Down, children),
    };
    parent != Some(axis)
        && children.len() >= 2
        && children
            .iter()
            .all(|(_, child)| is_normal(child, Some(axis)))
}

/// Every path `arrangement` holds.
fn paths(arrangement: &Arrangement) -> Vec<&Path> {
    let mut paths = Vec::new();
    if let Some(split) = &arrangement.tiled {
        panes(split, &mut paths);
    }
    paths.extend(arrangement.floating.iter().map(|f| &f.path));
    paths.extend(&arrangement.hidden);
    paths
}

/// The panes of `split`, left to right and top to bottom.
pub(crate) fn panes<'a>(split: &'a Split, into: &mut Vec<&'a Path>) {
    match split {
        Split::Pane(path) => into.push(path),
        Split::Across(children) | Split::Down(children) => {
            for (_, child) in children {
                panes(child, into);
            }
        }
    }
}
