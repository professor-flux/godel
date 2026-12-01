//! Sizes the user sets: the lines between tiled panes, moved by a drag or a
//! key, and a float's edges, stretched.

use std::num::NonZeroU16;

use mux::{
    Area, Arrangement, Direction, Edge, Float, MIN_COLS, MIN_ROWS, Ordered, Sides, Split, Weight,
    check, drag, edges, layout, resize, stretch,
};
use proptest::collection::vec;
use proptest::prelude::*;
use wire::Path;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn n(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value).expect("non-zero")
}

fn pane(text: &str) -> Split {
    Split::Pane(p(text))
}

fn weighted(children: Vec<(u16, Split)>) -> Vec<(Weight, Split)> {
    children.into_iter().map(|(w, c)| (n(w), c)).collect()
}

fn across(children: Vec<(u16, Split)>) -> Split {
    Split::Across(weighted(children))
}

fn down(children: Vec<(u16, Split)>) -> Split {
    Split::Down(weighted(children))
}

fn tiled(split: Split) -> Arrangement {
    Arrangement {
        tiled: Some(split),
        ..Arrangement::default()
    }
}

/// A tab's area of `rows` by `cols`, beside a panel and under a tab line.
fn tab(rows: u16, cols: u16) -> Area {
    Area {
        row: 1,
        col: 24,
        rows: n(rows),
        cols: n(cols),
    }
}

/// Every pane `arrangement` holds, in label order.
fn all(arrangement: &Arrangement) -> Ordered {
    fn walk(split: &Split, into: &mut Vec<(Path, String)>) {
        match split {
            Split::Pane(path) => into.push((path.clone(), path.to_string())),
            Split::Across(children) | Split::Down(children) => {
                for (_, child) in children {
                    walk(child, into);
                }
            }
        }
    }
    let mut paths = Vec::new();
    if let Some(split) = &arrangement.tiled {
        walk(split, &mut paths);
    }
    paths.extend(
        arrangement
            .floating
            .iter()
            .map(|f| (f.path.clone(), f.path.to_string())),
    );
    Ordered::by_label(paths)
}

/// Where `arrangement` draws `path` in `area`.
fn drawn(arrangement: &Arrangement, path: &str, area: Area) -> Option<Area> {
    layout(
        &Path::root(),
        None,
        Some(arrangement),
        &all(arrangement),
        area,
    )
    .drawn
    .into_iter()
    .find(|(q, _)| *q == p(path))
    .map(|(_, a)| a)
}

fn two() -> Arrangement {
    tiled(across(vec![(1, pane("/a")), (1, pane("/b"))]))
}

#[test]
fn every_line_drawn_is_an_edge() {
    let nested = tiled(across(vec![
        (1, pane("/a")),
        (1, down(vec![(1, pane("/b")), (1, pane("/c"))])),
    ]));
    assert_eq!(
        edges(&nested, tab(20, 100)),
        vec![
            Edge {
                split: vec![],
                after: 0,
                across: true,
                at: 24 + 49,
                from: 1,
                len: 20,
            },
            Edge {
                split: vec![1],
                after: 0,
                across: false,
                at: 1 + 9,
                from: 24 + 50,
                len: 50,
            },
        ]
    );
    assert_eq!(edges(&tiled(pane("/a")), tab(20, 100)), vec![]);
}

#[test]
fn a_drag_follows_the_mouse() {
    let area = tab(20, 100);
    let edge = edges(&two(), area).remove(0);
    for to in [24 + 30, 24 + 59, 24 + 70] {
        let dragged = drag(&two(), &edge, to, area);
        // The line is the last column of the pane before it.
        let a = drawn(&dragged, "/a", area).expect("drawn");
        assert_eq!(a.col + a.cols.get() - 1, to);
        assert_eq!(edges(&dragged, area)[0].at, to);
        let b = drawn(&dragged, "/b", area).expect("drawn");
        assert_eq!(b.col, to + 1);
        assert_eq!(b.col + b.cols.get(), 24 + 100);
    }
}

