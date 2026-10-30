//! The layout rule over examples and arbitrary trees and areas.

use std::num::NonZeroU16;

use mux::{Area, MIN_COLS, MIN_ROWS, layout};
use proptest::collection::vec;
use proptest::prelude::*;
use wire::Path;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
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
fn one_process_takes_the_area() {
    let got = layout(&p("/p"), &[p("/p")], area(0, 0, 40, 120));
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
    let got = layout(&p("/proj"), &procs, area(0, 0, 40, 120));
    // tree order: shell sorts before tests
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
    let got = layout(&p("/"), &[p("/a"), p("/b")], area(0, 0, 3, 10));
    assert_eq!(got.drawn, vec![(p("/a"), area(0, 0, 3, 10))]);
    assert_eq!(got.left, 1);
}

#[test]
fn exactly_twenty_columns_per_group() {
    let got = layout(&p("/"), &[p("/a"), p("/b")], area(0, 0, 10, 40));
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
    let got = layout(&p("/"), &[p("/a"), p("/b")], area(0, 0, 10, 41));
    assert_eq!(
        got.drawn,
        vec![
            (p("/a"), area(0, 0, 10, 20)),
            (p("/b"), area(0, 20, 10, 21))
        ]
    );
    let tall = layout(
        &p("/"),
        &[p("/a"), p("/a/x"), p("/a/y")],
        area(0, 0, 11, 60),
    );
    assert_eq!(tall.drawn[1].1, area(0, 40, 5, 20));
    assert_eq!(tall.drawn[2].1, area(5, 40, 6, 20));
}

#[test]
fn no_room_for_a_right_third() {
    let got = layout(&p("/"), &[p("/a"), p("/a/x")], area(0, 0, 10, 50));
    assert_eq!(got.drawn, vec![(p("/a"), area(0, 0, 10, 50))]);
    assert_eq!(got.left, 1);
}

#[test]
fn no_process_draws_nothing() {
    let got = layout(&p("/w"), &[p("/other")], area(0, 0, 10, 50));
    assert!(got.drawn.is_empty());
    assert_eq!(got.left, 0);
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

proptest! {
    #[test]
    fn layout_fills_the_area((w, ps, a) in setup()) {
        let got = layout(&w, &ps, a);
        if !got.drawn.is_empty() {
            let mut grid = vec![0u8; a.rows.get() as usize * a.cols.get() as usize];
            for (_, b) in &got.drawn {
                prop_assert!(b.row + b.rows.get() <= a.rows.get());
                prop_assert!(b.col + b.cols.get() <= a.cols.get());
                for r in b.row..b.row + b.rows.get() {
                    for c in b.col..b.col + b.cols.get() {
                        grid[r as usize * a.cols.get() as usize + c as usize] += 1;
                    }
                }
            }
            prop_assert!(grid.iter().all(|&n| n == 1));
        }
    }

    #[test]
    fn children_sit_right_of_their_process((w, ps, a) in setup()) {
        let got = layout(&w, &ps, a);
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
        let got = layout(&w, &ps, a);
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
