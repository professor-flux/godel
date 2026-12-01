//! The layout rule over examples and arbitrary trees and areas.

use std::num::NonZeroU16;

use mux::{
    Area, Arrangement, Float, Layout, MIN_COLS, MIN_ROWS, Ordered, Split, Weight, adopt, check,
    layout, settle,
};
use proptest::collection::vec;
use proptest::prelude::*;
use wire::Path;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

/// `paths` labelled by their last segment, so label order is the order of
/// their names.
fn o(paths: &[Path]) -> Ordered {
    Ordered::by_label(paths.iter().map(|path| {
        let name = path.segments().last().map_or("", |s| s.as_str());
        (path.clone(), name.to_string())
    }))
}

fn area(row: u16, col: u16, rows: u16, cols: u16) -> Area {
    Area {
        row,
        col,
        rows: NonZeroU16::new(rows).expect("rows"),
        cols: NonZeroU16::new(cols).expect("cols"),
    }
}

#[test]
fn the_example_seated_tab() {
    let procs = [
        p("/p/board"),
        p("/p/s"),
        p("/p/s/x"),
        p("/p/t"),
        p("/p/t/y"),
        p("/p/z"),
    ];
    let got = layout(
        &p("/p"),
        Some(&p("/p/s")),
        None,
        &o(&procs),
        area(0, 0, 40, 120),
    );
    // The other session, /p/t, is given but is not the lead; it and its own go
    // with the tab's, then the lead's own last.
    assert_eq!(
        got.drawn,
        vec![
            (p("/p/s"), area(0, 0, 40, 80)),
            (p("/p/board"), area(0, 80, 8, 40)),
            (p("/p/t"), area(8, 80, 8, 40)),
            (p("/p/t/y"), area(16, 80, 8, 40)),
            (p("/p/z"), area(24, 80, 8, 40)),
            (p("/p/s/x"), area(32, 80, 8, 40)),
        ]
    );
}

#[test]
fn one_process_takes_the_area() {
    let got = layout(&p("/p"), None, None, &o(&[p("/p")]), area(0, 0, 40, 120));
    assert_eq!(got.drawn, vec![(p("/p"), area(0, 0, 40, 120))]);
    assert_eq!(got.left, 0);
}

#[test]
fn the_example_tab() {
    let procs = [
        p("/proj/agent"),
        p("/proj/agent/tests"),
        p("/proj/agent/shell"),
        p("/proj/docs"),
    ];
    let got = layout(&p("/proj"), None, None, &o(&procs), area(0, 0, 40, 120));
    // label order: shell sorts before tests
    assert_eq!(
        got.drawn,
        vec![
            (p("/proj/agent"), area(0, 0, 40, 40)),
            (p("/proj/agent/shell"), area(0, 40, 20, 20)),
            (p("/proj/agent/tests"), area(20, 40, 20, 20)),
            (p("/proj/docs"), area(0, 60, 40, 60)),
        ]
    );
    assert_eq!(got.left, 0);
}

#[test]
fn too_small_still_draws_the_first() {
    let got = layout(
        &p("/"),
        None,
        None,
        &o(&[p("/a"), p("/b")]),
        area(0, 0, 3, 10),
    );
    assert_eq!(got.drawn, vec![(p("/a"), area(0, 0, 3, 10))]);
    assert_eq!(got.left, 1);
}

#[test]
fn exactly_twenty_columns_per_group() {
    let got = layout(
        &p("/"),
        None,
        None,
        &o(&[p("/a"), p("/b")]),
        area(0, 0, 10, 40),
    );
    assert_eq!(
        got.drawn,
        vec![
            (p("/a"), area(0, 0, 10, 20)),
            (p("/b"), area(0, 20, 10, 20))
        ]
    );
    assert_eq!(got.left, 0);
}

