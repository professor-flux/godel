// godel's extension for pi in its launch-time form, loaded with `pi -e` for
// a session that carries `GODEL_PATH`. Each event the bridge reads goes to
// `godel bridge hook`, one at a time and in order; what the hook prints is
// given back to pi. The contract is bridge/docs/design.md, "pi".
import { spawn } from "node:child_process";

const GODEL = "@GODEL_PROGRAM@";
// A call that has not ended by then is killed, so the agent goes on.
const DEADLINE_MS = 5000;

export default function godel(pi) {
  const session = process.env.GODEL_PATH;
  if (!session || session === "/") {
    return;
  }
  let queue = Promise.resolve("");
  // Whether the last turn of the run ended in an error.
  let failed = false;

  // Runs `godel bridge <verb>` with `input` on stdin once every call before
  // it has ended, and gives what it printed, or "" where it failed.
  function call(verb, input) {
    const run = queue.then(
      () =>
        new Promise((resolve) => {
          let out = "";
          let child;
          try {
            child = spawn(GODEL, ["bridge", verb], {
              env: { ...process.env, GODEL_PATH: session },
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
          child.stdin.end(JSON.stringify({ agent: "pi", ...input }));
        }),
    );
    queue = run.catch(() => "");
    return run;
  }

  // The conversation pi runs, and the title it shows.
  function about(ctx) {
    const manager = ctx?.sessionManager;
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
    await moment("session_start", ctx, { reason: event?.reason });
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
  pi.on("ui_prompt_start", (event) => {
    call("hook", { event: "ui_prompt_start", title: event?.title, kind: event?.kind });
  });
  pi.on("tool_execution_end", () => {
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
  pi.on("agent_settled", async () => {
    const settled = call("hook", { event: "agent_settled", failed });
    failed = false;
    await within(settled);
  });
  pi.on("session_shutdown", async (event) => {
    if (event?.reason === "quit") {
      await within(call("hook", { event: "session_shutdown", reason: "quit" }));
    }
  });
}