#[test]
fn a_drag_down_follows_the_mouse() {
    let area = tab(30, 100);
    let stacked = tiled(down(vec![(2, pane("/a")), (1, pane("/b"))]));
    let edge = edges(&stacked, area).remove(0);
    let dragged = drag(&stacked, &edge, 1 + 9, area);
    assert_eq!(drawn(&dragged, "/a", area).map(|a| a.rows.get()), Some(10));
    assert_eq!(drawn(&dragged, "/b", area).map(|a| a.rows.get()), Some(20));
}

#[test]
fn a_drag_stops_at_the_minimum() {
    let area = tab(20, 100);
    let edge = edges(&two(), area).remove(0);
    let left = drag(&two(), &edge, 0, area);
    assert_eq!(
        drawn(&left, "/a", area).map(|a| a.cols.get()),
        Some(MIN_COLS)
    );
    let right = drag(&two(), &edge, u16::MAX, area);
    assert_eq!(
        drawn(&right, "/b", area).map(|a| a.cols.get()),
        Some(MIN_COLS)
    );

    let stacked = tiled(down(vec![(1, pane("/a")), (1, pane("/b"))]));
    let edge = edges(&stacked, area).remove(0);
    let up = drag(&stacked, &edge, 0, area);
    assert_eq!(drawn(&up, "/a", area).map(|a| a.rows.get()), Some(MIN_ROWS));
}

#[test]
fn a_drag_keeps_room_for_every_pane_inside_a_child() {
    // `/b` and `/c` sit side by side under `/d`, so their column needs 40.
    let area = tab(20, 100);
    let nested = tiled(across(vec![
        (1, pane("/a")),
        (
            1,
            down(vec![
                (1, across(vec![(1, pane("/b")), (1, pane("/c"))])),
                (1, pane("/d")),
            ]),
        ),
    ]));
    let edge = edges(&nested, area).remove(0);
    let dragged = drag(&nested, &edge, u16::MAX, area);
    let laid = layout(&Path::root(), None, Some(&dragged), &all(&dragged), area);
    assert_eq!(laid.left, 0);
    assert_eq!(drawn(&dragged, "/a", area).map(|a| a.cols.get()), Some(60));
}

#[test]
fn a_drag_that_moves_nothing_changes_nothing() {
    // The weights stay as they were, so nothing is stored.
    let area = tab(20, 100);
    let edge = edges(&two(), area).remove(0);
    assert_eq!(drag(&two(), &edge, edge.at, area), two());
    assert_eq!(
        drag(&two(), &edge, 24, area),
        drag(&two(), &edge, 24 + 19, area)
    );
}

#[test]
fn sizes_set_are_weights_in_cells() {
    let area = tab(20, 100);
    let edge = edges(&two(), area).remove(0);
    let dragged = drag(&two(), &edge, 24 + 29, area);
    assert_eq!(
        dragged,
        tiled(across(vec![(30, pane("/a")), (70, pane("/b"))]))
    );
    // In proportion on another screen.
    assert_eq!(
        drawn(&dragged, "/a", tab(20, 200)).map(|a| a.cols.get()),
        Some(60)
    );
}

#[test]
fn a_child_left_out_takes_the_mean_size_and_comes_back_with_room() {
    // At 50 columns each third is 16, under 20, so `/c` is left out and
    // `/a` and `/b` get 25 each.
    let three = tiled(across(vec![
        (1, pane("/a")),
        (1, pane("/b")),
        (1, pane("/c")),
    ]));
    let narrow = tab(20, 50);
    assert_eq!(drawn(&three, "/c", narrow), None);
    let edge = edges(&three, narrow).remove(0);
    let dragged = drag(&three, &edge, 24 + 29, narrow);
    // The drawn sizes in cells, and their mean for the one left out.
    assert_eq!(
        dragged,
        tiled(across(vec![
            (30, pane("/a")),
            (20, pane("/b")),
            (25, pane("/c")),
        ]))
    );
    // Here the line is where the mouse left it, and `/c` still out.
    assert_eq!(
        drawn(&dragged, "/a", narrow).map(|a| a.cols.get()),
        Some(30)
    );
    assert_eq!(drawn(&dragged, "/c", narrow), None);
    // On a wider screen `/c` comes back, in proportion.
    let wide = tab(20, 200);
    assert_eq!(drawn(&dragged, "/a", wide).map(|a| a.cols.get()), Some(80));
    assert_eq!(drawn(&dragged, "/c", wide).map(|a| a.cols.get()), Some(67));
}