#[test]
fn the_remainder_goes_to_the_last() {
    let got = layout(
        &p("/"),
        None,
        None,
        &o(&[p("/a"), p("/b")]),
        area(0, 0, 10, 41),
    );
    assert_eq!(
        got.drawn,
        vec![
            (p("/a"), area(0, 0, 10, 20)),
            (p("/b"), area(0, 20, 10, 21))
        ]
    );
    let tall = layout(
        &p("/"),
        None,
        None,
        &o(&[p("/a"), p("/a/x"), p("/a/y")]),
        area(0, 0, 11, 60),
    );
    assert_eq!(tall.drawn[1].1, area(0, 40, 5, 20));
    assert_eq!(tall.drawn[2].1, area(5, 40, 6, 20));
}

#[test]
fn no_room_for_a_right_third() {
    let got = layout(
        &p("/"),
        None,
        None,
        &o(&[p("/a"), p("/a/x")]),
        area(0, 0, 10, 50),
    );
    assert_eq!(got.drawn, vec![(p("/a"), area(0, 0, 10, 50))]);
    assert_eq!(got.left, 1);
}

#[test]
fn no_process_draws_nothing() {
    let got = layout(&p("/w"), None, None, &o(&[p("/other")]), area(0, 0, 10, 50));
    assert!(got.drawn.is_empty());
    assert_eq!(got.left, 0);
}

fn weight(n: u16) -> Weight {
    NonZeroU16::new(n).expect("non-zero")
}

fn pane(text: &str) -> Split {
    Split::Pane(p(text))
}

fn tiled(split: Split) -> Arrangement {
    Arrangement {
        tiled: Some(split),
        ..Arrangement::default()
    }
}

fn weighted(children: Vec<(u16, Split)>) -> Vec<(Weight, Split)> {
    children
        .into_iter()
        .map(|(n, child)| (weight(n), child))
        .collect()
}

fn across(children: Vec<(u16, Split)>) -> Split {
    Split::Across(weighted(children))
}

fn down(children: Vec<(u16, Split)>) -> Split {
    Split::Down(weighted(children))
}

#[test]
fn weights_split_as_the_default_does() {
    let arrangement = tiled(across(vec![(2, pane("/s")), (1, pane("/s/a"))]));
    let got = layout(
        &p("/s"),
        None,
        Some(&arrangement),
        &o(&[p("/s"), p("/s/a")]),
        area(0, 0, 30, 125),
    );
    assert_eq!(
        got.drawn,
        vec![
            (p("/s"), area(0, 0, 30, 83)),
            (p("/s/a"), area(0, 83, 30, 42)),
        ]
    );
    assert_eq!(got.left, 0);
}

#[test]
fn weights_divide_in_proportion_on_any_screen() {
    // Weights in cells, as a resize stores them, set on a screen of 100.
    let arrangement = tiled(across(vec![(30, pane("/a")), (70, pane("/b"))]));
    let processes = o(&[p("/a"), p("/b")]);
    let on = |cols| {
        layout(
            &p("/"),
            None,
            Some(&arrangement),
            &processes,
            area(0, 0, 10, cols),
        )
    };
    for (cols, first) in [(100, 30), (150, 45), (80, 24)] {
        assert_eq!(
            on(cols).drawn,
            vec![
                (p("/a"), area(0, 0, 10, first)),
                (p("/b"), area(0, first, 10, cols - first)),
            ],
            "{cols} columns"
        );
    }
}

#[test]
fn a_dropped_child_counts_every_pane_in_it() {
    let arrangement = tiled(across(vec![
        (1, pane("/a")),
        (1, down(vec![(1, pane("/b")), (1, pane("/c"))])),
    ]));
    let got = layout(
        &p("/"),
        None,
        Some(&arrangement),
        &o(&[p("/a"), p("/b"), p("/c")]),
        area(0, 0, 30, 39),
    );
    assert_eq!(got.drawn, vec![(p("/a"), area(0, 0, 30, 39))]);
    assert_eq!(got.left, 2);
}

#[test]
fn the_nominal_size_leaves_a_child_out() {
    // A third of 58 or 59 is 19: the last child's remainder would reach 20 or
    // 21, and the default drops it all the same.
    let processes = [p("/s"), p("/s/a")];
    for cols in [58, 59] {
        let adopted = adopt(&p("/s"), None, &o(&processes));
        let got = layout(
            &p("/s"),
            None,
            Some(&adopted),
            &o(&processes),
            area(0, 0, 10, cols),
        );
        assert_eq!(got.drawn, vec![(p("/s"), area(0, 0, 10, cols))]);
        assert_eq!(got.left, 1);
    }
}

