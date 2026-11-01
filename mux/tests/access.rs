//! The access rule over arbitrary callers, views and changes.

use mux::{Arrangement, Change, Float, Refused, Split, View, Weight, apply, see};
use proptest::collection::vec;
use proptest::prelude::*;
use wire::{Path, Segment};

fn path() -> impl Strategy<Value = Path> {
    vec(prop::sample::select(vec!["a", "b", "c"]), 0..=3)
        .prop_map(|segments| Path::new(segments).expect("a, b and c are segments"))
}

/// The change of the `kind`th sort to `target`.
fn change(kind: u8, target: &Path) -> Change {
    match kind {
        0 => Change::Open(target.clone()),
        1 => Change::Close(target.clone()),
        _ => Change::Arrange(target.clone(), None),
    }
}

proptest! {
    #[test]
    fn access(
        caller in path(),
        tabs in vec(path(), 0..6),
        target in path(),
        kind in 0..3u8,
    ) {
        let view = tabs.iter().fold(View::empty(), |v, t| {
            apply(&v, &Path::root(), &Change::Open(t.clone())).expect("the root reaches all")
        });
        match apply(&view, &caller, &change(kind, &target)) {
            Err(Refused::OutOfReach) => prop_assert!(!target.is_at_or_below(&caller)),
            Err(Refused::NoTab) => prop_assert!(
                target.is_at_or_below(&caller) && !view.holds(&target)
            ),
            Err(Refused::BadArrangement) => prop_assert!(false, "no arrangement was sent"),
            Ok(_) => prop_assert!(target.is_at_or_below(&caller)),
        }
        let seen = see(&caller, &view);
        prop_assert!(seen.paths().iter().all(|t| t.is_at_or_below(&caller.parent())));
        prop_assert_eq!(
            seen.paths().len(),
            view.paths().iter().filter(|t| t.is_at_or_below(&caller.parent())).count()
        );
    }
}

/// The tab and paths below it, in any order, each once.
fn panes(tab: &Path) -> impl Strategy<Value = Vec<Path>> + use<> {
    let below = |text: &str| {
        let segments = text.split('/').map(|s| Segment::new(s).expect("a segment"));
        segments.fold(tab.clone(), |at, segment| at.child(segment))
    };
    let pool = ["p", "p/q", "p/q/r", "s", "s/t", "u", "v", "w"].map(below);
    let mut pool = pool.to_vec();
    pool.push(tab.clone());
    Just(pool).prop_shuffle()
}

/// `panes` in splits of alternating kinds, each nested in the last.
fn nested(panes: &[Path], across: bool) -> Option<Split> {
    let (first, rest) = panes.split_first()?;
    let pane = Split::Pane(first.clone());
    let Some(inner) = nested(rest, !across) else {
        return Some(pane);
    };
    let children = vec![(Weight::MIN, pane), (Weight::MIN, inner)];
    Some(if across {
        Split::Across(children)
    } else {
        Split::Down(children)
    })
}

/// The panes of `split`, at any depth.
fn tiled_panes(split: &Split) -> Vec<&Path> {
    match split {
        Split::Pane(path) => vec![path],
        Split::Across(children) | Split::Down(children) => {
            children.iter().flat_map(|(_, c)| tiled_panes(c)).collect()
        }
    }
}

/// Every path `arrangement` holds.
fn held(arrangement: &Arrangement) -> Vec<&Path> {
    let tiled = arrangement.tiled.iter().flat_map(tiled_panes);
    let floating = arrangement.floating.iter().map(|f| &f.path);
    tiled.chain(floating).chain(&arrangement.hidden).collect()
}

fn tab_and_panes() -> impl Strategy<Value = (Path, Vec<Path>)> {
    path().prop_flat_map(|tab| (Just(tab.clone()), panes(&tab)))
}

proptest! {
    #[test]
    fn a_caller_sees_only_paths_within_a_tab(
        caller in path(),
        (tab, panes) in tab_and_panes(),
        tiled in 0..=4usize,
        floating in 0..=3usize,
        hidden in 0..=2usize,
    ) {
        let (in_splits, rest) = panes.split_at(tiled);
        let (in_floats, rest) = rest.split_at(floating);
        let arrangement = Arrangement {
            tiled: nested(in_splits, true),
            floating: in_floats.iter().map(|path| Float {
                path: path.clone(),
                row: 1,
                col: 2,
                rows: Weight::MIN,
                cols: Weight::MIN,
            }).collect(),
            hidden: rest[..hidden].to_vec(),
        };
        let view = apply(&View::empty(), &Path::root(), &Change::Open(tab.clone()))
            .expect("the root reaches all");
        let change = Change::Arrange(tab.clone(), Some(arrangement.clone()));
        let arranged = apply(&view, &Path::root(), &change).expect("well formed");
        let seen = see(&caller, &arranged);
        for tab_seen in seen.tabs() {
            let whole = tab_seen.arrangement().expect("arranged");
            prop_assert_eq!(whole, &arrangement);
            prop_assert_eq!(held(whole).len(), tiled + floating + hidden);
            prop_assert!(held(whole).iter().all(|p| p.is_at_or_below(tab_seen.path())));
        }
        prop_assert_eq!(seen.holds(&tab), tab.is_at_or_below(&caller.parent()));
    }
}
