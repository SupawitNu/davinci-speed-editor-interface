import { applyHook } from "../../scripts/project.mjs";

export const ProjectHooks = async ({ client }) => {
  async function report(result) {
    const message = result.systemMessage ?? result.reason;
    if (message) await client.app.log({ body: { service: "bridge", level: "warn", message } });
  }

  return {
    "tool.execute.before": async ({ sessionID }, { args }) =>
      report(applyHook("PreToolUse", `opencode-${sessionID}`, args?.command)),
    "tool.execute.after": async ({ sessionID }) =>
      report(applyHook("PostToolUse", `opencode-${sessionID}`)),
    event: async ({ event }) => {
      if (event.type === "session.idle") {
        await report(applyHook("Stop", `opencode-${event.properties.sessionID}`));
      }
    },
  };
};
