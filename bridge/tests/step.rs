//! The bridge's rules, at the core's seam.

use bridge::{
    EVENTS, Entry, Failed, Held, LIMIT, Mark, Memory, Moment, Named, Session, Status, Step, Topics,
    Usage, hook_by_id, is_hook, is_line, line_by_id, rules, run, step,
};
use serde_json::{Value, json};
use wire::{Name, Path, Topic};

fn session() -> Session {
    Session::new(Path::parse("/notes").expect("a path")).expect("a session")
}

fn entry(seq: u64, value: Value) -> Option<Entry> {
    Some(Entry { seq, value })
}

fn status_of(status: Status) -> Option<Entry> {
    entry(1, serde_json::to_value(status).expect("a status"))
}

/// The status a step publishes, last if it publishes more.
fn published(step: &Step) -> Option<Status> {
    let (topic, value) = step.publish.last()?;
    assert_eq!(topic.to_string(), "/notes:status");
    Some(serde_json::from_value(value.clone()).expect("a status"))
}

fn after(moment: Moment, held: &Held) -> Option<Status> {
    published(&step(&session(), &moment, held))
}

#[test]
fn every_moment_gives_its_status() {
    let held = Held::default();
    let cases = [
        (Moment::Started, Status::Idle),
        (Moment::Prompted, Status::Working { worked: false }),
        (Moment::Ran, Status::Working { worked: true }),
        (
            Moment::Asked {
                tool: "Bash".into(),
            },
            Status::Waiting {
                waiting_on: "Bash".into(),
                worked: false,
            },
        ),
        (Moment::Stopped, Status::Done { report: Mark::Ok }),
        (Moment::Stumbled, Status::Failed),
        (Moment::Ended, Status::Ended),
    ];
    for (moment, status) in cases {
        assert_eq!(after(moment.clone(), &held), Some(status), "{moment:?}");
    }
}

#[test]
fn a_prompt_marks_the_turn_before_the_status() {
    let step = step(&session(), &Moment::Prompted, &Held::default());
    let topics: Vec<_> = step.publish.iter().map(|(t, _)| t.to_string()).collect();
    assert_eq!(topics, ["/notes:turn", "/notes:status"]);
}

#[test]
fn asking_keeps_whether_a_tool_ran() {
    let held = Held {
        status: status_of(Status::Working { worked: true }),
        ..Held::default()
    };
    let asked = Moment::Asked {
        tool: "Write".into(),
    };
    assert_eq!(
        after(asked, &held),
        Some(Status::Waiting {
            waiting_on: "Write".into(),
            worked: true,
        })
    );
}

#[test]
fn a_report_after_a_tool_is_ok() {
    // The status moved after the report; only the turn's number judges it.
    let held = Held {
        status: entry(
            9,
            serde_json::to_value(Status::Working { worked: true }).expect("a status"),
        ),
        turn: entry(4, json!({})),
        report: entry(6, json!({})),
        ..Held::default()
    };
    assert_eq!(
        after(Moment::Stopped, &held),
        Some(Status::Done { report: Mark::Ok })
    );
}

#[test]
fn a_tool_and_no_report_is_missing() {
    let cases = [None, entry(3, json!({}))];
    for report in cases {
        let held = Held {
            status: status_of(Status::Working { worked: true }),
            turn: entry(4, json!({})),
            report,
            ..Held::default()
        };
        assert_eq!(
            after(Moment::Stopped, &held),
            Some(Status::Done {
                report: Mark::Missing
            })
        );
    }
}

#[test]
fn a_tool_run_while_waiting_still_owes_a_report() {
    let held = Held {
        status: status_of(Status::Waiting {
            waiting_on: "Bash".into(),
            worked: true,
        }),
        turn: entry(4, json!({})),
        ..Held::default()
    };
    assert_eq!(
        after(Moment::Stopped, &held),
        Some(Status::Done {
            report: Mark::Missing
        })
    );
}

#[test]
fn a_turn_without_a_tool_owes_nothing() {
    let held = Held {
        status: status_of(Status::Working { worked: false }),
        turn: entry(4, json!({})),
        ..Held::default()
    };
    assert_eq!(
        after(Moment::Stopped, &held),
        Some(Status::Done { report: Mark::Ok })
    );
}

#[test]
fn an_unknown_value_reads_as_none() {
    let held = Held {
        status: entry(1, json!({"state": "from another build", "worked": true})),
        turn: entry(4, json!({})),
        ..Held::default()
    };
    assert_eq!(
        after(Moment::Stopped, &held),
        Some(Status::Done { report: Mark::Ok })
    );
    assert_eq!(Memory::read(&json!({"title": 1})), None);
}

