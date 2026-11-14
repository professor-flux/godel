// godel's plugin for opencode's TUI, which `godel install opencode` puts in
// opencode's config folder and lists in its cli.json. One TUI loads one
// instance, and the server it is connected to sends it the events of every
// session on it, so each moment is sent with the session of its own event, to
// `godel bridge hook --by-id opencode`, one at a time and in order. The hook
// finds the godel session by that id, and says nothing for an id godel does
// not own, so the plugin reads no godel variable and acts for no session of
// the user's own. What the hook answers is given back to opencode. The
// contract is bridge/docs/design.md, "opencode".
import { spawn } from "node:child_process";
import { Plugin } from "@opencode/plugin/tui";

const GODEL = "@GODEL_PROGRAM@";
// A call that has not ended by then is killed, so opencode goes on.
const DEADLINE_MS = 5000;

export default Plugin.define({
  id: "godel.bridge",
  async setup(ctx) {
    let queue = Promise.resolve("");
    // Runs `godel bridge <verb> --by-id opencode` with `input` on stdin once
    // every call before it has ended, and gives what it printed, or "" where
    // it failed.
    function call(verb, input) {
      const run = queue.then(
        () =>
          new Promise((resolve) => {
            let out = "";
            let child;
            try {
              child = spawn(GODEL, ["bridge", verb, "--by-id", "opencode"], {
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
            child.stdout.setEncoding("utf8");
            child.stdout.on("data", (data) => {
              out += data;
            });
            child.on("error", () => done(""));
            child.on("close", () => done(out));
            child.stdin.on("error", () => {});
            child.stdin.end(JSON.stringify({ agent: "opencode", ...input }));
          }),
      );
      queue = run.catch(() => "");
      return run;
    }

    // What the plugin keeps of each session it reports for: whether it sent
    // its start, the title it last took, the text it still has to say, and
    // the session's cost, tokens and context limit.
    const sessions = new Map();
    function of(id) {
      let held = sessions.get(id);
      if (!held) {
        held = {
          started: false,
          title: null,
          told: null,
          cost: null,
          tokens: null,
          limit: undefined,
        };
        sessions.set(id, held);
      }
      return held;
    }

    // The main session an id belongs to; its own where it has no parent.
    function rootOf(id) {
      try {
        return ctx.data.session.root(id) || id;
      } catch {
        return id;
      }
    }

    // The sessions this TUI hosts: the one it was started on, and each one it
    // has shown since. The server's events are every session's, the user's
    // other terminals' too, and this plugin reports only a session hosted
    // here, so a session is not told twice by two TUIs.
    const hosted = new Set();
    const flag = process.argv.findIndex(
      (word) => word === "--session" || word.startsWith("--session="),
    );
    if (flag >= 0) {
      const word = process.argv[flag];
      const id = word.includes("=")
        ? word.slice(word.indexOf("=") + 1)
        : process.argv[flag + 1];
      if (id) {
        hosted.add(id);
      }
    }
    function ours(id) {
      try {
        const route = ctx.ui.router.current();
        if (route?.type === "session" && route.sessionID) {
          hosted.add(rootOf(route.sessionID));
        }
      } catch {
        // A route that cannot be read leaves the sessions held as they are.
      }
      return hosted.has(rootOf(id));
    }

    // What the hook answered: the text the model is told, and the title the
    // session shows. The title is kept, so a rename by opencode's own title
    // generator is undone at the next rename.
    async function apply(id, answer) {
      let parsed;
      try {
        parsed = JSON.parse(answer || "");
      } catch {
        return;
      }
      const held = of(id);
      if (typeof parsed.told === "string" && parsed.told) {
        held.told = parsed.told;
        if (await say(id, parsed.told)) {
          held.told = null;
        }
      }
      if (typeof parsed.title === "string" && parsed.title) {
        held.title = parsed.title;
        await name(id, parsed.title);
      }
    }

    // Puts the start text in the session once it exists, as one synthetic
    // message; none until then, so a fresh session's first moment does not lose
    // it.
    async function say(id, text) {
      try {
        await ctx.client.session.synthetic({ sessionID: id, text });
        return true;
      } catch {
        return false;
      }
    }

    async function name(id, text) {
      try {
        await ctx.client.session.update({ sessionID: id, title: text });
      } catch {
        // A title that cannot be set leaves the session as it is.
      }
    }

    // Sends one moment of the session `id` and gives opencode what the hook
    // answers.
    async function moment(id, event, extra) {
      const answer = await call("hook", {
        event,
        session: id,
        parent: null,
        ...extra,
      });
      await apply(id, answer);
    }

    // A session of this TUI has no create event when it was kept, so the
    // plugin sends its start once, before the first moment it reports for it.
    async function begin(id) {
      const held = of(id);
      if (held.started) {
        return;
      }
      held.started = true;
      await moment(id, "session_started");
    }

    // The model's context limit of the session, read once it exists; none
    // where opencode cannot say, so the context share stays absent.
    async function contextLimit(id) {
      const held = of(id);
      if (held.limit !== undefined) {
        return held.limit;
      }
      try {
        const location = ctx.location ?? ctx.data.location.default();
        const model = ctx.data.session.get(id)?.model?.id;
        if (!model) {
          return undefined;
        }
        await ctx.data.location.model.sync(location);
        const found = (ctx.data.location.model.list(location) ?? []).find(
          (candidate) => candidate.id === model || candidate.modelID === model,
        );
        held.limit = found?.limit?.context ?? null;
      } catch {
        held.limit = null;
      }
      return held.limit;
    }

    // Publishes the session's cost and context, and shows the line godel gives
    // for them.
    async function usage(id) {
      const held = of(id);
      const limit = await contextLimit(id);
      const tokens = held.tokens;
      const used = tokens
        ? tokens.input +
          tokens.output +
          tokens.reasoning +
          (tokens.cache?.read ?? 0)
        : null;
      await call("line", {
        session: id,
        cost_usd: held.cost,
        context_pct: used != null && limit ? (used / limit) * 100 : null,
      });
    }

    // The session this TUI was started on has its start at once.
    for (const id of hosted) {
      begin(id);
    }

    const stop = ctx.data.listen(async (event) => {
      const details = event?.details ?? event;
      const type = details?.type;
      const data = details?.data ?? {};
      // The event's own session and parent, so the bridge, not the plugin,
      // decides whether it is a godel session's and a main one.
      const at = data.sessionID;
      if (typeof at !== "string" || !ours(at)) {
        return;
      }
      const parent = data.parentID ?? null;
      if (rootOf(at) === at) {
        await begin(at);
      }
      const held = of(at);
      switch (type) {
        case "session.created":
          if (held.told) {
            const text = held.told;
            held.told = null;
            if (!(await say(at, text))) {
              held.told = text;
            }
          }
          break;
        case "session.inbox.enqueued":
          if (data.item?.type !== "user") {
            return;
          }
          await moment(at, "prompt", { parent });
          break;
        case "permission.asked":
          await moment(at, "permission_asked", {
            parent,
            tool: data.title ?? data.type ?? "a tool",
          });
          break;
        case "session.tool.success":
        case "session.tool.failed":
          await moment(at, "tool_end", { parent });
          break;
        case "session.step.ended":
          held.tokens = data.tokens ?? held.tokens;
          held.cost = data.cost ?? held.cost;
          break;
        case "session.usage.updated":
          held.cost = data.cost ?? held.cost;
          break;
        case "session.execution.succeeded":
          await moment(at, "turn_end", { parent });
          await usage(at);
          break;
        case "session.execution.failed":
        case "session.execution.interrupted":
        case "session.error":
          await moment(at, "turn_failed", { parent });
          break;
        case "session.compaction.ended":
          await moment(at, "compacted", { parent });
          break;
        case "session.renamed":
          if (held.title && data.title && data.title !== held.title) {
            await name(at, held.title);
          }
          break;
        case "session.deleted":
          await moment(at, "session_end", { parent });
          sessions.delete(at);
          break;
      }
    });

    return () => {
      stop?.();
      for (const [id, held] of sessions) {
        if (held.started) {
          call("hook", { event: "session_end", session: id, parent: null });
        }
      }
    };
  },
});
