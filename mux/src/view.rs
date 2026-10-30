//! A view is the ordered tabs a caller keeps; `apply` and `see` are pure.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use wire::Path;

/// The name of a view.
pub type Name = wire::Segment;

/// The tabs a caller reaches, in the order opened; no path is in it twice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "ViewFields")]
pub struct View {
    tabs: Vec<Path>,
}

/// The wire shape of a [`View`], before its tabs are checked for repeats.
#[derive(Deserialize, JsonSchema)]
#[schemars(rename = "View")]
struct ViewFields {
    tabs: Vec<Path>,
}

/// A view that lists a tab twice.
#[derive(Debug, thiserror::Error)]
#[error("tab {0} is listed twice")]
struct RepeatedTab(Path);

impl TryFrom<ViewFields> for View {
    type Error = RepeatedTab;

    fn try_from(fields: ViewFields) -> Result<View, RepeatedTab> {
        for (i, tab) in fields.tabs.iter().enumerate() {
            if fields.tabs[..i].contains(tab) {
                return Err(RepeatedTab(tab.clone()));
            }
        }
        Ok(View { tabs: fields.tabs })
    }
}

impl View {
    /// A view with no tabs.
    pub fn empty() -> View {
        View { tabs: Vec::new() }
    }

    /// The tabs, in the order opened.
    pub fn tabs(&self) -> &[Path] {
        &self.tabs
    }
}

/// A change to a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Add a tab at the end; already open is no change.
    Open(Path),
    /// Remove a tab.
    Close(Path),
}

/// Why a change was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The access rule does not let the caller change that tab.
    #[error("that tab is out of the caller's reach")]
    OutOfReach,
    /// The view has no such tab.
    #[error("the view has no such tab")]
    NoTab,
}

impl Refused {
    /// The refusal's name on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            Refused::OutOfReach => "OutOfReach",
            Refused::NoTab => "NoTab",
        }
    }
}

/// Apply `change` for `caller`: reach is checked first, then the tab.
pub fn apply(view: &View, caller: &Path, change: &Change) -> Result<View, Refused> {
    let (Change::Open(target) | Change::Close(target)) = change;
    if !target.is_at_or_below(caller) {
        return Err(Refused::OutOfReach);
    }
    let mut tabs = view.tabs.clone();
    match change {
        Change::Open(t) => {
            if !tabs.contains(t) {
                tabs.push(t.clone());
            }
        }
        Change::Close(t) => {
            let at = tabs.iter().position(|x| x == t).ok_or(Refused::NoTab)?;
            tabs.remove(at);
        }
    }
    Ok(View { tabs })
}

/// The tabs `caller` sees: those at or below its parent, in order.
pub fn see(caller: &Path, view: &View) -> View {
    let reach = caller.parent();
    View {
        tabs: view
            .tabs
            .iter()
            .filter(|t| t.is_at_or_below(&reach))
            .cloned()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Path {
        Path::parse(text).unwrap()
    }

    fn root() -> Path {
        Path::root()
    }

    #[test]
    fn open_appends_and_is_idempotent() {
        let v = apply(&View::empty(), &root(), &Change::Open(p("/a"))).unwrap();
        let v = apply(&v, &root(), &Change::Open(p("/b"))).unwrap();
        assert_eq!(apply(&v, &root(), &Change::Open(p("/a"))).unwrap(), v);
        assert_eq!(v.tabs(), &[p("/a"), p("/b")]);
    }

    #[test]
    fn close_removes_or_refuses_no_tab() {
        let v = apply(&View::empty(), &root(), &Change::Open(p("/a"))).unwrap();
        assert_eq!(
            apply(&v, &root(), &Change::Close(p("/a"))).unwrap(),
            View::empty()
        );
        assert_eq!(
            apply(&v, &root(), &Change::Close(p("/b"))),
            Err(Refused::NoTab)
        );
    }

    #[test]
    fn out_of_reach_is_checked_before_no_tab() {
        assert_eq!(
            apply(&View::empty(), &p("/a"), &Change::Close(p("/b"))),
            Err(Refused::OutOfReach)
        );
    }

    #[test]
    fn a_sibling_is_seen_but_out_of_reach() {
        let v = apply(&View::empty(), &root(), &Change::Open(p("/b"))).unwrap();
        assert_eq!(see(&p("/a"), &v), v);
        assert_eq!(
            apply(&v, &p("/a"), &Change::Open(p("/b"))),
            Err(Refused::OutOfReach)
        );
    }

    #[test]
    fn a_view_with_a_repeated_tab_does_not_decode() {
        assert!(serde_json::from_str::<View>(r#"{"tabs":["/a","/a"]}"#).is_err());
    }

    #[test]
    fn a_view_round_trips_as_tabs() {
        let v = apply(&View::empty(), &root(), &Change::Open(p("/a"))).unwrap();
        let text = serde_json::to_string(&v).unwrap();
        assert_eq!(text, r#"{"tabs":["/a"]}"#);
        assert_eq!(serde_json::from_str::<View>(&text).unwrap(), v);
    }

    #[test]
    fn the_schema_describes_tabs() {
        let schema = serde_json::to_value(schemars::schema_for!(View)).unwrap();
        assert_eq!(schema["properties"]["tabs"]["type"], "array");
    }

    #[test]
    fn refusals_are_named_on_the_wire() {
        assert_eq!(Refused::OutOfReach.name(), "OutOfReach");
        assert_eq!(Refused::NoTab.name(), "NoTab");
    }
}