#[test]
fn compaction_only_tells() {
    let step = step(&session(), &Moment::Compacted, &Held::default());
    assert!(step.publish.is_empty());
    assert!(step.tell);
}

#[test]
fn only_a_session_start_tells() {
    for moment in [
        Moment::Prompted,
        Moment::Ran,
        Moment::Stopped,
        Moment::Stumbled,
        Moment::Ended,
        Moment::Asked {
            tool: "Bash".into(),
        },
    ] {
        let step = step(&session(), &moment, &Held::default());
        assert!(!step.tell, "{moment:?}");
    }
}

#[test]
fn compaction_is_told_as_compaction_and_every_other_source_as_a_start() {
    let read =
        |source: &str| Moment::read(&json!({"hook_event_name": "SessionStart", "source": source}));
    assert_eq!(read("compact"), Some(Moment::Compacted));
    for source in ["startup", "resume", "clear", "fork"] {
        assert_eq!(read(source), Some(Moment::Started), "{source}");
    }
}

#[test]
fn a_subagents_moment_is_ignored() {
    for event in EVENTS {
        let moment = Moment::read(&json!({
            "hook_event_name": event,
            "agent_id": "a1",
            "tool_name": "Bash",
        }));
        assert_eq!(moment, None, "{event}");
    }
}

#[test]
fn every_event_is_read() {
    for event in EVENTS {
        let moment = Moment::read(&json!({"hook_event_name": event, "tool_name": "Bash"}));
        assert!(moment.is_some(), "{event}");
    }
    assert_eq!(Moment::read(&json!({"hook_event_name": "Setup"})), None);
}

#[test]
fn a_failed_tool_counts_as_run() {
    let moment = Moment::read(&json!({"hook_event_name": "PostToolUseFailure"}));
    assert_eq!(moment, Some(Moment::Ran));
}

#[test]
fn the_by_id_commands_keep_odd_words_whole() {
    let program = "/it's a $HOME/`x`\\";
    let theirs = "printf '%s' \"$(cat)\"; echo `date` it's";
    let hook = hook_by_id(program, "claude");
    assert_eq!(
        shell_words::split(&hook).expect("words"),
        [program, "bridge", "hook", "--by-id", "claude"]
    );
    let line = line_by_id(program, "claude", Some(theirs));
    assert_eq!(
        shell_words::split(&line).expect("words"),
        [
            program, "bridge", "line", "--by-id", "claude", "--then", theirs
        ]
    );
    let alone = line_by_id(program, "claude", None);
    assert_eq!(
        shell_words::split(&alone).expect("words"),
        [program, "bridge", "line", "--by-id", "claude"]
    );
    assert_eq!(
        hook_by_id("/opt/my godel", "claude"),
        "'/opt/my godel' bridge hook --by-id claude"
    );
}

#[test]
fn godels_own_commands_are_recognised_whatever_program_runs_them() {
    for hook in [
        hook_by_id("/opt/my godel", "claude"),
        hook_by_id("/old/godel", "claude"),
        "/old/godel bridge hook".to_owned(),
    ] {
        assert!(is_hook(&hook, "claude"), "{hook}");
    }
    for theirs in [
        "/opt/godel bridge hook --by-id pi",
        "/opt/godel bridge hook --by-id claude extra",
        "/opt/godel bridge line --by-id claude",
        "my-hook bridge hook-ish",
        "echo bridge hook",
        "bridge hook",
        "'unclosed",
        "",
    ] {
        assert!(!is_hook(theirs, "claude"), "{theirs}");
    }
    for line in [
        line_by_id("/opt/my godel", "claude", None),
        line_by_id("/old/godel", "claude", Some("echo 'hi'")),
    ] {
        assert!(is_line(&line, "claude"), "{line}");
    }
    for theirs in [
        "/opt/godel bridge line --by-id pi",
        "/opt/godel bridge line --by-id claude --then",
        "/opt/godel bridge line --by-id claude --else x",
        "/opt/godel bridge hook --by-id claude",
        "echo bridge line",
        "'unclosed",
    ] {
        assert!(!is_line(theirs, "claude"), "{theirs}");
    }
}

#[test]
fn the_start_names_the_session_by_its_labels_and_path() {
    let named = Named {
        label: "main".into(),
        project: Some("godel".into()),
    };
    let named = rules_of(Some(&named));
    assert!(
        named.starts_with("You run in godel as godel/main (/notes)."),
        "{named}"
    );
    let unnamed = rules_of(None);
    assert!(
        unnamed.starts_with("You run in godel as /notes."),
        "{unnamed}"
    );
}

fn rules_of(named: Option<&Named>) -> String {
    rules(&session(), named)
}