/// `/a` tiled, `/b` floating and `/c` hidden.
fn one_of_each() -> Arrangement {
    Arrangement {
        tiled: Some(pane("/a")),
        floating: vec![Float {
            path: p("/b"),
            row: 0,
            col: 0,
            rows: NonZeroU16::new(5).expect("rows"),
            cols: NonZeroU16::new(20).expect("cols"),
        }],
        hidden: vec![p("/c")],
    }
}

#[test]
fn hidden_and_floating_panes_are_not_tiled_or_counted() {
    let arrangement = one_of_each();
    let live = [p("/a"), p("/b"), p("/c")];
    let got = layout(
        &p("/"),
        None,
        Some(&arrangement),
        &o(&live),
        area(0, 0, 3, 10),
    );
    assert_eq!(
        got.drawn,
        vec![(p("/a"), area(0, 0, 3, 10)), (p("/b"), area(1, 1, 1, 8))]
    );
    assert_eq!(got.floating, 1);
    assert_eq!(got.left, 0);
    assert_eq!(settle(&arrangement, &p("/"), &o(&live)), arrangement);
}

/// `float` and nothing else.
fn floating(float: Float) -> Arrangement {
    Arrangement {
        floating: vec![float],
        ..Arrangement::default()
    }
}

#[test]
fn a_stored_float_is_unchanged_when_a_smaller_screen_moves_it() {
    let arrangement = floating(Float {
        path: p("/b"),
        row: 18,
        col: 60,
        rows: NonZeroU16::new(6).expect("rows"),
        cols: NonZeroU16::new(20).expect("cols"),
    });
    let live = [p("/b")];
    let drawn = |a| layout(&p("/"), None, Some(&arrangement), &o(&live), a).drawn;
    assert_eq!(
        drawn(area(0, 0, 40, 120)),
        vec![(p("/b"), area(18, 60, 6, 20))]
    );
    assert_eq!(
        drawn(area(1, 24, 10, 40)),
        vec![(p("/b"), area(4, 43, 6, 20))]
    );
    assert_eq!(settle(&arrangement, &p("/"), &o(&live)), arrangement);
}

#[test]
fn a_new_process_wraps_a_down_root() {
    let arrangement = tiled(down(vec![(1, pane("/a")), (1, pane("/b"))]));
    let got = settle(&arrangement, &p("/"), &o(&[p("/a"), p("/b"), p("/c")]));
    assert_eq!(
        got,
        tiled(across(vec![
            (1, down(vec![(1, pane("/a")), (1, pane("/b"))])),
            (1, pane("/c")),
        ]))
    );
}

#[test]
fn a_new_process_wraps_a_pane_root() {
    let got = settle(&tiled(pane("/a")), &p("/"), &o(&[p("/a"), p("/b")]));
    assert_eq!(got, tiled(across(vec![(1, pane("/a")), (1, pane("/b"))])));
}

#[test]
fn new_processes_join_an_across_root_in_label_order() {
    let arrangement = tiled(across(vec![(3, pane("/b")), (2, pane("/d"))]));
    let got = settle(
        &arrangement,
        &p("/"),
        &o(&[p("/c"), p("/b"), p("/a"), p("/d"), p("/c")]),
    );
    assert_eq!(
        got,
        tiled(across(vec![
            (3, pane("/b")),
            (2, pane("/d")),
            (2, pane("/a")),
            (2, pane("/c")),
        ]))
    );
}

#[test]
fn with_no_root_one_new_path_is_a_pane() {
    let empty = Arrangement::default();
    assert_eq!(settle(&empty, &p("/"), &o(&[p("/a")])), tiled(pane("/a")));
    assert_eq!(
        settle(&empty, &p("/"), &o(&[p("/b"), p("/a")])),
        tiled(across(vec![(1, pane("/a")), (1, pane("/b"))]))
    );
}

