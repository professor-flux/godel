// godel's plugin for opencode's TUI, which `godel bridge opencode` writes and
// loads with OPENCODE_CLI_CONFIG_CONTENT. It forwards opencode's events to
// `godel bridge hook`, one at a time and in order, and gives back what the hook
// answers. The contract is bridge/docs/design.md, "opencode".
import { spawn } from "node:child_process";
import { Plugin } from "@opencode/plugin/tui";

const GODEL = "@GODEL_PROGRAM@";
// A call that has not ended by then is killed, so opencode goes on.
const DEADLINE_MS = 5000;

export default Plugin.define({
  id: "godel.bridge",
  async setup(ctx) {
    const session = process.env.GODEL_PATH;
    const owned = process.env.GODEL_OPENCODE_SESSION;
    if (!session || session === "/" || !owned) {
      // Outside godel, opencode is the user's own.
      return;
    }

    let queue = Promise.resolve("");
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

    // The opencode session this bridge owns, and the title it last took.
    let title = null;
    let told = null;

    // What the hook answered: the text the model is told, and the title the
    // session shows. The title is kept, so a rename by opencode's own title
    // generator is undone at the next rename.
    async function apply(answer) {
      let parsed;
      try {
        parsed = JSON.parse(answer || "");
      } catch {
        return;
      }
      if (typeof parsed.told === "string" && parsed.told) {
        told = parsed.told;
        if (await say(parsed.told)) {
          told = null;
        }
      }
      if (typeof parsed.title === "string" && parsed.title) {
        title = parsed.title;
        await name(parsed.title);
      }
    }

    // Puts the start text in the session once it exists, as one synthetic
    // message; none until then, so a fresh session's first moment does not lose
    // it.
    async function say(text) {
      try {
        await ctx.client.session.synthetic({ sessionID: owned, text });
        return true;
      } catch {
        return false;
      }
    }

    async function name(text) {
      try {
        await ctx.client.session.update({ sessionID: owned, title: text });
      } catch {
        // A title that cannot be set leaves the session as it is.
      }
    }

    // Sends one moment and gives opencode what the hook answers.
    async function moment(event, extra) {
      const answer = await call("hook", {
        agent: "opencode",
        event,
        session: owned,
        parent: null,
        ...extra,
      });
      await apply(answer);
    }

    // The model's context limit, read once the session exists; none where
    // opencode cannot say, so the context share stays absent.
    let limit;
    async function contextLimit() {
      if (limit !== undefined) {
        return limit;
      }
      try {
        const location = ctx.location ?? ctx.data.location.default();
        const id = ctx.data.session.get(owned)?.model?.id;
        if (!id) {
          return undefined;
        }
        await ctx.data.location.model.sync(location);
        const model = (ctx.data.location.model.list(location) ?? []).find(
          (candidate) => candidate.id === id || candidate.modelID === id,
        );
        limit = model?.limit?.context ?? null;
      } catch {
        limit = null;
      }
      return limit;
    }

    // Publishes the session's cost and context, and shows the line godel gives
    // for them.
    let cost = null;
    let tokens = null;
    async function usage() {
      const limit = await contextLimit();
      const used = tokens
        ? tokens.input +
          tokens.output +
          tokens.reasoning +
          (tokens.cache?.read ?? 0)
        : null;
      await call("line", {
        cost_usd: cost,
        context_pct: used != null && limit ? (used / limit) * 100 : null,
      });
    }

    // A retained session has no create event, so its start is the plugin's.
    call("hook", {
      agent: "opencode",
      event: "session_started",
      session: owned,
      parent: null,
    }).then(apply);

    ctx.data.listen(async (event) => {
      const details = event?.details ?? event;
      const type = details?.type;
      const data = details?.data ?? {};
      // The event's own session and parent, so the bridge, not the plugin,
      // decides whether it is this session's; a session-less event is ours.
      const at = data.sessionID ?? owned;
      const parent = data.parentID ?? null;
      switch (type) {
        case "session.created":
          if (told) {
            await say(told);
            told = null;
          }
          break;
        case "session.inbox.enqueued":
          if (data.item?.type !== "user") {
            return;
          }
          await moment("prompt", { session: at, parent });
          break;
        case "permission.asked":
          await moment("permission_asked", {
            session: at,
            parent,
            tool: data.title ?? data.type ?? "a tool",
          });
          break;
        case "session.tool.success":
        case "session.tool.failed":
          await moment("tool_end", { session: at, parent });
          break;
        case "session.step.ended":
          tokens = data.tokens ?? tokens;
          cost = data.cost ?? cost;
          break;
        case "session.usage.updated":
          cost = data.cost ?? cost;
          break;
        case "session.execution.succeeded":
          await moment("turn_end", { session: at, parent });
          await usage();
          break;
        case "session.execution.failed":
        case "session.execution.interrupted":
        case "session.error":
          await moment("turn_failed", { session: at, parent });
          break;
        case "session.compaction.ended":
          await moment("compacted", { session: at, parent });
          break;
        case "session.renamed":
          if (title && data.title && data.title !== title) {
            await name(title);
          }
          break;
        case "session.deleted":
          await moment("session_end", { session: at, parent });
          break;
      }
    });

    return () => {
      call("hook", {
        agent: "opencode",
        event: "session_end",
        session: owned,
        parent: null,
      });
    };
  },
});