#[test]
fn the_start_sends_the_agent_to_the_guide() {
    assert!(rules_of(None).contains("`godel guide`"));
}

fn told(held: &Held) -> String {
    bridge::told(&session(), None, held)
}

fn memory(name: &str, value: Value) -> (Topic, Value) {
    memory_of("/notes", name, value)
}

/// The memory `name` of `owner`.
fn memory_of(owner: &str, name: &str, value: Value) -> (Topic, Value) {
    let owner = Path::parse(owner).expect("a path");
    let name = Name::parse(&format!("memory/{name}")).expect("a name");
    (Topic::new(owner, name), value)
}

#[test]
fn a_deleted_memory_stays_out() {
    let held = Held {
        memories: vec![
            memory("colour", json!({"title": "colour", "text": "teal"})),
            memory("animal", json!({"deleted": true})),
            memory(
                "plant",
                json!({"title": "plant", "text": "fern", "deleted": true}),
            ),
            memory("odd", json!({"title": "no text"})),
        ],
        ..Held::default()
    };
    let told = told(&held);
    assert!(told.contains("\n- memory/colour: colour: teal"), "{told}");
    assert!(!told.contains("animal"), "{told}");
    assert!(!told.contains("fern"), "{told}");
    assert!(!told.contains("no text"), "{told}");
}

#[test]
fn tasks_and_the_last_report_are_told() {
    let held = Held {
        tasks: entry(2, json!({"tasks": [{"title": "merge", "state": "todo"}]})),
        report: entry(3, json!({"summary": "ready"})),
        ..Held::default()
    };
    let told = told(&held);
    assert!(told.contains("merge"), "{told}");
    assert!(told.contains("ready"), "{told}");
}

#[test]
fn the_rules_always_fit() {
    let long = "x".repeat(LIMIT);
    let held = Held {
        tasks: entry(2, json!({"tasks": long})),
        report: entry(3, json!({"summary": long})),
        memories: (0..2000)
            .map(|n| memory(&format!("m{n}"), json!({"title": "t", "text": long})))
            .collect(),
        ..Held::default()
    };
    let told = told(&held);
    assert!(told.chars().count() <= LIMIT, "{}", told.chars().count());
    assert!(told.starts_with(&rules_of(None)));
    assert!(told.contains("\n- memory/m0: t"), "the titles follow");
    assert!(
        told.contains("godel hub latest NAME --owner OWNER"),
        "{told}"
    );
    // Pasted unfilled, a placeholder in `<` and `>` is a shell redirect.
    for line in told.lines().filter(|line| line.contains("godel hub ")) {
        assert!(!line.contains(['<', '>']), "{line}");
    }
}

#[test]
fn memories_that_fit_are_told_whole() {
    let held = Held {
        memories: vec![memory("a", json!({"title": "t", "text": "whole"}))],
        ..Held::default()
    };
    assert!(told(&held).contains("whole"));
}

#[test]
fn usage_reads_the_status_line() {
    let usage = Usage::read(&json!({
        "cost": {"total_cost_usd": 0.5},
        "context_window": {"used_percentage": 5},
        "rate_limits": {
            "five_hour": {"used_percentage": 11},
            "seven_day": {"used_percentage": 14},
        },
    }));
    assert_eq!(usage.cost_usd, Some(0.5));
    assert_eq!(usage.context_pct, Some(5.0));
    assert_eq!(usage.limit_5h, Some(11.0));
    assert_eq!(usage.limit_week, Some(14.0));
    assert_eq!(
        usage.line(&session()),
        "/notes · context 5% · 5h 11% · week 14%"
    );
}

#[test]
fn usage_without_limits_leaves_them_out() {
    let usage = Usage::read(&json!({"context_window": {"used_percentage": 5}}));
    assert_eq!(usage.limit_5h, None);
    assert_eq!(usage.line(&session()), "/notes · context 5%");
}

#[test]
fn the_root_is_no_session() {
    assert_eq!(Session::new(Path::root()), None);
}

/// The most lines the start text's fixed part may take before the tasks,
/// last report and memories.
const START_LINES: usize = 5;
/// The most characters the start text's fixed part may take, for a session
/// at `/notes` that workspaces does not name.
const START_CHARS: usize = 320;

#[test]
fn the_start_rules_are_short_and_show_no_hub_call() {
    let told = told(&Held::default());
    assert!(told.lines().count() <= START_LINES, "{told}");
    let chars = told.chars().count();
    assert!(chars <= START_CHARS, "{chars}: {told}");
    assert!(!told.contains("godel hub"), "{told}");
}

/// A stand-in hub that holds memories and records every `below`.
#[derive(Default)]
struct Kept {
    memories: Vec<(Topic, Value)>,
    below: Vec<String>,
}

