//! The process table, as `/bin/ps -axo pid=,ppid=,pgid=,stat=,lstart=`
//! prints it, and the processes of a scope in it.

use std::collections::BTreeSet;

/// A process: its pid, parent, group, start time and whether it is a zombie.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub(crate) struct Proc {
    pub(crate) pid: u32,
    pub(crate) ppid: u32,
    pub(crate) pgid: u32,
    pub(crate) start: String,
    pub(crate) zombie: bool,
}

/// The processes in `ps`'s output; a line it cannot read is skipped.
pub(crate) fn parse(ps: &str) -> Vec<Proc> {
    ps.lines().filter_map(line).collect()
}

fn line(text: &str) -> Option<Proc> {
    let (pid, rest) = field(text)?;
    let (ppid, rest) = field(rest)?;
    let (pgid, rest) = field(rest)?;
    let (stat, rest) = field(rest)?;
    let start = rest.trim();
    if start.is_empty() {
        return None;
    }
    Some(Proc {
        pid: pid.parse().ok()?,
        ppid: ppid.parse().ok()?,
        pgid: pgid.parse().ok()?,
        start: start.to_owned(),
        zombie: stat.starts_with('Z'),
    })
}

/// The next word of `text`, and what follows it.
fn field(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let end = text.find(char::is_whitespace)?;
    Some(text.split_at(end))
}

/// The processes of a scope whose members were `known`, as `(pid, start)`:
/// those of `known` still running, and, until nothing more joins, every
/// child of a member and every process in a member's group, or in one of
/// `groups`, those of members found before that still hold a process, to
/// which this adds its own.
/// Neither init (pid 1) nor its group joins, and a zombie is not running.
pub(crate) fn members(
    table: &[Proc],
    groups: &mut BTreeSet<u32>,
    known: &BTreeSet<(u32, String)>,
) -> BTreeSet<(u32, String)> {
    // A group with no process left has ended, and its id may be reused.
    groups.retain(|g| table.iter().any(|p| p.pgid == *g));
    let live: Vec<&Proc> = table.iter().filter(|p| !p.zombie && p.pid > 1).collect();
    let key = |p: &Proc| (p.pid, p.start.clone());
    let mut found: BTreeSet<(u32, String)> = live
        .iter()
        .map(|p| key(p))
        .filter(|k| known.contains(k))
        .collect();
    loop {
        let in_found: Vec<&&Proc> = live.iter().filter(|p| found.contains(&key(p))).collect();
        let pids: BTreeSet<u32> = in_found.iter().map(|p| p.pid).collect();
        groups.extend(in_found.iter().map(|p| p.pgid).filter(|g| *g > 1));
        let joining: Vec<(u32, String)> = live
            .iter()
            .filter(|p| pids.contains(&p.ppid) || groups.contains(&p.pgid))
            .map(|p| key(p))
            .filter(|k| !found.contains(k))
            .collect();
        if joining.is_empty() {
            return found;
        }
        found.extend(joining);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, ppid: u32, pgid: u32) -> Proc {
        Proc {
            pid,
            ppid,
            pgid,
            start: format!("s{pid}"),
            zombie: false,
        }
    }

    fn known(pids: &[u32]) -> BTreeSet<(u32, String)> {
        pids.iter().map(|p| (*p, format!("s{p}"))).collect()
    }

    #[test]
    fn parse_reads_ps_lines() {
        let ps = "   10     1    10 Ss   Wed Nov  4 20:36:00 2026    \n\
                  \x20  11    10    10 Z+   Thu Nov  5 06:29:06 2026\n";
        assert_eq!(
            parse(ps),
            vec![
                Proc {
                    pid: 10,
                    ppid: 1,
                    pgid: 10,
                    start: "Wed Nov  4 20:36:00 2026".into(),
                    zombie: false,
                },
                Proc {
                    pid: 11,
                    ppid: 10,
                    pgid: 10,
                    start: "Thu Nov  5 06:29:06 2026".into(),
                    zombie: true,
                },
            ]
        );
    }

    #[test]
    fn members_follow_children_and_groups() {
        let table = [
            proc(10, 1, 10),
            proc(11, 10, 11),
            proc(12, 11, 12),
            proc(13, 1, 11),
            proc(14, 1, 14),
        ];
        assert_eq!(
            members(&table, &mut BTreeSet::new(), &known(&[10])),
            known(&[10, 11, 12, 13])
        );
    }

    #[test]
    fn members_keep_an_orphaned_member() {
        let table = [proc(11, 1, 11), proc(14, 1, 14)];
        assert_eq!(
            members(&table, &mut BTreeSet::new(), &known(&[10, 11])),
            known(&[11])
        );
    }

    /// A child forked into a member's group, whose parent then died on the
    /// hang-up before the next read, is still found.
    #[test]
    fn members_keep_a_found_group() {
        let mut groups = BTreeSet::new();
        let first = [proc(10, 1, 10), proc(11, 10, 11)];
        assert_eq!(
            members(&first, &mut groups, &known(&[10])),
            known(&[10, 11])
        );
        let then = [proc(12, 1, 11)];
        assert_eq!(members(&then, &mut groups, &known(&[10, 11])), known(&[12]));
    }

    /// A group seen empty has ended: a stranger that leads a new group of
    /// that id later does not join.
    #[test]
    fn members_forget_an_ended_group() {
        let mut groups = BTreeSet::new();
        let first = [proc(10, 1, 10), proc(11, 10, 11)];
        members(&first, &mut groups, &known(&[10]));
        let ended = [proc(10, 1, 10)];
        members(&ended, &mut groups, &known(&[10, 11]));
        let stranger = [proc(10, 1, 10), proc(11, 1, 11)];
        let mut reused = stranger.to_vec();
        reused[1].start = "later".into();
        assert_eq!(members(&reused, &mut groups, &known(&[10])), known(&[10]));
    }

    #[test]
    fn members_skip_a_reused_pid() {
        let table = [proc(10, 1, 10), proc(11, 10, 10)];
        let known = BTreeSet::from([(10, "A".to_owned())]);
        assert_eq!(
            members(&table, &mut BTreeSet::new(), &known),
            BTreeSet::new()
        );
    }

    #[test]
    fn members_skip_zombies_and_init() {
        let mut zombie = proc(11, 10, 11);
        zombie.zombie = true;
        let table = [
            proc(1, 0, 1),
            proc(10, 1, 10),
            zombie,
            proc(13, 10, 1),
            proc(14, 1, 1),
        ];
        // init is never a member, and group 1 brings no one: 13 joins as
        // 10's child, 14 does not join for sharing 13's group.
        assert_eq!(
            members(&table, &mut BTreeSet::new(), &known(&[10, 1])),
            known(&[10, 13])
        );
    }
}
