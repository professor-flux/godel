//! A view is the ordered tabs a caller keeps; `apply` and `see` are pure.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use wire::Path;

use crate::arrange::{Arrangement, check};

/// The name of a view.
pub type Name = wire::Segment;

/// A place in the tree kept as a tab, with how it arranges its panes; none is
/// the default arrangement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Tab {
    path: Path,
    arrangement: Option<Arrangement>,
}

impl Tab {
    /// The tab's place in the tree.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How the tab arranges its panes; none is the default.
    pub fn arrangement(&self) -> Option<&Arrangement> {
        self.arrangement.as_ref()
    }
}

/// The tabs a caller reaches, in the order opened; no path is in it twice, and
/// every arrangement is well formed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "ViewFields")]
pub struct View {
    tabs: Vec<Tab>,
}

/// The wire shape of a [`View`], before its tabs are checked.
#[derive(Deserialize, JsonSchema)]
#[schemars(rename = "View")]
struct ViewFields {
    tabs: Vec<Tab>,
}

/// A view that lists a tab twice, or arranges one badly.
#[derive(Debug, thiserror::Error)]
enum BadView {
    #[error("tab {0} is listed twice")]
    Repeated(Path),
    #[error("tab {0} has a bad arrangement")]
    Arranged(Path),
}

impl TryFrom<ViewFields> for View {
    type Error = BadView;

    fn try_from(fields: ViewFields) -> Result<View, BadView> {
        for (i, tab) in fields.tabs.iter().enumerate() {
            if fields.tabs[..i].iter().any(|t| t.path == tab.path) {
                return Err(BadView::Repeated(tab.path.clone()));
            }
            if let Some(arrangement) = &tab.arrangement
                && check(&tab.path, arrangement).is_err()
            {
                return Err(BadView::Arranged(tab.path.clone()));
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
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// The tabs' paths, in the order opened.
    pub fn paths(&self) -> Vec<&Path> {
        self.tabs.iter().map(Tab::path).collect()
    }

    /// Whether `path` is a tab of the view.
    pub fn holds(&self, path: &Path) -> bool {
        self.tabs.iter().any(|t| t.path == *path)
    }
}

/// A change to a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Add a tab at the end; already open is no change, and keeps its arrangement.
    Open(Path),
    /// Remove a tab, and its arrangement.
    Close(Path),
    /// Set a tab's arrangement; none is the default.
    Arrange(Path, Option<Arrangement>),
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
    /// The arrangement repeats a path, holds one outside the tab, or has a
    /// split that is not normal.
    #[error("the arrangement is not well formed")]
    BadArrangement,
}

impl Refused {
    /// The refusal's name on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            Refused::OutOfReach => "OutOfReach",
            Refused::NoTab => "NoTab",
            Refused::BadArrangement => "BadArrangement",
        }
    }
}

/// Apply `change` for `caller`: reach is checked first, then the tab, then
/// the arrangement.
pub fn apply(view: &View, caller: &Path, change: &Change) -> Result<View, Refused> {
    let (Change::Open(target) | Change::Close(target) | Change::Arrange(target, _)) = change;
    if !target.is_at_or_below(caller) {
        return Err(Refused::OutOfReach);
    }
    let mut tabs = view.tabs.clone();
    let at = tabs.iter().position(|t| t.path == *target);
    match change {
        Change::Open(t) => {
            if at.is_none() {
                tabs.push(Tab {
                    path: t.clone(),
                    arrangement: None,
                });
            }
        }
        Change::Close(_) => {
            tabs.remove(at.ok_or(Refused::NoTab)?);
        }
        Change::Arrange(t, arrangement) => {
            let at = at.ok_or(Refused::NoTab)?;
            if let Some(arrangement) = arrangement {
                check(t, arrangement)?;
            }
            tabs[at].arrangement = arrangement.clone();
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
            .filter(|t| t.path.is_at_or_below(&reach))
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
        assert_eq!(v.paths(), [&p("/a"), &p("/b")]);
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
        let text =
            r#"{"tabs":[{"path":"/a","arrangement":null},{"path":"/a","arrangement":null}]}"#;
        assert!(serde_json::from_str::<View>(text).is_err());
    }

    #[test]
    fn a_view_round_trips_as_tabs() {
        let v = apply(&View::empty(), &root(), &Change::Open(p("/a"))).unwrap();
        let text = serde_json::to_string(&v).unwrap();
        assert_eq!(text, r#"{"tabs":[{"path":"/a","arrangement":null}]}"#);
        assert_eq!(serde_json::from_str::<View>(&text).unwrap(), v);
    }

    #[test]
    fn the_old_shape_does_not_decode() {
        assert!(serde_json::from_str::<View>(r#"{"tabs":["/a"]}"#).is_err());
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
        assert_eq!(Refused::BadArrangement.name(), "BadArrangement");
    }
}
