//! The access rule over arbitrary callers, views and changes.

use mux::{Change, Refused, View, apply, see};
use proptest::collection::vec;
use proptest::prelude::*;
use wire::Path;

fn path() -> impl Strategy<Value = Path> {
    vec(prop::sample::select(vec!["a", "b", "c"]), 0..=3)
        .prop_map(|segments| Path::new(segments).expect("a, b and c are segments"))
}

proptest! {
    #[test]
    fn access(
        caller in path(),
        tabs in vec(path(), 0..6),
        target in path(),
        open in any::<bool>(),
    ) {
        let view = tabs.iter().fold(View::empty(), |v, t| {
            apply(&v, &Path::root(), &Change::Open(t.clone())).expect("the root reaches all")
        });
        let change = if open { Change::Open(target.clone()) } else { Change::Close(target.clone()) };
        match apply(&view, &caller, &change) {
            Err(Refused::OutOfReach) => prop_assert!(!target.is_at_or_below(&caller)),
            Err(Refused::NoTab) => prop_assert!(
                target.is_at_or_below(&caller) && !view.tabs().contains(&target)
            ),
            Ok(_) => prop_assert!(target.is_at_or_below(&caller)),
        }
        let seen = see(&caller, &view);
        prop_assert!(seen.tabs().iter().all(|t| t.is_at_or_below(&caller.parent())));
        prop_assert_eq!(
            seen.tabs().len(),
            view.tabs().iter().filter(|t| t.is_at_or_below(&caller.parent())).count()
        );
    }
}