#[test]
fn a_split_dragged_with_a_child_left_out_can_still_shrink() {
    // The three dragged at 50 columns, inside a child of an outer split: the
    // outer line can take that child down to what draws its three panes.
    let three = tiled(across(vec![
        (1, pane("/a")),
        (1, pane("/b")),
        (1, pane("/c")),
    ]));
    let narrow = tab(20, 50);
    let edge = edges(&three, narrow).remove(0);
    let Some(inner) = drag(&three, &edge, 24 + 29, narrow).tiled else {
        panic!("tiled");
    };
    let outer = tiled(across(vec![
        (1, pane("/x")),
        (1, down(vec![(1, inner), (1, pane("/y"))])),
    ]));
    let area = tab(20, 250);
    let line = edges(&outer, area).remove(0);
    let shrunk = drag(&outer, &line, 24 + 249, area);
    assert_eq!(drawn(&shrunk, "/y", area).map(|a| a.cols.get()), Some(75));
    assert!(drawn(&shrunk, "/c", area).is_some());
}

#[test]
fn a_child_left_out_stays_out_on_the_screen_dragged() {
    // `/c` is out only for its small weight; the mean of the drawn sizes
    // would bring it back here, so it takes the most that keeps it out.
    let lopsided = tiled(across(vec![
        (20, pane("/a")),
        (20, pane("/b")),
        (1, pane("/c")),
    ]));
    let area = tab(20, 100);
    assert_eq!(drawn(&lopsided, "/c", area), None);
    let edge = edges(&lopsided, area).remove(0);
    let dragged = drag(&lopsided, &edge, 24 + 51, area);
    assert_eq!(drawn(&dragged, "/a", area).map(|a| a.cols.get()), Some(52));
    assert_eq!(drawn(&dragged, "/c", area), None);
    assert_eq!(
        dragged,
        tiled(across(vec![
            (52, pane("/a")),
            (48, pane("/b")),
            (24, pane("/c")),
        ]))
    );
    assert!(drawn(&dragged, "/c", tab(20, 200)).is_some());
}

#[test]
fn a_key_moves_the_line_the_way_the_arrow_points() {
    let area = tab(20, 100);
    let cols = |arrangement: &Arrangement| drawn(arrangement, "/a", area).map(|a| a.cols.get());
    // The line at `/a`'s right.
    assert_eq!(
        cols(&resize(&two(), &p("/a"), Direction::Right, area)),
        Some(52)
    );
    assert_eq!(
        cols(&resize(&two(), &p("/a"), Direction::Left, area)),
        Some(48)
    );
    // `/b` has none at its right: the line at its left.
    assert_eq!(
        cols(&resize(&two(), &p("/b"), Direction::Right, area)),
        Some(52)
    );
    assert_eq!(
        cols(&resize(&two(), &p("/b"), Direction::Left, area)),
        Some(48)
    );
    // No split runs up and down.
    assert_eq!(resize(&two(), &p("/a"), Direction::Up, area), two());
    assert_eq!(resize(&two(), &p("/absent"), Direction::Right, area), two());
}

#[test]
fn a_key_moves_the_nearest_line_of_its_axis() {
    let area = tab(20, 100);
    let nested = tiled(across(vec![
        (1, pane("/a")),
        (1, down(vec![(1, pane("/b")), (1, pane("/c"))])),
    ]));
    let grown = resize(&nested, &p("/b"), Direction::Down, area);
    assert_eq!(drawn(&grown, "/b", area).map(|a| a.rows.get()), Some(11));
    let wider = resize(&nested, &p("/c"), Direction::Left, area);
    assert_eq!(drawn(&wider, "/c", area).map(|a| a.cols.get()), Some(52));
}

fn floating(row: u16, col: u16, rows: u16, cols: u16) -> Arrangement {
    Arrangement {
        floating: vec![Float {
            path: p("/f"),
            row,
            col,
            rows: n(rows),
            cols: n(cols),
        }],
        ..tiled(pane("/a"))
    }
}

const RIGHT: Sides = Sides {
    top: false,
    bottom: false,
    left: false,
    right: true,
};

