//! `godel guide`: one page on where a session is, who is beside it, what it
//! may touch, and how it publishes. It names no agent, so any agent CLI can
//! run it.

use std::collections::BTreeMap;

use wire::Path;

use crate::{Mark, Place, Session, Sibling, Status};

/// The most sessions beside this one the page lists; the rest are counted,
/// so the page stays one page however many there are.
pub const SHOWN: usize = 8;

/// The sessions the page lists: running ones first, then by label.
pub fn shown(place: &Place) -> Vec<&Sibling> {
    let mut siblings: Vec<&Sibling> = place.siblings.iter().collect();
    siblings.sort_by(|a, b| {
        (!a.running, &a.label, a.session.path()).cmp(&(!b.running, &b.label, b.session.path()))
    });
    siblings.truncate(SHOWN);
    siblings
}

/// What a sibling is doing: its status where it runs and the hub holds one.
fn doing(sibling: &Sibling, statuses: &BTreeMap<Path, Status>) -> String {
    if !sibling.running {
        return "stopped".into();
    }
    match statuses.get(sibling.session.path()) {
        None => "running".into(),
        Some(Status::Idle) => "idle".into(),
        Some(Status::Working { .. }) => "working".into(),
        Some(Status::Waiting { .. }) => "waiting for the user".into(),
        Some(Status::Done { report: Mark::Ok }) => "done".into(),
        Some(Status::Done {
            report: Mark::Missing,
        }) => "done, with no report".into(),
        Some(Status::Failed) => "failed".into(),
        Some(Status::Ended) => "ended".into(),
    }
}

