//! The access rule: what a caller reaches with each kind of call.

use wire::Path;

use crate::{Caller, Refused};

/// The kinds of call, by what they reach.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Reach {
    /// `run`, `end`, `rename`: a path below the caller.
    Control,
    /// `attach`, `watch`: a path at or below the caller's workspace.
    View,
    /// `send`, `resize`: the caller itself.
    Input,
}

/// `OutOfReach` unless the rule lets `caller` touch `path`. The user, `/`,
/// reaches every node with every call, but no node is ever at `/`.
pub(crate) fn check(reach: Reach, caller: &Caller, path: &Path) -> Result<(), Refused> {
    let reaches = match reach {
        Reach::Control if path.is_root() => false,
        _ if caller.is_root() => true,
        Reach::Control => path.is_below(caller),
        Reach::View => path.is_at_or_below(&caller.parent()),
        Reach::Input => path == caller,
    };
    if reaches {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

/// `OutOfReach` unless `caller` controls what is made directly below
/// `parent`: the user, or a caller `parent` is at or below. So only the
/// user makes what is directly under `/`.
pub(crate) fn check_made(caller: &Caller, parent: &Path) -> Result<(), Refused> {
    if caller.is_root() || parent.is_at_or_below(caller) {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reaches(reach: Reach, caller: &str, path: &str) -> bool {
        let p = |t| Path::parse(t).unwrap();
        check(reach, &p(caller), &p(path)).is_ok()
    }

    #[test]
    fn control_reaches_below_the_caller() {
        assert!(reaches(Reach::Control, "/a", "/a/b"));
        assert!(reaches(Reach::Control, "/a", "/a/b/c"));
        assert!(!reaches(Reach::Control, "/a", "/a"));
        assert!(!reaches(Reach::Control, "/a", "/ab"));
        assert!(!reaches(Reach::Control, "/", "/"));
        assert!(reaches(Reach::Control, "/", "/a"));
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
        let made = |caller, parent| {
            let p = |t| Path::parse(t).unwrap();
            check_made(&p(caller), &p(parent)).is_ok()
        };
        assert!(made("/", "/"));
        assert!(made("/", "/p/s"));
        assert!(!made("/p", "/"));
        assert!(made("/p/s", "/p/s"));
        assert!(made("/p/s", "/p/s/x"));
        assert!(!made("/p/s", "/p"));
        assert!(!made("/p/s", "/p/t"));
    }

    #[test]
    fn input_reaches_the_caller_itself() {
        assert!(reaches(Reach::Input, "/a", "/a"));
        assert!(!reaches(Reach::Input, "/a", "/a/b"));
        assert!(!reaches(Reach::Input, "/a/b", "/a"));
        assert!(reaches(Reach::Input, "/", "/a/b"));
    }
}
