// godel's extension for pi, which `godel install pi` writes once into pi's
// global extensions folder. Each event the bridge reads goes to `godel bridge
// hook --by-id pi`, one at a time and in order, with the id of the pi session
// it runs in; what the hook prints is given back to pi. godel finds the
// session from that id alone, so a pi outside godel gets nothing back. The
// contract is bridge/docs/design.md, "pi".
import { spawn } from "node:child_process";

const GODEL = "@GODEL_PROGRAM@";
// A call that has not ended by then is killed, so the agent goes on.
const DEADLINE_MS = 5000;

// Where the id of the session pi last ran is kept. pi loads this extension
// afresh for each session it opens, so a module's own variables are lost at a
// `/new`; the process's are not.
const HELD = Symbol.for("godel.pi.session");

export default function godel(pi) {
  let queue = Promise.resolve("");
  // Whether the last turn of the run ended in an error.
  let failed = false;

  // The id of pi's session `ctx` runs in, which is also what is held from
  // then on for the calls that have no context of their own.
  function known(ctx) {
    try {
      const id = ctx?.sessionManager?.getSessionId?.();
      if (typeof id === "string" && id) {
        globalThis[HELD] = id;
      }
    } catch {
      // A context pi has let go of keeps the id held.
    }
    return globalThis[HELD];
  }

  // Runs `godel bridge <verb> --by-id pi` with `input` on stdin once every
  // call before it has ended, and gives what it printed, or "" where it
  // failed.
  function call(verb, input) {
    const session = globalThis[HELD];
    const run = queue.then(
      () =>
        new Promise((resolve) => {
          let out = "";
          let child;
          try {
            child = spawn(GODEL, ["bridge", verb, "--by-id", "pi"], {
              stdio: ["pipe", "pipe", "ignore"],
            });
          } catch {
            resolve("");
            return;
          }
          let timer;
          // The first of its end, its failure and the deadline gives the
          // answer: a child it left holding the output never holds it up.
          const done = (answer) => {
            clearTimeout(timer);
            resolve(answer);
          };
          timer = setTimeout(() => {
            child.kill("SIGKILL");
            done("");
          }, DEADLINE_MS);
          // Whole characters, however the pipe splits them.
          child.stdout.setEncoding("utf8");
          child.stdout.on("data", (data) => {
            out += data;
          });
          child.on("error", () => done(""));
          child.on("close", () => done(out));
          child.stdin.on("error", () => {});
          child.stdin.end(JSON.stringify({ agent: "pi", session, ...input }));
        }),
    );
    queue = run.catch(() => "");
    return run;
  }

  // The conversation pi runs, and the title it shows.
  function about(ctx) {
    const manager = ctx?.sessionManager;
    known(ctx);
    return {
      session_id: manager?.getSessionId?.(),
      session_file: manager?.getSessionFile?.(),
      session_title: pi.getSessionName?.(),
    };
  }

  // What `call` gives, or "" once the deadline has passed, however many
  // calls wait before it: a handler pi awaits never waits longer.
  function within(run) {
    let timer;
    const late = new Promise((resolve) => {
      timer = setTimeout(() => resolve(""), DEADLINE_MS);
    });
    return Promise.race([run, late]).finally(() => clearTimeout(timer));
  }

  // Sends the moment `event` and gives pi what the hook answers: what the
  // model is told, and the session's name.
  async function moment(event, ctx, extra) {
    const out = await within(call("hook", { event, ...about(ctx), ...extra }));
    let answer;
    try {
      answer = out.trim() ? JSON.parse(out) : {};
    } catch {
      return;
    }
    if (typeof answer.told === "string" && answer.told) {
      pi.sendMessage({ customType: "godel", content: answer.told, display: false });
    }
    if (typeof answer.title === "string" && answer.title) {
      pi.setSessionName(answer.title);
    }
  }

  // Publishes the session's cost and context, and shows the line godel
  // gives for them in pi's footer. pi keeps a reply in the session only once
  // its handlers have run, so the reply that just ended, `latest`, is
  // counted where the session does not hold it yet.
  function usage(ctx, latest) {
    let cost = 0;
    let costed = false;
    let percent = null;
    const add = (message) => {
      const total = message?.role === "assistant" ? message.usage?.cost?.total : undefined;
      if (typeof total === "number") {
        cost += total;
        costed = true;
      }
    };
    try {
      const entries = ctx.sessionManager?.getEntries?.() ?? [];
      for (const entry of entries) {
        if (entry?.type === "message") {
          add(entry.message);
        }
      }
      if (latest && !entries.some((entry) => entry?.message === latest)) {
        add(latest);
      }
      const context = ctx.getContextUsage?.()?.percent;
      percent = typeof context === "number" ? context : null;
    } catch {
      // Whatever pi cannot say is left absent.
    }
    known(ctx);
    call("line", { cost_usd: costed ? cost : null, context_pct: percent }).then((line) => {
      try {
        if (ctx.hasUI && line.trim()) {
          ctx.ui.setStatus("godel", line.trim());
        }
      } catch {
        // A footer that cannot be set leaves the session as it is.
      }
    });
  }

  pi.on("session_start", async (event, ctx) => {
    failed = false;
    // A new session in the place of the last hands that one's id over, which
    // is how godel knows the new one is the same session.
    const before = globalThis[HELD];
    const now = known(ctx);
    const handed = event?.reason === "new" && before && before !== now ? before : undefined;
    await moment("session_start", ctx, { reason: event?.reason, handed });
    usage(ctx);
  });
  pi.on("session_compact", async (_event, ctx) => {
    await moment("session_compact", ctx);
  });
  pi.on("before_agent_start", async (event, ctx) => {
    if (event?.messageType !== "user") {
      return;
    }
    failed = false;
    await moment("before_agent_start", ctx);
  });
  pi.on("ui_prompt_start", (event, ctx) => {
    known(ctx);
    call("hook", { event: "ui_prompt_start", title: event?.title, kind: event?.kind });
  });
  pi.on("tool_execution_end", (_event, ctx) => {
    known(ctx);
    call("hook", { event: "tool_execution_end" });
  });
  pi.on("turn_end", (event) => {
    failed = event?.outcome === "error";
  });
  pi.on("message_end", (event, ctx) => {
    if (event?.message?.role === "assistant") {
      usage(ctx, event.message);
    }
  });
  // pi is idle by now, so waiting costs the user nothing, and the run's end
  // is never lost to an exit straight after it.
  pi.on("agent_settled", async (_event, ctx) => {
    known(ctx);
    const settled = call("hook", { event: "agent_settled", failed });
    failed = false;
    await within(settled);
  });
  pi.on("session_shutdown", async (event, ctx) => {
    if (event?.reason === "quit") {
      known(ctx);
      await within(call("hook", { event: "session_shutdown", reason: "quit" }));
    }
  });
}