/// The page, from where workspaces places the session, or none where it
/// gave nothing, and each listed sibling's status.
pub fn page(session: &Session, place: Option<&Place>, statuses: &BTreeMap<Path, Status>) -> String {
    let mut page = String::new();
    let parent = session.path().parent();
    let mut line = |text: &str| {
        page.push_str(text);
        page.push('\n');
    };
    // Without workspaces nothing on the page is live.
    let live = if place.is_some() {
        ", read from godel just now"
    } else {
        ""
    };
    line(&format!("godel guide for {session}{live}."));
    line("");
    line("Where you are");
    match place {
        Some(place) => {
            let project = place.named.project.as_deref().unwrap_or("none");
            line(&format!("  project  {project}  {parent}"));
            line(&format!("  you      {}  {session}", place.named.label));
            line(&format!("  folder   {}", place.folder));
        }
        None => line(&format!(
            "  you      {session}; workspaces gave no labels, so none are shown"
        )),
    }
    line("");
    if let Some(place) = place {
        line("Who is nearby: the other sessions beside you");
        let listed = shown(place);
        if listed.is_empty() {
            line("  none");
        }
        for sibling in &listed {
            line(&format!(
                "  {}  {}  {}",
                sibling.label,
                sibling.session,
                doing(sibling, statuses)
            ));
        }
        let rest: Vec<_> = place
            .siblings
            .iter()
            .filter(|s| !listed.iter().any(|l| l.session == s.session))
            .collect();
        if !rest.is_empty() {
            let running = rest.iter().filter(|s| s.running).count();
            line(&format!("  and {} more, {running} running", rest.len()));
        }
        if !place.siblings.is_empty() {
            line("  read one's last report: godel hub latest report --owner SESSION_PATH");
        }
        line("");
    }
    line("What you may do");
    if parent.is_root() {
        line("  Read anything at or below /.");
    } else {
        line(&format!(
            "  Read anything at or below {parent}: your project and every session in it."
        ));
    }
    // A session in a project also writes its project's topics and controls
    // its project's plain processes.
    if parent.is_root() {
        line(&format!(
            "  Change only your own topics and what is below {session}: processes you start."
        ));
    } else {
        line(&format!(
            "  Change only your project's topics, your own, and what is below {session}: processes you start,"
        ));
        line("  and start, run, rename or end your project's plain processes.");
    }
    line("");
    // Each call names its topic, and the hub takes the caller as its owner.
    line("What to publish, from your shell");
    line("  report, when a turn of real work ends; needs_you is what the user must do, or empty:");
    line(
        r#"    godel hub publish report '{"summary":"...","produced":"...","checks":"...","needs_you":"..."}'"#,
    );
    line("  tasks, whenever your plan changes; the whole list, each todo, doing, blocked or done:");
    line(r#"    godel hub publish tasks '{"tasks":[{"title":"...","state":"todo"}]}'"#);
    line(
        "  memory, what a later session would otherwise rediscover; one topic each, declared first, deleted once stale:",
    );
    line(r#"    godel hub declare memory/NAME '{"kind":"State","shape":{"type":"object"}}'"#);
    line(r#"    godel hub publish memory/NAME '{"title":"...","text":"..."}'"#);
    line(r#"    godel hub publish memory/NAME '{"deleted":true}'"#);
    line("  facts, when the user asks for the same thing twice; keep each current:");
    line(r#"    godel hub declare facts/NAME '{"kind":"State","shape":{"type":"object"}}'"#);
    line(r#"    godel hub publish facts/NAME '{...}'"#);
    if !parent.is_root() {
        let project = shell_words::quote(&parent.to_string()).into_owned();
        line(&format!(
            "  your project's memory and facts, which any session in it may write or remove: add --owner {project}, as in"
        ));
        line(&format!(
            r#"    godel hub publish memory/NAME '{{"title":"...","text":"..."}}' --owner {project}"#
        ));
    }
    line("");
    line(
        "More: godel guide board, when the user asks for a live board; godel hub --help and godel workspaces --help; add --help after any call.",
    );
    page
}

/// `godel guide board`: how to build the user a live board of the hub's
/// topics, at the session's real paths. Its own page, so the guide stays one.
pub fn board(session: &Session) -> String {
    let parent = session.path().parent();
    // A board lives directly in the project, where it reads every session in
    // it and outlives the one that started it; a session with no project
    // keeps it below itself.
    let home = if parent.is_root() {
        session.path().clone()
    } else {
        parent
    };
    let home = shell_words::quote(&home.to_string()).into_owned();
    let you = shell_words::quote(&session.to_string()).into_owned();
    let lines = [
        format!("godel guide board for {you}: a live board, built when the user asks for one."),
        String::new(),
        "A board is a small program that reads the hub's topics and draws them, in a pane".into(),
        "of the project's tab; it redraws whenever any session publishes. What it shows".into(),
        "and how it looks are the user's to say.".into(),
        String::new(),
        "1. Read what the topics hold. Subscribe prints each topic's shape (Declared) and".into(),
        "   each state's current value (Published), then Live, then each new shape, publish".into(),
        "   or removal (Removed) as it lands. It never ends by itself: to only read the".into(),
        "   topics, stop it at Live.".into(),
        format!("    godel hub subscribe --owner {home} --json"),
        String::new(),
        "2. Write the program, in any language: it runs that same subscribe, keeps each".into(),
        "   topic's latest value, drops a removed one, and on every event redraws the whole".into(),
        "   screen and flushes. Where the subscribe exits, it forgets what it kept and".into(),
        "   subscribes again. It only reads: a board never publishes.".into(),
        String::new(),
        "3. Start it as a plain process of godel's in the project, not as a change to your".into(),
        "   own interface. It runs in the project's folder: give the program's full path,".into(),
        "   and its own runner where this one says python3:".into(),
        format!(
            r#"    godel workspaces start {home} board '{{"argv":["python3","BOARD_FILE"],"env":[]}}' '"Plain"'"#
        ),
        String::new(),
        "4. To change it, edit the program, end the board at the path the start printed,".into(),
        "   and start it again with the same call:".into(),
        "    godel workspaces end BOARD_PATH".into(),
    ];
    let mut page = lines.join("\n");
    page.push('\n');
    page
}