#[test]
fn settling_drops_the_gone_everywhere() {
    assert_eq!(
        settle(&one_of_each(), &p("/"), &o(&[])),
        Arrangement::default()
    );
}

#[test]
fn a_gone_pane_collapses_and_splices() {
    let arrangement = tiled(across(vec![
        (1, pane("/a")),
        (
            5,
            down(vec![
                (1, pane("/b")),
                (1, across(vec![(2, pane("/c")), (3, pane("/d"))])),
            ]),
        ),
    ]));
    let got = settle(&arrangement, &p("/"), &o(&[p("/a"), p("/c"), p("/d")]));
    assert_eq!(
        got,
        tiled(across(vec![
            (1, pane("/a")),
            (2, pane("/c")),
            (3, pane("/d")),
        ]))
    );
}

#[test]
fn adopting_nothing_is_empty() {
    assert_eq!(
        adopt(&p("/w"), None, &o(&[p("/other")])),
        Arrangement::default()
    );
}

#[test]
fn adopting_one_top() {
    assert_eq!(adopt(&p("/s"), None, &o(&[p("/s")])), tiled(pane("/s")));
    assert_eq!(
        adopt(&p("/s"), None, &o(&[p("/s"), p("/s/a")])),
        tiled(across(vec![(2, pane("/s")), (1, pane("/s/a"))]))
    );
    assert_eq!(
        adopt(&p("/s"), None, &o(&[p("/s"), p("/s/a"), p("/s/b")])),
        tiled(across(vec![
            (2, pane("/s")),
            (1, down(vec![(1, pane("/s/a")), (1, pane("/s/b"))])),
        ]))
    );
}

#[test]
fn adopting_several_plain_tops() {
    assert_eq!(
        adopt(&p("/"), None, &o(&[p("/b"), p("/a")])),
        tiled(across(vec![(1, pane("/a")), (1, pane("/b"))]))
    );
}

#[test]
fn adopting_tops_of_which_one_has_children_flattens() {
    // Each top keeps its three shares; flat, the rounding differs from the
    // default's 41/21/63. No tab the levels allow has this shape.
    let processes = [p("/a"), p("/a/x"), p("/b")];
    let adopted = adopt(&p("/"), None, &o(&processes));
    assert_eq!(
        adopted,
        tiled(across(vec![
            (2, pane("/a")),
            (1, pane("/a/x")),
            (3, pane("/b")),
        ]))
    );
    let got = layout(
        &p("/"),
        None,
        Some(&adopted),
        &o(&processes),
        area(0, 0, 10, 125),
    );
    let widths: Vec<u16> = got.drawn.iter().map(|(_, b)| b.cols.get()).collect();
    assert_eq!(widths, vec![41, 20, 64]);
}

fn path() -> impl Strategy<Value = Path> {
    vec(prop::sample::select(vec!["a", "b", "c"]), 0..=3)
        .prop_map(|segments| Path::new(segments).expect("a, b and c are segments"))
}

fn setup() -> impl Strategy<Value = (Path, Vec<Path>, Area)> {
    (path(), vec(path(), 0..8), 1u16..60, 1u16..200)
        .prop_map(|(w, ps, rows, cols)| (w, ps, area(0, 0, rows, cols)))
}

fn tab_of(w: &Path, ps: &[Path]) -> Vec<Path> {
    let mut tab: Vec<Path> = ps.iter().filter(|q| q.is_at_or_below(w)).cloned().collect();
    tab.sort();
    tab.dedup();
    tab
}

/// Whether the `drawn` areas cover every cell of `a` exactly once.
fn fills(drawn: &[(Path, Area)], a: Area) -> bool {
    let (rows, cols) = (a.rows.get() as usize, a.cols.get() as usize);
    let mut grid = vec![0u8; rows * cols];
    for (_, b) in drawn {
        if b.row < a.row
            || b.col < a.col
            || b.row + b.rows.get() > a.row + a.rows.get()
            || b.col + b.cols.get() > a.col + a.cols.get()
        {
            return false;
        }
        for r in b.row - a.row..b.row - a.row + b.rows.get() {
            for c in b.col - a.col..b.col - a.col + b.cols.get() {
                grid[r as usize * cols + c as usize] += 1;
            }
        }
    }
    grid.iter().all(|&n| n == 1)
}

