//! Arrangements: what `arrange` refuses, keeps and forgets.

use std::num::NonZeroU16;

use mux::{
    Area, Arrangement, Change, Direction, Float, Refused, Split, View, Weight, apply, beside,
    check, hide, move_pane, nudge, seat, tile,
};
use proptest::collection::vec;
use proptest::prelude::*;
use wire::Path;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn w() -> Weight {
    NonZeroU16::new(1).expect("non-zero")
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

/// A view holding the tab `/s`, opened by the root.
fn holding_s() -> View {
    apply(&View::empty(), &Path::root(), &Change::Open(p("/s"))).expect("opens")
}

fn arrange(view: &View, arrangement: Arrangement) -> Result<View, Refused> {
    apply(
        view,
        &Path::root(),
        &Change::Arrange(p("/s"), Some(arrangement)),
    )
}

#[test]
fn a_bad_arrangement_is_refused() {
    let view = holding_s();
    let repeated = Arrangement {
        tiled: Some(pane("/s/a")),
        hidden: vec![p("/s/a")],
        ..Arrangement::default()
    };
    let elsewhere = Arrangement {
        hidden: vec![p("/other")],
        ..Arrangement::default()
    };
    let one_child = tiled(Split::Across(vec![(w(), pane("/s/a"))]));
    let nested = tiled(Split::Across(vec![
        (w(), pane("/s/a")),
        (
            w(),
            Split::Across(vec![(w(), pane("/s/b")), (w(), pane("/s/c"))]),
        ),
    ]));
    for bad in [repeated, elsewhere, one_child, nested] {
        assert_eq!(arrange(&view, bad), Err(Refused::BadArrangement));
    }
    let good = tiled(Split::Across(vec![
        (w(), pane("/s/a")),
        (
            w(),
            Split::Down(vec![(w(), pane("/s/b")), (w(), pane("/s/c"))]),
        ),
    ]));
    assert!(arrange(&view, good).is_ok());
}

#[test]
fn arrange_checks_reach_first() {
    let bad = Arrangement {
        hidden: vec![p("/other")],
        ..Arrangement::default()
    };
    let view = apply(&View::empty(), &Path::root(), &Change::Open(p("/b"))).expect("opens");
    assert_eq!(
        apply(
            &view,
            &p("/a"),
            &Change::Arrange(p("/b"), Some(bad.clone()))
        ),
        Err(Refused::OutOfReach)
    );
    assert_eq!(
        apply(
            &View::empty(),
            &Path::root(),
            &Change::Arrange(p("/b"), Some(bad))
        ),
        Err(Refused::NoTab)
    );
}

#[test]
fn arrange_then_none_goes_back_to_the_default() {
    let view = holding_s();
    let arranged = arrange(&view, tiled(pane("/s/a"))).expect("arranges");
    assert_ne!(arranged, view);
    let back = apply(&arranged, &Path::root(), &Change::Arrange(p("/s"), None)).expect("resets");
    assert_eq!(back, view);
    assert_eq!(back.tabs()[0].arrangement(), None);
}

#[test]
fn open_keeps_a_tabs_arrangement() {
    let arrangement = tiled(pane("/s/a"));
    let view = arrange(&holding_s(), arrangement.clone()).expect("arranges");
    let again = apply(&view, &Path::root(), &Change::Open(p("/s"))).expect("opens");
    assert_eq!(again.tabs()[0].arrangement(), Some(&arrangement));
}

#[test]
fn closing_a_tab_forgets_its_arrangement() {
    let view = arrange(&holding_s(), tiled(pane("/s/a"))).expect("arranges");
    let closed = apply(&view, &Path::root(), &Change::Close(p("/s"))).expect("closes");
    let reopened = apply(&closed, &Path::root(), &Change::Open(p("/s"))).expect("opens");
    assert_eq!(reopened.tabs()[0].arrangement(), None);
}

#[test]
fn a_saved_view_with_a_bad_arrangement_does_not_decode() {
    let one_child = r#"{"tiled":{"Across":[[1,{"Pane":"/s/a"}]]},"floating":[],"hidden":[]}"#;
    let text = format!(r#"{{"tabs":[{{"path":"/s","arrangement":{one_child}}}]}}"#);
    assert!(serde_json::from_str::<View>(&text).is_err());
    // An arrangement alone decodes; `check` is what refuses it.
    let decoded: Arrangement = serde_json::from_str(one_child).expect("decodes");
    assert_eq!(check(&p("/s"), &decoded), Err(Refused::BadArrangement));
}

fn weight(n: u16) -> Weight {
    NonZeroU16::new(n).expect("non-zero")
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

/// A move of `pane` in the tiles `split`.
fn moved(split: Split, pane: &str, direction: Direction) -> Arrangement {
    move_pane(&tiled(split), &p(pane), direction)
}

const DIRECTIONS: [Direction; 4] = [
    Direction::Up,
    Direction::Down,
    Direction::Left,
    Direction::Right,
];

/// A float of `path`, of no size that matters.
fn float(path: &str) -> Float {
    Float {
        path: p(path),
        row: 0,
        col: 0,
        rows: weight(1),
        cols: weight(1),
    }
}

#[test]
fn a_move_along_its_split_swaps() {
    let two = across(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(
        moved(two, "/a", Direction::Right),
        tiled(across(vec![(1, pane("/b")), (1, pane("/a"))]))
    );
    let two = down(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(
        moved(two, "/b", Direction::Up),
        tiled(down(vec![(1, pane("/b")), (1, pane("/a"))]))
    );
}

#[test]
fn a_swapped_pane_keeps_its_weight() {
    let three = across(vec![(5, pane("/a")), (3, pane("/b")), (2, pane("/c"))]);
    assert_eq!(
        moved(three, "/c", Direction::Left),
        tiled(across(vec![
            (5, pane("/a")),
            (2, pane("/c")),
            (3, pane("/b"))
        ]))
    );
}

#[test]
fn a_move_at_the_edge_does_nothing() {
    let two = across(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(
        moved(two.clone(), "/a", Direction::Left),
        tiled(two.clone())
    );
    assert_eq!(moved(two.clone(), "/b", Direction::Right), tiled(two));
    let two = down(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(moved(two.clone(), "/a", Direction::Up), tiled(two.clone()));
    assert_eq!(moved(two.clone(), "/b", Direction::Down), tiled(two));
}

#[test]
fn a_move_across_leaves_for_the_parent() {
    let nested = || {
        across(vec![
            (1, pane("/a")),
            (1, down(vec![(1, pane("/b")), (1, pane("/c"))])),
        ])
    };
    assert_eq!(
        moved(nested(), "/b", Direction::Left),
        tiled(across(vec![
            (1, pane("/a")),
            (1, pane("/b")),
            (1, pane("/c"))
        ]))
    );
    assert_eq!(
        moved(nested(), "/b", Direction::Right),
        tiled(across(vec![
            (1, pane("/a")),
            (1, pane("/c")),
            (1, pane("/b"))
        ]))
    );
    assert_eq!(
        moved(
            across(vec![
                (1, down(vec![(1, pane("/b")), (1, pane("/c"))])),
                (1, pane("/a")),
            ]),
            "/c",
            Direction::Right
        ),
        tiled(across(vec![
            (1, pane("/b")),
            (1, pane("/c")),
            (1, pane("/a"))
        ]))
    );
}

#[test]
fn a_pane_that_leaves_takes_the_mean_weight_and_what_stays_keeps_its_weights() {
    let stay = down(vec![(2, pane("/b")), (3, pane("/c")), (7, pane("/d"))]);
    assert_eq!(
        moved(
            across(vec![(4, pane("/a")), (5, stay)]),
            "/d",
            Direction::Left
        ),
        tiled(across(vec![
            (4, pane("/a")),
            (4, pane("/d")),
            (5, down(vec![(2, pane("/b")), (3, pane("/c"))])),
        ]))
    );
}

#[test]
fn a_pane_that_joins_a_split_takes_its_mean_weight() {
    // Weights in cells, as a resize stores them: a pane of weight 1 beside
    // them would get no room.
    let sized = || across(vec![(30, pane("/a")), (70, pane("/b"))]);
    assert_eq!(
        beside(&tiled(sized()), Some(&p("/a")), &p("/c")),
        tiled(across(vec![
            (30, pane("/a")),
            (50, pane("/c")),
            (70, pane("/b"))
        ]))
    );
    assert_eq!(
        tile(&tiled(sized()), &p("/c")),
        tiled(across(vec![
            (30, pane("/a")),
            (70, pane("/b")),
            (50, pane("/c"))
        ]))
    );
    // Where every weight is 1, as the default and the moves make them, the
    // mean is 1.
    let ones = across(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(
        tile(&tiled(ones), &p("/c")),
        tiled(across(vec![
            (1, pane("/a")),
            (1, pane("/b")),
            (1, pane("/c"))
        ]))
    );
}

#[test]
fn a_child_left_alone_takes_the_weight_of_its_split() {
    let two = down(vec![(2, pane("/b")), (3, pane("/c"))]);
    assert_eq!(
        moved(
            across(vec![(4, pane("/a")), (5, two)]),
            "/b",
            Direction::Left
        ),
        tiled(across(vec![
            (4, pane("/a")),
            (4, pane("/b")),
            (5, pane("/c")),
        ]))
    );
}

#[test]
fn a_split_left_with_one_child_of_its_parents_kind_is_spliced() {
    let inner = across(vec![(2, pane("/c")), (3, pane("/d"))]);
    assert_eq!(
        moved(
            across(vec![
                (4, pane("/a")),
                (5, down(vec![(6, pane("/b")), (7, inner)])),
            ]),
            "/b",
            Direction::Left
        ),
        tiled(across(vec![
            (4, pane("/a")),
            (4, pane("/b")),
            (2, pane("/c")),
            (3, pane("/d")),
        ]))
    );
}

#[test]
fn a_move_across_the_root_joins_a_neighbour() {
    assert_eq!(
        moved(
            across(vec![(1, pane("/a")), (1, pane("/b")), (1, pane("/c"))]),
            "/c",
            Direction::Down
        ),
        tiled(across(vec![
            (1, pane("/a")),
            (1, down(vec![(1, pane("/b")), (1, pane("/c"))])),
        ]))
    );
}

#[test]
fn a_join_goes_on_the_side_of_the_move() {
    assert_eq!(
        moved(
            across(vec![(1, pane("/a")), (1, pane("/b")), (1, pane("/c"))]),
            "/c",
            Direction::Up
        ),
        tiled(across(vec![
            (1, pane("/a")),
            (1, down(vec![(1, pane("/c")), (1, pane("/b"))])),
        ]))
    );
    let two = down(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(
        moved(two, "/a", Direction::Right),
        tiled(across(vec![(1, pane("/b")), (1, pane("/a"))]))
    );
}

#[test]
fn a_first_pane_joins_the_neighbour_after_it() {
    assert_eq!(
        moved(
            across(vec![(1, pane("/a")), (1, pane("/b")), (1, pane("/c"))]),
            "/a",
            Direction::Down
        ),
        tiled(across(vec![
            (1, down(vec![(1, pane("/b")), (1, pane("/a"))])),
            (1, pane("/c")),
        ]))
    );
}

#[test]
fn a_new_split_takes_the_neighbours_weight() {
    assert_eq!(
        moved(
            across(vec![(2, pane("/a")), (3, pane("/b")), (5, pane("/c"))]),
            "/c",
            Direction::Down
        ),
        tiled(across(vec![
            (2, pane("/a")),
            (3, down(vec![(1, pane("/b")), (1, pane("/c"))])),
        ]))
    );
}

#[test]
fn a_neighbour_along_the_move_takes_it_at_that_end() {
    let root = || {
        across(vec![
            (1, pane("/a")),
            (4, down(vec![(2, pane("/b")), (3, pane("/c"))])),
            (5, pane("/d")),
        ])
    };
    assert_eq!(
        moved(root(), "/d", Direction::Down),
        tiled(across(vec![
            (1, pane("/a")),
            (
                4,
                down(vec![(2, pane("/b")), (3, pane("/c")), (1, pane("/d"))])
            ),
        ]))
    );
    assert_eq!(
        moved(root(), "/d", Direction::Up),
        tiled(across(vec![
            (1, pane("/a")),
            (
                4,
                down(vec![(1, pane("/d")), (2, pane("/b")), (3, pane("/c"))])
            ),
        ]))
    );
}

#[test]
fn a_lone_pane_does_not_move() {
    for direction in DIRECTIONS {
        assert_eq!(moved(pane("/a"), "/a", direction), tiled(pane("/a")));
    }
}

#[test]
fn only_a_tiled_pane_moves() {
    let arrangement = Arrangement {
        tiled: Some(across(vec![(1, pane("/a")), (1, pane("/b"))])),
        floating: vec![float("/f")],
        hidden: vec![p("/h")],
    };
    for path in ["/f", "/h", "/nowhere"] {
        for direction in DIRECTIONS {
            assert_eq!(move_pane(&arrangement, &p(path), direction), arrangement);
        }
    }
    let empty = Arrangement::default();
    assert_eq!(move_pane(&empty, &p("/a"), Direction::Left), empty);
}

#[test]
fn hide_takes_a_pane_from_wherever_it_is() {
    let arrangement = Arrangement {
        tiled: Some(across(vec![(2, pane("/a")), (3, pane("/b"))])),
        floating: vec![float("/f")],
        hidden: vec![p("/h")],
    };
    assert_eq!(
        hide(&arrangement, &p("/a")),
        Arrangement {
            tiled: Some(pane("/b")),
            floating: vec![float("/f")],
            hidden: vec![p("/h"), p("/a")],
        }
    );
    assert_eq!(
        hide(&arrangement, &p("/f")),
        Arrangement {
            tiled: arrangement.tiled.clone(),
            floating: vec![],
            hidden: vec![p("/h"), p("/f")],
        }
    );
    assert_eq!(hide(&arrangement, &p("/h")), arrangement);
}

#[test]
fn hiding_the_last_tile_leaves_none() {
    assert_eq!(
        hide(&tiled(pane("/a")), &p("/a")),
        Arrangement {
            hidden: vec![p("/a")],
            ..Arrangement::default()
        }
    );
}

#[test]
fn beside_goes_after_the_focus_in_its_split() {
    let arrangement = Arrangement {
        tiled: Some(across(vec![
            (2, pane("/a")),
            (3, down(vec![(4, pane("/b")), (5, pane("/c"))])),
        ])),
        hidden: vec![p("/new")],
        ..Arrangement::default()
    };
    assert_eq!(
        beside(&arrangement, Some(&p("/b")), &p("/new")),
        tiled(across(vec![
            (2, pane("/a")),
            (
                3,
                down(vec![(4, pane("/b")), (4, pane("/new")), (5, pane("/c"))])
            ),
        ]))
    );
}

#[test]
fn beside_a_root_pane_is_across() {
    assert_eq!(
        beside(&tiled(pane("/a")), Some(&p("/a")), &p("/new")),
        tiled(across(vec![(1, pane("/a")), (1, pane("/new"))]))
    );
}

#[test]
fn beside_with_nothing_tiled_is_the_root() {
    assert_eq!(
        beside(&Arrangement::default(), None, &p("/new")),
        tiled(pane("/new"))
    );
}

#[test]
fn no_tiled_focus_goes_to_the_end_of_the_root() {
    let arrangement = Arrangement {
        tiled: Some(across(vec![
            (2, down(vec![(1, pane("/a")), (1, pane("/b"))])),
            (3, pane("/c")),
        ])),
        floating: vec![float("/f")],
        hidden: vec![p("/h")],
    };
    let want = Arrangement {
        tiled: Some(across(vec![
            (2, down(vec![(1, pane("/a")), (1, pane("/b"))])),
            (3, pane("/c")),
            (2, pane("/new")),
        ])),
        ..arrangement.clone()
    };
    for focus in [None, Some(p("/f")), Some(p("/h")), Some(p("/new"))] {
        assert_eq!(beside(&arrangement, focus.as_ref(), &p("/new")), want);
    }
}

#[test]
fn the_end_of_a_down_root_wraps_it() {
    let root = down(vec![(1, pane("/a")), (1, pane("/b"))]);
    assert_eq!(
        beside(&tiled(root.clone()), None, &p("/new")),
        tiled(across(vec![(1, root), (1, pane("/new"))]))
    );
}

#[test]
fn beside_moves_a_pane_already_placed() {
    let three = across(vec![(1, pane("/a")), (1, pane("/b")), (1, pane("/c"))]);
    assert_eq!(
        beside(&tiled(three), Some(&p("/a")), &p("/c")),
        tiled(across(vec![
            (1, pane("/a")),
            (1, pane("/c")),
            (1, pane("/b"))
        ]))
    );
    let floating = Arrangement {
        tiled: Some(pane("/a")),
        floating: vec![float("/f")],
        ..Arrangement::default()
    };
    assert_eq!(
        beside(&floating, Some(&p("/a")), &p("/f")),
        tiled(across(vec![(1, pane("/a")), (1, pane("/f"))]))
    );
}

#[test]
fn a_focus_whose_split_collapses_is_beside_where_it_lands() {
    let two = across(vec![(2, pane("/a")), (3, pane("/b"))]);
    assert_eq!(
        beside(&tiled(two), Some(&p("/a")), &p("/b")),
        tiled(across(vec![(1, pane("/a")), (1, pane("/b"))]))
    );
}

/// A tab's area of `rows` by `cols`, somewhere on a terminal.
fn tab(rows: u16, cols: u16) -> Area {
    Area {
        row: 1,
        col: 24,
        rows: weight(rows),
        cols: weight(cols),
    }
}

/// `/f` of 11 rows by 38 columns, at this offset.
fn placed(row: u16, col: u16) -> Arrangement {
    Arrangement {
        floating: vec![Float {
            row,
            col,
            rows: weight(11),
            cols: weight(38),
            ..float("/f")
        }],
        ..Arrangement::default()
    }
}

#[test]
fn floating_starts_at_half_the_tab_centred() {
    let two = tiled(across(vec![(1, pane("/a")), (1, pane("/f"))]));
    let want = Arrangement {
        tiled: Some(pane("/a")),
        ..placed(5, 19)
    };
    assert_eq!(mux::float(&two, &p("/f"), tab(22, 76)), want);

    let hidden = Arrangement {
        tiled: Some(pane("/a")),
        hidden: vec![p("/f")],
        ..Arrangement::default()
    };
    assert_eq!(mux::float(&hidden, &p("/f"), tab(22, 76)), want);

    let last = Arrangement {
        floating: vec![float("/e")],
        ..tiled(pane("/f"))
    };
    let floating = mux::float(&last, &p("/f"), tab(22, 76)).floating;
    let order: Vec<&Path> = floating.iter().map(|f| &f.path).collect();
    assert_eq!(order, [&p("/e"), &p("/f")]);
}

#[test]
fn floating_is_never_under_three_by_three() {
    let got = mux::float(&tiled(pane("/f")), &p("/f"), tab(4, 5));
    let want = Float {
        row: 0,
        col: 1,
        rows: weight(3),
        cols: weight(3),
        ..float("/f")
    };
    assert_eq!(got.floating, vec![want]);
}

#[test]
fn floating_a_pane_alone_leaves_nothing_tiled() {
    let got = mux::float(&tiled(pane("/f")), &p("/f"), tab(22, 76));
    assert_eq!(got.tiled, None);
    assert_eq!(got, placed(5, 19));
}

#[test]
fn a_float_moves_one_row_or_two_columns() {
    let from = placed(5, 19);
    let moved = |direction| nudge(&from, &p("/f"), direction, tab(22, 76));
    assert_eq!(moved(Direction::Up), placed(4, 19));
    assert_eq!(moved(Direction::Down), placed(6, 19));
    assert_eq!(moved(Direction::Left), placed(5, 17));
    assert_eq!(moved(Direction::Right), placed(5, 21));
}

#[test]
fn a_float_at_the_edge_stays() {
    let moved = |row, col, direction| nudge(&placed(row, col), &p("/f"), direction, tab(22, 76));
    assert_eq!(moved(1, 19, Direction::Up), placed(1, 19));
    assert_eq!(moved(10, 19, Direction::Down), placed(10, 19));
    assert_eq!(moved(5, 1, Direction::Left), placed(5, 1));
    assert_eq!(moved(5, 37, Direction::Right), placed(5, 37));
    // Two columns from a column beside the edge would pass it.
    assert_eq!(moved(5, 2, Direction::Left), placed(5, 1));
    assert_eq!(moved(5, 36, Direction::Right), placed(5, 37));
}

#[test]
fn a_float_a_smaller_screen_moved_nudges_from_where_it_is_drawn() {
    let moved = |direction| nudge(&placed(100, 19), &p("/f"), direction, tab(22, 76));
    assert_eq!(moved(Direction::Up), placed(9, 19));
    assert_eq!(moved(Direction::Down), placed(100, 19));
    assert_eq!(moved(Direction::Left), placed(100, 17));
}

#[test]
fn tiling_a_float_puts_it_at_the_end_of_the_root() {
    let root = down(vec![(1, pane("/a")), (1, pane("/b"))]);
    let floating = Arrangement {
        tiled: Some(root.clone()),
        ..placed(5, 19)
    };
    assert_eq!(
        tile(&floating, &p("/f")),
        tiled(across(vec![(1, root), (1, pane("/f"))]))
    );
    assert_eq!(tile(&placed(5, 19), &p("/f")), tiled(pane("/f")));
}

/// The shape of a split, which a pass over it fills with distinct paths.
#[derive(Clone, Debug)]
enum Shape {
    Leaf,
    Node(Vec<(u16, Shape)>),
}

fn shape() -> impl Strategy<Value = Shape> {
    Just(Shape::Leaf).prop_recursive(4, 24, 4, |inner| {
        vec((1u16..5, inner), 2..=4).prop_map(Shape::Node)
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
                .map(|(n, child)| (*n, build(child, !sideways, panes)))
                .collect();
            if sideways {
                across(children)
            } else {
                down(children)
            }
        }
    }
}

/// A well formed arrangement of `/s`, and one path it holds or does not.
fn arranged() -> impl Strategy<Value = (Arrangement, Path)> {
    (
        prop::option::of(shape()),
        any::<bool>(),
        0usize..3,
        0usize..3,
    )
        .prop_flat_map(|(shape, sideways, floats, hidden)| {
            let mut pool = Vec::new();
            let tiled = shape.map(|shape| build(&shape, sideways, &mut pool));
            let floating: Vec<Float> = (0..floats).map(|i| float(&format!("/s/f{i}"))).collect();
            let hidden: Vec<Path> = (0..hidden).map(|i| p(&format!("/s/h{i}"))).collect();
            pool.extend(floating.iter().map(|f| f.path.clone()));
            pool.extend(hidden.iter().cloned());
            pool.push(p("/s/absent"));
            let arrangement = Arrangement {
                tiled,
                floating,
                hidden,
            };
            (Just(arrangement), prop::sample::select(pool))
        })
}

fn direction() -> impl Strategy<Value = Direction> {
    prop::sample::select(DIRECTIONS.to_vec())
}

fn tiled_panes(split: &Split, into: &mut Vec<Path>) {
    match split {
        Split::Pane(path) => into.push(path.clone()),
        Split::Across(children) | Split::Down(children) => {
            for (_, child) in children {
                tiled_panes(child, into);
            }
        }
    }
}

/// The paths tiled in `arrangement`, sorted, repeats kept.
fn tiled_sorted(arrangement: &Arrangement) -> Vec<Path> {
    let mut paths = Vec::new();
    if let Some(split) = &arrangement.tiled {
        tiled_panes(split, &mut paths);
    }
    paths.sort();
    paths
}

/// Every path in `arrangement`, sorted, repeats kept.
fn all_sorted(arrangement: &Arrangement) -> Vec<Path> {
    let mut paths = tiled_sorted(arrangement);
    paths.extend(arrangement.floating.iter().map(|f| f.path.clone()));
    paths.extend(arrangement.hidden.iter().cloned());
    paths.sort();
    paths
}

/// `split` with every pane of `old` renamed `new`.
fn renamed(split: &Split, old: &Path, new: &Path) -> Split {
    match split {
        Split::Pane(path) if path == old => Split::Pane(new.clone()),
        Split::Pane(path) => Split::Pane(path.clone()),
        Split::Across(children) => Split::Across(
            children
                .iter()
                .map(|(w, c)| (*w, renamed(c, old, new)))
                .collect(),
        ),
        Split::Down(children) => Split::Down(
            children
                .iter()
                .map(|(w, c)| (*w, renamed(c, old, new)))
                .collect(),
        ),
    }
}

proptest! {
    #[test]
    fn seat_takes_the_place_it_is_given(
        (arrangement, old) in arranged(),
        new in prop::sample::select(vec![p("/s/new"), p("/s/f0"), p("/s/h0"), p("/s/absent")]),
    ) {
        let seated = seat(&arrangement, &old, &new);
        let holds = |path: &Path| all_sorted(&arrangement).contains(path);
        if holds(&old) && !holds(&new) {
            let want = Arrangement {
                tiled: arrangement.tiled.as_ref().map(|t| renamed(t, &old, &new)),
                floating: arrangement
                    .floating
                    .iter()
                    .map(|f| if f.path == old { Float { path: new.clone(), ..f.clone() } } else { f.clone() })
                    .collect(),
                hidden: arrangement
                    .hidden
                    .iter()
                    .map(|h| if *h == old { new.clone() } else { h.clone() })
                    .collect(),
            };
            prop_assert_eq!(&seated, &want);
        } else {
            prop_assert_eq!(&seated, &arrangement);
        }
        prop_assert_eq!(check(&p("/s"), &seated), Ok(()));
    }

    #[test]
    fn move_keeps_every_pane_once(
        (arrangement, pane) in arranged(),
        direction in direction(),
    ) {
        let moved = move_pane(&arrangement, &pane, direction);
        prop_assert_eq!(tiled_sorted(&moved), tiled_sorted(&arrangement));
        prop_assert_eq!(&moved.floating, &arrangement.floating);
        prop_assert_eq!(&moved.hidden, &arrangement.hidden);
    }

    #[test]
    fn move_keeps_splits_normal(
        (arrangement, pane) in arranged(),
        direction in direction(),
    ) {
        let moved = move_pane(&arrangement, &pane, direction);
        prop_assert_eq!(check(&p("/s"), &moved), Ok(()));
    }

    #[test]
    fn float_and_tile_keep_every_pane_once((arrangement, pane) in arranged()) {
        let mut want = all_sorted(&arrangement);
        if !want.contains(&pane) {
            want.push(pane.clone());
            want.sort();
        }

        let floated = mux::float(&arrangement, &pane, tab(22, 76));
        prop_assert_eq!(check(&p("/s"), &floated), Ok(()));
        prop_assert_eq!(all_sorted(&floated), want.clone());

        let back = tile(&floated, &pane);
        prop_assert_eq!(check(&p("/s"), &back), Ok(()));
        prop_assert_eq!(all_sorted(&back), want);
    }

    #[test]
    fn only_a_floating_pane_nudges(
        (arrangement, pane) in arranged(),
        direction in direction(),
    ) {
        let moved = nudge(&arrangement, &pane, direction, tab(22, 76));
        prop_assert_eq!(check(&p("/s"), &moved), Ok(()));
        prop_assert_eq!(all_sorted(&moved), all_sorted(&arrangement));
        prop_assert_eq!(&moved.tiled, &arrangement.tiled);
        prop_assert_eq!(&moved.hidden, &arrangement.hidden);
        for (after, before) in moved.floating.iter().zip(&arrangement.floating) {
            prop_assert_eq!(&after.path, &before.path);
            if before.path != pane {
                prop_assert_eq!(after, before);
            }
        }
    }

    #[test]
    fn hide_and_beside_keep_every_pane_once((arrangement, pane) in arranged()) {
        let mut want = all_sorted(&arrangement);
        if !want.contains(&pane) {
            want.push(pane.clone());
            want.sort();
        }

        let hidden = hide(&arrangement, &pane);
        prop_assert_eq!(check(&p("/s"), &hidden), Ok(()));
        prop_assert_eq!(all_sorted(&hidden), want.clone());
        prop_assert!(hidden.hidden.contains(&pane));

        let tiles = tiled_sorted(&arrangement);
        let absent = p("/s/absent");
        for focus in [tiles.first(), Some(&absent), None] {
            let placed = beside(&arrangement, focus, &pane);
            prop_assert_eq!(check(&p("/s"), &placed), Ok(()));
            prop_assert_eq!(all_sorted(&placed), want.clone());
            prop_assert!(tiled_sorted(&placed).contains(&pane));
        }
    }
}

/// A view's tabs stay in the order they were opened, whatever their paths,
/// so a tab line never moves when a tab opens, closes or is renamed.
#[test]
fn tabs_stay_in_the_order_opened() {
    let root = Path::root();
    let view = ["/k2", "/k9", "/k1"]
        .into_iter()
        .try_fold(View::empty(), |view, tab| {
            apply(&view, &root, &Change::Open(p(tab)))
        })
        .expect("opens");
    assert_eq!(view.paths(), [&p("/k2"), &p("/k9"), &p("/k1")]);
    let view = apply(&view, &root, &Change::Close(p("/k9"))).expect("closes");
    let view = apply(&view, &root, &Change::Open(p("/k0"))).expect("opens");
    assert_eq!(view.paths(), [&p("/k2"), &p("/k1"), &p("/k0")]);
}