const TOP_LEFT: Sides = Sides {
    top: true,
    bottom: false,
    left: true,
    right: false,
};

#[test]
fn a_float_stretches_by_its_edge_or_corner() {
    let area = tab(40, 100);
    // Its inside is rows 5..15 and columns 10..40 of the tab; its right
    // border is column 40.
    let from = floating(5, 10, 10, 30);
    assert_eq!(
        stretch(&from, &p("/f"), RIGHT, 1 + 7, 24 + 50, area),
        floating(5, 10, 10, 40)
    );
    // The top-left corner's border cell goes where the mouse is.
    assert_eq!(
        stretch(&from, &p("/f"), TOP_LEFT, 1 + 2, 24 + 4, area),
        floating(3, 5, 12, 35)
    );
}

#[test]
fn a_float_stays_three_by_three_and_inside_its_tab() {
    let area = tab(40, 100);
    let from = floating(5, 10, 10, 30);
    assert_eq!(
        stretch(&from, &p("/f"), RIGHT, 1, 0, area),
        floating(5, 10, 10, 3)
    );
    assert_eq!(
        stretch(&from, &p("/f"), RIGHT, 1, u16::MAX, area),
        floating(5, 10, 10, 89)
    );
    assert_eq!(
        stretch(&from, &p("/f"), TOP_LEFT, 0, 0, area),
        floating(1, 1, 14, 39)
    );
    assert_eq!(stretch(&from, &p("/a"), RIGHT, 1, 0, area), from);
}

#[test]
fn a_key_moves_a_floats_right_or_bottom_border() {
    let area = tab(40, 100);
    let from = floating(5, 10, 10, 30);
    let sized = |direction| resize(&from, &p("/f"), direction, area);
    assert_eq!(sized(Direction::Right), floating(5, 10, 10, 32));
    assert_eq!(sized(Direction::Left), floating(5, 10, 10, 28));
    assert_eq!(sized(Direction::Down), floating(5, 10, 11, 30));
    assert_eq!(sized(Direction::Up), floating(5, 10, 9, 30));
}

/// The shape of a split, which a pass over it fills with distinct paths.
#[derive(Clone, Debug)]
enum Shape {
    Leaf,
    Node(Vec<(u16, Shape)>),
}

fn shape() -> impl Strategy<Value = Shape> {
    Just(Shape::Leaf).prop_recursive(3, 12, 3, |inner| {
        vec((1u16..200, inner), 2..=3).prop_map(Shape::Node)
    })
}

/// A normal split of `shape`: its kinds alternate by depth.
fn build(shape: &Shape, sideways: bool, count: &mut usize) -> Split {
    match shape {
        Shape::Leaf => {
            *count += 1;
            pane(&format!("/p{count}"))
        }
        Shape::Node(children) => {
            let children = children
                .iter()
                .map(|(w, child)| (*w, build(child, !sideways, count)))
                .collect();
            if sideways {
                across(children)
            } else {
                down(children)
            }
        }
    }
}

proptest! {
    #[test]
    fn no_drag_leaves_a_pane_out_or_breaks_the_arrangement(
        shape in shape(),
        sideways in any::<bool>(),
        rows in 5u16..60,
        cols in 20u16..240,
        pick in any::<prop::sample::Index>(),
        to in 0u16..300,
    ) {
        let arrangement = tiled(build(&shape, sideways, &mut 0));
        let area = tab(rows, cols);
        let lines = edges(&arrangement, area);
        prop_assume!(!lines.is_empty());
        let edge = pick.get(&lines);
        let dragged = drag(&arrangement, edge, to, area);
        prop_assert_eq!(check(&Path::root(), &dragged), Ok(()));
        let before = layout(&Path::root(), None, Some(&arrangement), &all(&arrangement), area);
        let after = layout(&Path::root(), None, Some(&dragged), &all(&dragged), area);
        // Every pane drawn before is drawn after: a drag leaves none out. One
        // left out in a child that gains room may come back.
        for (path, _) in &before.drawn {
            prop_assert!(
                after.drawn.iter().any(|(drawn, _)| drawn == path),
                "{} is left out", path
            );
        }
        prop_assert_eq!(all(&dragged), all(&arrangement));
    }
}