fn any_area() -> impl Strategy<Value = Area> {
    (0u16..5, 0u16..5, 1u16..60, 1u16..300)
        .prop_map(|(row, col, rows, cols)| area(row, col, rows, cols))
}

/// A tab the levels allow, with its lead: `/` with plain processes, or a
/// project with plain processes and a seat with its own, beside a process out
/// of the tab; and, as a superset, a tab at a session's path.
fn levelled_tab() -> impl Strategy<Value = (Path, Option<Path>, Vec<Path>)> {
    let segment = || prop::sample::select(vec!["a", "b", "c"]);
    let session = vec(vec(segment(), 1..=2), 0..6).prop_map(|below| {
        let mut processes = vec![p("/s"), p("/other")];
        for segments in below {
            let segments = std::iter::once("s").chain(segments);
            processes.push(Path::new(segments).expect("a path"));
        }
        (p("/s"), None, processes)
    });
    let plain =
        prop::sample::subsequence(vec!["a", "b", "c", "d", "e", "f"], 0..=6).prop_map(|names| {
            let processes = names
                .into_iter()
                .map(|name| Path::new([name]).expect("a path"))
                .collect();
            (Path::root(), None, processes)
        });
    let seated = (
        prop::sample::subsequence(vec!["a", "b", "t", "u"], 0..=4),
        prop::sample::subsequence(vec!["a", "b", "c"], 0..=3),
    )
        .prop_map(|(plain, below)| {
            let mut processes = vec![p("/p/s"), p("/other"), p("/p/r/x")];
            processes.extend(plain.iter().map(|name| p(&format!("/p/{name}"))));
            processes.extend(below.iter().map(|name| p(&format!("/p/s/{name}"))));
            (p("/p"), Some(p("/p/s")), processes)
        });
    prop_oneof![session, plain, seated]
}

/// The shape of a split, which a pass over it fills with distinct paths.
#[derive(Clone, Debug)]
enum Shape {
    Leaf,
    Node(Vec<(Weight, Shape)>),
}

fn shape() -> impl Strategy<Value = Shape> {
    let any_weight = prop_oneof![9 => 1u16..5, 1 => 1u16..=u16::MAX].prop_map(weight);
    Just(Shape::Leaf).prop_recursive(3, 16, 4, move |inner| {
        vec((any_weight.clone(), inner), 2..=4).prop_map(Shape::Node)
    })
}

/// A split of `shape` under `/s`: normal, as its kinds alternate by depth and a
/// node has two children at least.
fn build(shape: &Shape, sideways: bool, panes: &mut Vec<Path>) -> Split {
    match shape {
        Shape::Leaf => {
            let path = p(&format!("/s/p{}", panes.len()));
            panes.push(path.clone());
            Split::Pane(path)
        }
        Shape::Node(children) => {
            let children = children
                .iter()
                .map(|(weight, child)| (*weight, build(child, !sideways, panes)))
                .collect();
            if sideways {
                Split::Across(children)
            } else {
                Split::Down(children)
            }
        }
    }
}

/// A count of cells, small as often as not.
fn any_cells() -> impl Strategy<Value = NonZeroU16> {
    prop_oneof![1u16..8, 1u16..=u16::MAX].prop_map(|n| NonZeroU16::new(n).expect("non-zero"))
}

/// A float of `path` at any cell and of any size.
fn any_float(path: Path) -> impl Strategy<Value = Float> {
    (any::<u16>(), any::<u16>(), any_cells(), any_cells()).prop_map(
        move |(row, col, rows, cols)| Float {
            path: path.clone(),
            row,
            col,
            rows,
            cols,
        },
    )
}