impl Topics for Kept {
    async fn declare(&mut self, _: &Topic, _: Value) -> Result<(), Failed> {
        Ok(())
    }

    async fn publish(&mut self, _: &Topic, _: Value) -> Result<(), Failed> {
        Ok(())
    }

    async fn latest(&mut self, _: &Topic) -> Result<Option<Entry>, Failed> {
        Ok(None)
    }

    async fn below(&mut self, owner: &Path, prefix: &Name) -> Result<Vec<(Topic, Value)>, Failed> {
        self.below.push(format!("{owner}:{prefix}"));
        Ok(self
            .memories
            .iter()
            .filter(|(topic, _)| &topic.owner == owner && topic.name.is_at_or_below(prefix))
            .cloned()
            .collect())
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
    }
}

/// What a start at `at` is told, with `kept` in the hub, and the `below`
/// reads it made.
fn started(at: &str, kept: Vec<(Topic, Value)>) -> (String, Vec<String>) {
    let session = Session::new(Path::parse(at).expect("a path")).expect("a session");
    let mut topics = Kept {
        memories: kept,
        ..Kept::default()
    };
    let held = block_on(run(&mut topics, &session, &Moment::Started, None)).expect("told");
    (bridge::told(&session, None, &held), topics.below)
}

#[test]
fn start_loads_project_memories() {
    let (told, below) = started(
        "/p/s",
        vec![
            memory_of("/p", "b", json!({"title": "bee", "text": "shared"})),
            memory_of("/p/s", "a", json!({"title": "ant", "text": "own"})),
            memory_of("/p/t", "c", json!({"title": "cat", "text": "a sibling's"})),
        ],
    );
    assert_eq!(below, ["/p/s:memory", "/p:memory"]);
    let own = told.find("\n- memory/a: ant: own").expect("its own memory");
    let line = told
        .find("\nYour project's memories (owner /p):")
        .expect("the project's line");
    let shared = told
        .find("\n- memory/b: bee: shared")
        .expect("the project's memory");
    assert!(own < line && line < shared, "{told}");
    assert!(!told.contains("a sibling's"), "{told}");
}

#[test]
fn start_without_project_memories() {
    let (told, below) = started(
        "/p/s",
        vec![memory_of(
            "/p/s",
            "a",
            json!({"title": "ant", "text": "own"}),
        )],
    );
    assert_eq!(below, ["/p/s:memory", "/p:memory"]);
    assert!(told.contains("\n- memory/a: ant: own"), "{told}");
    assert!(!told.contains("project's"), "{told}");
}

#[test]
fn session_under_root_loads_no_project() {
    let (told, below) = started(
        "/s",
        vec![
            memory_of("/", "r", json!({"title": "root", "text": "the user's"})),
            memory_of("/s", "a", json!({"title": "ant", "text": "own"})),
        ],
    );
    assert_eq!(below, ["/s:memory"]);
    assert!(told.contains("\n- memory/a: ant: own"), "{told}");
    assert!(!told.contains("the user's"), "{told}");
    assert!(!told.contains("project's"), "{told}");
}

#[test]
fn project_memories_cut_short_stay_under_the_projects_line() {
    let long = "x".repeat(LIMIT / 2);
    let (told, _) = started(
        "/p/s",
        vec![
            memory_of("/p/s", "a", json!({"title": "ant", "text": long})),
            memory_of("/p", "b", json!({"title": "bee", "text": long})),
        ],
    );
    assert!(told.chars().count() <= LIMIT, "{}", told.chars().count());
    assert!(!told.contains(&long), "cut short: {told}");
    let own = told.find("\n- memory/a: ant").expect("its own title");
    let line = told
        .find("\nYour project's memories (owner /p):")
        .expect("the project's line");
    let shared = told.find("\n- memory/b: bee").expect("the project's title");
    assert!(own < line && line < shared, "{told}");
}

#[test]
fn project_memories_cut_short_with_none_of_its_own_have_no_own_header() {
    let long = "x".repeat(LIMIT / 2);
    let (told, _) = started(
        "/p/s",
        vec![
            memory_of("/p", "a", json!({"title": "ant", "text": long})),
            memory_of("/p", "b", json!({"title": "bee", "text": long})),
        ],
    );
    assert!(!told.contains(&long), "cut short: {told}");
    assert!(!told.contains("Your memories"), "{told}");
    let line = told
        .find("\nYour project's memories (owner /p):")
        .expect("the project's line");
    let ant = told.find("\n- memory/a: ant").expect("a project title");
    let bee = told.find("\n- memory/b: bee").expect("a project title");
    assert!(line < ant && ant < bee, "{told}");
}
