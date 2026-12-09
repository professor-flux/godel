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
        line(
            "  and start, run, rename or end your project's plain processes. Read what the user sent your project with godel inbox list; once you use an item, godel inbox done ITEM.",
        );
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
    // The title names no path, so no path makes it wider than the page.
    let lines = [
        "godel guide board: a live board for the user".to_owned(),
        String::new(),
        "Build a live board when the user asks for one: a small program that draws the".into(),
        "hub's topics in a pane of the project's tab. What it shows is the user's to".into(),
        "say; how it draws is step 3, and steps 4 and 6 check it fits and reads well.".into(),
        String::new(),
        "1. Read what the topics hold. Subscribe prints each topic's shape (Declared)".into(),
        "   and each state's current value (Published), then Live, then each new shape,".into(),
        "   publish or removal (Removed) as it lands. It never ends by itself: to only".into(),
        "   read the topics, stop it at Live.".into(),
        format!("    godel hub subscribe --owner {home} --json"),
        String::new(),
        "2. Write the program, in any language: it runs that same subscribe, keeps each".into(),
        "   topic's latest value and drops a removed one. Until Live it draws a frame".into(),
        "   that says it is waiting for the hub; it draws the first frame at Live,".into(),
        "   then after each event. Where the subscribe exits, it forgets what it kept".into(),
        "   and subscribes again. It only reads: a board never publishes. Given a file".into(),
        "   of events as its argument instead, it reads it, draws one frame and exits:".into(),
        "   plain lines, no alternate screen, no colour.".into(),
        String::new(),
        "3. Draw every frame by these rules:".into(),
        "   - Size: read it before every frame from the terminal (TIOCGWINSZ, not".into(),
        "     COLUMNS or LINES, which can be stale), and redraw on SIGWINCH; only given".into(),
        "     a file, with no terminal, use COLUMNS and LINES.".into(),
        "   - Fit: no line wider than the columns less one (the last column stays".into(),
        "     empty: ESC[K there erases it), no frame longer than the rows; cut text".into(),
        "     with an ellipsis, never wrap; fold the rest into one line, as \"+5 more\".".into(),
        "   - Values: replace every control character in a value (newline, tab, ESC,".into(),
        "     others) with a space before measuring or drawing it, and show".into(),
        "     a value of an unexpected type as missing, never crash.".into(),
        "   - Width: pad by display width, where escape codes count zero and emoji or".into(),
        "     wide symbols 2 (better: avoid them). Reset colour (ESC[0m) before padding.".into(),
        "   - Columns: widths from the data, each capped at the room left on the line;".into(),
        "     when narrow, drop or fold the least important columns first. Each column".into(),
        "     ends with at least one space, so a cut value never runs into the next.".into(),
        "     Text left-aligned, numbers right-aligned.".into(),
        "   - Layout: a margin of 1-2 columns; a title line with what the board shows".into(),
        "     and the time of its last change, then a blank row; a blank row between".into(),
        "     sections. In a narrow pane a rule with a count reads better than a table".into(),
        "     header, as \"-- sessions (4) -----\"; secondary text dim (ESC[2m).".into(),
        "   - Colour only with a meaning, readable without it, beside its state's word:".into(),
        "     red blocked or failed, yellow working, green done.".into(),
        "   - Empty: say what is missing (\"no tasks published yet\"), never a blank pane.".into(),
        "   - Redraw in place: at start enter the alternate screen and hide the cursor".into(),
        "     (ESC[?1049h ESC[?25l). Each frame is one write, then flush, of".into(),
        "     ESC[H, each line followed by ESC[K, then ESC[J; never ESC[2J, and".into(),
        "     never a newline after the last row. On exit, SIGINT, SIGTERM and SIGHUP".into(),
        "     write ESC[0m ESC[?25h ESC[?1049l: reset colour, show the cursor and".into(),
        "     leave the alternate screen.".into(),
        String::new(),
        "4. Check it before starting. Save what step 1 printed, up to Live, as SAMPLE,".into(),
        "   add events with long labels, control characters and more rows than fit,".into(),
        "   and run it small and at the size it starts at, with its own runner where".into(),
        "   this page says python3. Read each frame;".into(),
        "   fix any line too wide, any frame too long, or any column out of line.".into(),
        "    COLUMNS=60 LINES=15 python3 BOARD_FILE SAMPLE".into(),
        "    COLUMNS=80 LINES=24 python3 BOARD_FILE SAMPLE".into(),
        String::new(),
        "5. Start it as a plain process in the project, not as a change to your own".into(),
        "   interface. It runs in the project's folder: give the program's full path.".into(),
        r#"   Each start prints JSON whose "path" is BOARD_PATH, a new one every time."#.into(),
        format!(
            r#"    godel workspaces start {home} board '{{"argv":["python3","BOARD_FILE"],"env":[]}}' '"Plain"'"#
        ),
        String::new(),
        "6. Look before you say it is done. This prints ROWSxCOLS, its size, ending in".into(),
        "   exited CODE or exited signal N if it has stopped, then its screen as text:".into(),
        "    godel screen BOARD_PATH".into(),
        "   A board starts at 24x80 and takes its pane's size once a view shows the".into(),
        "   project's tab: at 24x80 or a blank frame, wait and look again a few times;".into(),
        "   if it stays 24x80, ask the user to open the project's tab, then look again.".into(),
        "   Blank at the pane's size is a bug in the board. Check it at that size:".into(),
        "    COLUMNS=COLS LINES=ROWS python3 BOARD_FILE SAMPLE".into(),
        "   If it exited, stays blank or has a wrong line, fix it, end it, start it and".into(),
        "   look again. Only then tell the user it is done: once you have seen a frame".into(),
        "   at a size other than 24x80, or the user says the project's tab is open.".into(),
        String::new(),
        "7. To change it: edit, check, end it, start it again and look again:".into(),
        "    godel workspaces end BOARD_PATH".into(),
    ];
    let mut page = lines.join("\n");
    page.push('\n');
    page
}