/// An arrangement of `/s`, and paths that are live: some of those it holds, and
/// some new.
fn arranged_and_live() -> impl Strategy<Value = (Arrangement, Vec<Path>)> {
    let floats = vec(any_float(p("/s/f")), 0..3);
    (prop::option::of(shape()), any::<bool>(), floats, 0usize..3).prop_flat_map(
        |(shape, sideways, floats, hidden)| {
            let mut pool = Vec::new();
            let tiled = shape.map(|shape| build(&shape, sideways, &mut pool));
            let floating: Vec<Float> = floats
                .into_iter()
                .enumerate()
                .map(|(i, float)| Float {
                    path: p(&format!("/s/f{i}")),
                    ..float
                })
                .collect();
            let hidden: Vec<Path> = (0..hidden).map(|i| p(&format!("/s/h{i}"))).collect();
            pool.extend(floating.iter().map(|float| float.path.clone()));
            pool.extend(hidden.iter().cloned());
            pool.extend([p("/s"), p("/s/new"), p("/s/new/below")]);
            let size = pool.len();
            let arrangement = Arrangement {
                tiled,
                floating,
                hidden,
            };
            (Just(arrangement), prop::sample::subsequence(pool, 0..=size))
        },
    )
}

/// The panes of `got` that are tiled.
fn tiled_of(got: &Layout) -> &[(Path, Area)] {
    &got.drawn[..got.drawn.len() - got.floating]
}

