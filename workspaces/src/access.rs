//! The access rule: what a caller reaches with each kind of call.

use wire::Path;

use crate::{Caller, Error, Failed, Kind, Refused};

/// The kinds of call that reach by path alone; a control call, which a
/// session's reach in its project widens, is checked by [`check_control`]
/// and [`check_start`].
#[derive(Clone, Copy, Debug)]
pub(crate) enum Reach {
    /// `attach`, `watch`: a path at or below the caller's workspace.
    View,
    /// `send`, `resize`: the caller itself.
    Input,
}

/// What the tree knows of the node at a path, as far as the rule needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    /// A project.
    Project,
    /// A process of this kind.
    Process(Kind),
    /// No node, or one whose kind is not yet settled.
    Nothing,
    /// Only the kept tree, not yet read, can say.
    Unread,
}

/// What the tree knows of each node.
pub(crate) trait Kinds {
    /// What is known of the node at `path`.
    fn known(&self, path: &Path) -> Known;
}

/// `OutOfReach` unless the rule lets `caller` touch `path`. The user, `/`,
/// reaches every node with every call.
pub(crate) fn check(reach: Reach, caller: &Caller, path: &Path) -> Result<(), Refused> {
    let reaches = match reach {
        _ if caller.is_root() => true,
        Reach::View => path.is_at_or_below(&caller.parent()),
        Reach::Input => path == caller,
    };
    if reaches {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

/// For `run`, `end` and `rename`: `OutOfReach` unless `path` is below
/// `caller`, or `caller` is a session and `path` a plain process directly
/// in its project. The user reaches every node, but no node is ever at
/// `/`.
pub(crate) fn check_control(caller: &Caller, path: &Path, kinds: &impl Kinds) -> Result<(), Error> {
    if path.is_root() {
        return Err(Refused::OutOfReach.into());
    }
    if caller.is_root() || path.is_below(caller) {
        return Ok(());
    }
    match its_project(caller) {
        Some(project) if path.parent() == project => {
            in_project(caller, &project, Some(path), kinds)
        }
        _ => Err(Refused::OutOfReach.into()),
    }
}

/// For `make`: `OutOfReach` unless `caller` is the user, who alone makes
/// what is directly under `/`.
pub(crate) fn check_make(caller: &Caller) -> Result<(), Refused> {
    if caller.is_root() {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

/// For `start`: `OutOfReach` unless `caller` controls what is made directly
/// below `parent`: the user, a caller `parent` is at or below, or a session
/// starting a plain process directly in its project.
pub(crate) fn check_start(
    caller: &Caller,
    parent: &Path,
    kind: Kind,
    kinds: &impl Kinds,
) -> Result<(), Error> {
    if caller.is_root() || parent.is_at_or_below(caller) {
        return Ok(());
    }
    match its_project(caller) {
        Some(project) if kind == Kind::Plain && *parent == project => {
            in_project(caller, &project, None, kinds)
        }
        _ => Err(Refused::OutOfReach.into()),
    }
}

/// The project `caller` would be a session in, by its path alone: its
/// parent, if that is directly under `/`, where a project alone can be.
fn its_project(caller: &Caller) -> Option<Path> {
    let parent = caller.parent();
    (!parent.is_root() && parent.parent().is_root()).then_some(parent)
}

/// Whether the tree has `caller` a session in `project`, and `tool`, if
/// given, a plain process there. A node known to be otherwise refuses;
/// failing that, one only the unread tree can give fails.
fn in_project(
    caller: &Caller,
    project: &Path,
    tool: Option<&Path>,
    kinds: &impl Kinds,
) -> Result<(), Error> {
    let needs = [
        (Some(project), Known::Project),
        (Some(caller), Known::Process(Kind::Session)),
        (tool, Known::Process(Kind::Plain)),
    ];
    let mut unread = false;
    for (path, needed) in needs {
        let Some(path) = path else { continue };
        match kinds.known(path) {
            known if known == needed => {}
            Known::Unread => unread = true,
            _ => return Err(Refused::OutOfReach.into()),
        }
    }
    if unread {
        Err(Failed::unread().into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn p(text: &str) -> Path {
        Path::parse(text).unwrap()
    }

    /// A tree that knows what it is given, and nothing elsewhere.
    #[derive(Default)]
    struct Tree(BTreeMap<Path, Known>);

    impl Tree {
        fn of(nodes: &[(&str, Known)]) -> Tree {
            Tree(nodes.iter().map(|(t, k)| (p(t), *k)).collect())
        }
    }

    impl Kinds for Tree {
        fn known(&self, path: &Path) -> Known {
            self.0.get(path).copied().unwrap_or(Known::Nothing)
        }
    }

    const PLAIN: Known = Known::Process(Kind::Plain);
    const SESSION: Known = Known::Process(Kind::Session);

    /// Two projects: `/p` with sessions `s` and `t`, a plain process `b`,
    /// and `c` in `s`; `/q` with a session `u` and a plain `d`; a session
    /// `/o` of the old level, holding `k`; a plain `/x`.
    fn tree() -> Tree {
        Tree::of(&[
            ("/p", Known::Project),
            ("/p/s", SESSION),
            ("/p/t", SESSION),
            ("/p/b", PLAIN),
            ("/p/s/c", PLAIN),
            ("/p/t/c", PLAIN),
            ("/q", Known::Project),
            ("/q/u", SESSION),
            ("/q/d", PLAIN),
            ("/o", SESSION),
            ("/o/k", PLAIN),
            ("/x", PLAIN),
        ])
    }

    fn controls(tree: &Tree, caller: &str, path: &str) -> Result<(), Error> {
        check_control(&p(caller), &p(path), tree)
    }

    fn makes(tree: &Tree, caller: &str, parent: &str, kind: Kind) -> Result<(), Error> {
        check_start(&p(caller), &p(parent), kind, tree)
    }

    fn reaches(reach: Reach, caller: &str, path: &str) -> bool {
        check(reach, &p(caller), &p(path)).is_ok()
    }

    const OUT: Result<(), Error> = Err(Error::Refused(Refused::OutOfReach));

    #[test]
    fn control_reaches_below_the_caller() {
        let none = Tree::default();
        assert!(controls(&none, "/a", "/a/b").is_ok());
        assert!(controls(&none, "/a", "/a/b/c").is_ok());
        assert_eq!(controls(&none, "/a", "/a"), OUT);
        assert_eq!(controls(&none, "/a", "/ab"), OUT);
        assert_eq!(controls(&none, "/", "/"), OUT);
        assert!(controls(&none, "/", "/a").is_ok());
    }

    #[test]
    fn view_reaches_the_callers_workspace() {
        assert!(reaches(Reach::View, "/a/b", "/a"));
        assert!(reaches(Reach::View, "/a/b", "/a/bc"));
        assert!(!reaches(Reach::View, "/a/b/c", "/a/bc"));
        assert!(!reaches(Reach::View, "/a/b", "/"));
        assert!(reaches(Reach::View, "/a", "/"));
    }

    #[test]
    fn what_is_made_is_controlled_by_the_caller() {
        let none = Tree::default();
        let made = |caller, parent| makes(&none, caller, parent, Kind::Plain).is_ok();
        assert!(check_make(&p("/")).is_ok());
        assert_eq!(check_make(&p("/p")), Err(Refused::OutOfReach));
        assert!(made("/", "/"));
        assert!(made("/", "/p/s"));
        assert!(!made("/p", "/"));
        assert!(made("/p/s", "/p/s"));
        assert!(made("/p/s", "/p/s/x"));
        assert!(!made("/p/s", "/p"));
        assert!(!made("/p/s", "/p/t"));
    }

    #[test]
    fn a_session_controls_its_projects_plain_processes() {
        let tree = tree();
        assert!(controls(&tree, "/p/s", "/p/b").is_ok());
        assert!(makes(&tree, "/p/s", "/p", Kind::Plain).is_ok());
        // A session, the session itself, the project, nothing, what is in
        // a sibling, and what is in another project, stay out.
        for path in ["/p/t", "/p/s", "/p", "/p/none", "/p/t/c", "/q/d", "/x"] {
            assert_eq!(controls(&tree, "/p/s", path), OUT, "/p/s controls {path}");
        }
        assert_eq!(makes(&tree, "/p/s", "/p", Kind::Session), OUT);
        assert_eq!(makes(&tree, "/p/s", "/q", Kind::Plain), OUT);
        assert_eq!(makes(&tree, "/p/s", "/", Kind::Plain), OUT);
        // A plain process in the project, and one in a session, get nothing
        // new.
        for caller in ["/p/b", "/p/s/c"] {
            assert_eq!(controls(&tree, caller, "/p/b"), OUT, "{caller}");
            assert_eq!(controls(&tree, caller, "/p/s"), OUT, "{caller}");
            assert_eq!(makes(&tree, caller, "/p", Kind::Plain), OUT, "{caller}");
        }
        assert_eq!(controls(&tree, "/p/s/c", "/p/s/d"), OUT);
        // A session of the old level reaches below itself, and nothing
        // directly under `/`.
        assert!(controls(&tree, "/o", "/o/k").is_ok());
        assert_eq!(controls(&tree, "/o", "/x"), OUT);
        assert_eq!(makes(&tree, "/o", "/", Kind::Plain), OUT);
    }

    #[test]
    fn an_unread_kind_the_rule_needs_fails() {
        let unread = |path: &str| {
            let mut tree = tree();
            tree.0.insert(p(path), Known::Unread);
            tree
        };
        let failed = |result: Result<(), Error>| matches!(result, Err(Error::Failed(_)));
        for path in ["/p", "/p/s", "/p/b"] {
            let tree = unread(path);
            assert!(failed(controls(&tree, "/p/s", "/p/b")), "{path} unread");
        }
        assert!(failed(makes(&unread("/p/s"), "/p/s", "/p", Kind::Plain)));
        assert!(failed(makes(&unread("/p"), "/p/s", "/p", Kind::Plain)));
        // What is known otherwise refuses, read or not.
        assert_eq!(controls(&unread("/p"), "/p/s", "/p/t"), OUT);
        assert_eq!(controls(&unread("/p/t"), "/p/b", "/p/t"), OUT);
        // So do the paths alone, whatever is unread.
        let all = Tree::of(&[("/p", Known::Unread), ("/p/s", Known::Unread)]);
        assert_eq!(controls(&all, "/p/s", "/p/t/c"), OUT);
        assert_eq!(makes(&all, "/p/s", "/p", Kind::Session), OUT);
        assert_eq!(controls(&all, "/p/s", "/q/d"), OUT);
        // A project is directly under `/`, so nothing deeper is asked of the
        // tree.
        let deep = Tree::of(&[("/p/s", Known::Unread), ("/p/s/c", Known::Unread)]);
        assert_eq!(controls(&deep, "/p/s/c", "/p/s/d"), OUT);
        assert_eq!(makes(&deep, "/p/s/c", "/p/s", Kind::Plain), OUT);
    }

    #[test]
    fn input_reaches_the_caller_itself() {
        assert!(reaches(Reach::Input, "/a", "/a"));
        assert!(!reaches(Reach::Input, "/a", "/a/b"));
        assert!(!reaches(Reach::Input, "/a/b", "/a"));
        assert!(reaches(Reach::Input, "/", "/a/b"));
    }
}