proptest! {
    #[test]
    fn layout_fills_the_area((w, ps, a) in setup()) {
        let got = layout(&w, None, None, &o(&ps), a);
        if !got.drawn.is_empty() {
            prop_assert!(fills(&got.drawn, a));
        }
    }

    #[test]
    fn adopt_draws_what_the_default_draws((tab, lead, ps) in levelled_tab(), a in any_area()) {
        let lead = lead.as_ref();
        let adopted = adopt(&tab, lead, &o(&ps));
        prop_assert_eq!(layout(&tab, lead, Some(&adopted), &o(&ps), a), layout(&tab, lead, None, &o(&ps), a));
    }

    #[test]
    fn adopt_is_normal((tab, lead, ps) in levelled_tab()) {
        prop_assert!(check(&tab, &adopt(&tab, lead.as_ref(), &o(&ps))).is_ok());
    }

    #[test]
    fn the_lead_sits_left_of_the_rest((w, ps, a) in setup(), pick in any::<prop::sample::Index>()) {
        let tab = tab_of(&w, &ps);
        prop_assume!(!tab.is_empty());
        let lead = pick.get(&tab);
        let got = layout(&w, Some(lead), None, &o(&ps), a);
        prop_assert_eq!(got.drawn.len() + got.left, tab.len());
        let Some((_, at)) = got.drawn.iter().find(|(q, _)| q == lead) else {
            return Err(TestCaseError::fail("the lead is left out"));
        };
        prop_assert_eq!(at.col, a.col);
        for (q, b) in got.drawn.iter().filter(|(q, _)| q != lead) {
            prop_assert!(b.col >= at.col + at.cols.get(), "{q} is not right of the lead");
        }
        prop_assert!(fills(&got.drawn, a));
        // The rest are left out only for room: a right third too narrow, or
        // too short for one more.
        if got.left > 0 {
            let others = got.drawn.len() - 1;
            let k = (a.rows.get() / MIN_ROWS).max(1) as usize;
            prop_assert!(others == k || a.cols.get() / 3 < MIN_COLS, "{others} of {}", tab.len() - 1);
        }
    }

    #[test]
    fn settle_is_normal_and_idempotent((arrangement, live) in arranged_and_live()) {
        let tab = p("/s");
        prop_assert!(check(&tab, &arrangement).is_ok());
        let settled = settle(&arrangement, &tab, &o(&live));
        prop_assert!(check(&tab, &settled).is_ok());
        prop_assert_eq!(settle(&settled, &tab, &o(&live)), settled);
    }

    #[test]
    fn layout_skips_the_gone_and_tiles_the_new(
        (arrangement, live) in arranged_and_live(),
        a in any_area(),
    ) {
        let got = layout(&p("/s"), None, Some(&arrangement), &o(&live), a);
        let shown: Vec<&Path> = live.iter().filter(|q| !arrangement.hidden.contains(q)).collect();
        let mut drawn: Vec<&Path> = got.drawn.iter().map(|(q, _)| q).collect();
        drawn.sort();
        drawn.dedup();
        prop_assert_eq!(drawn.len(), got.drawn.len());
        prop_assert!(drawn.iter().all(|q| shown.contains(q)));
        prop_assert_eq!(got.drawn.len() + got.left, shown.len());
        let floats = arrangement.floating.iter().map(|float| &float.path);
        let floats: Vec<&Path> = floats.filter(|q| live.contains(q)).collect();
        prop_assert_eq!(got.floating, floats.len());
        let last = got.drawn[got.drawn.len() - got.floating..].iter().map(|(q, _)| q);
        prop_assert_eq!(last.collect::<Vec<_>>(), floats);
    }

    #[test]
    fn an_arrangement_fills_the_area(
        (arrangement, live) in arranged_and_live(),
        a in any_area(),
    ) {
        let got = layout(&p("/s"), None, Some(&arrangement), &o(&live), a);
        if !tiled_of(&got).is_empty() {
            prop_assert!(fills(tiled_of(&got), a));
        }
    }

    #[test]
    fn a_floating_pane_stays_inside_its_tab(
        float in any_float(p("/b")),
        (row, col, rows, cols) in (0..u16::MAX, 0..u16::MAX, any_cells(), any_cells()),
    ) {
        let a = Area { row, col, rows, cols };
        let got = layout(&p("/"), None, Some(&floating(float.clone())), &o(&[p("/b")]), a);
        prop_assert_eq!(got.floating, 1);
        prop_assert_eq!(got.drawn.len(), 1);
        let inside = got.drawn[0].1;
        for (at, size, want, from, total) in [
            (inside.row, inside.rows, float.rows, row, rows),
            (inside.col, inside.cols, float.cols, col, cols),
        ] {
            let (at, from) = (u32::from(at), u32::from(from));
            let (size, want, total) = (size.get(), want.get(), total.get());
            let border = u16::from(total >= 3);
            prop_assert!(at >= from + u32::from(border));
            prop_assert!(at + u32::from(size + border) <= from + u32::from(total));
            prop_assert_eq!(size, want.min(total - border * 2));
        }
    }

    #[test]
    fn children_sit_right_of_their_process((w, ps, a) in setup()) {
        let got = layout(&w, None, None, &o(&ps), a);
        let tab = tab_of(&w, &ps);
        for (top, at) in &got.drawn {
            let is_top = !tab.iter().any(|q| top.is_below(q));
            if !is_top { continue; }
            for (q, b) in &got.drawn {
                if q.is_below(top) {
                    prop_assert!(b.col >= at.col + at.cols.get());
                }
            }
        }
    }

    #[test]
    fn layout_leaves_out_only_for_room((w, ps, a) in setup()) {
        let got = layout(&w, None, None, &o(&ps), a);
        let tab = tab_of(&w, &ps);
        prop_assert_eq!(got.drawn.len() + got.left, tab.len());
        let tops: Vec<&Path> = tab.iter().filter(|q| !tab.iter().any(|o| q.is_below(o))).collect();
        if let Some(first) = tops.first() {
            prop_assert!(got.drawn.iter().any(|(q, _)| q == *first));
        }
        if got.left > 0 {
            let fit = ((a.cols.get() / MIN_COLS).max(1)) as usize;
            let groups_left = tops.len() > fit;
            let mut children_left = false;
            let n = fit.min(tops.len());
            for (i, top) in tops.iter().take(fit).enumerate() {
                let children = tab.iter().filter(|q| q.is_below(top)).count();
                let shown = got.drawn.iter().filter(|(q, _)| q.is_below(top)).count();
                if shown < children {
                    let each = a.cols.get() / n as u16;
                    let width = if i + 1 == n { a.cols.get() - each * (n as u16 - 1) } else { each };
                    let k = (a.rows.get() / MIN_ROWS).max(1) as usize;
                    prop_assert!(shown == k && shown < children || width / 3 < MIN_COLS);
                    children_left = true;
                }
            }
            prop_assert!(groups_left || children_left);
        }
    }
}
