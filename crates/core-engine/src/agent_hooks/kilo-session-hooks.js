/** Project only the active top-level Kilo conversation onto the terminal pane. */
export function kiloSessionHooks(hooks, client, post) {
  const roots = new Map();
  let activeSession;

  async function ownsPane(id, activate = false) {
    if (!id) return false;
    if (!roots.has(id)) {
      // Resumed conversations do not emit session.created in this process.
      try {
        const { data } = await client.session.get({ path: { id } });
        if (data?.id !== id) return false;
        roots.set(id, !data.parentID);
      } catch {
        return false;
      }
    }
    if (!roots.get(id)) return false;
    if (activate || !activeSession) activeSession = id;
    return id === activeSession;
  }

  return {
    ...hooks,
    event: async (input) => {
      const { type, properties } = input.event;
      const id = properties?.sessionID ?? properties?.info?.id;
      if (type === "session.deleted") {
        roots.delete(id);
        if (id === activeSession) activeSession = undefined;
        return;
      }
      if (type === "session.created") {
        if (!properties?.info?.id) return;
        roots.set(id, !properties.info.parentID);
        if (!(await ownsPane(id, true))) return;
      }
      if ((type === "session.idle" || type === "session.error") && !(await ownsPane(id))) return;
      if (type === "message.updated") {
        const info = properties?.info;
        if (
          info?.role === "assistant" &&
          info.finish === "stop" &&
          info.time?.completed &&
          !info.error &&
          (await ownsPane(info.sessionID))
        ) {
          await post({ type: "agent.completed", properties: { sessionID: info.sessionID } });
        }
        return;
      }
      // Permission requests and their replies remain actionable in child sessions.
      return hooks.event(input);
    },
    "chat.message": async (input, output) => {
      if (await ownsPane(input.sessionID, true)) return hooks["chat.message"](input, output);
    },
    "tool.execute.before": async (input, output) => {
      if (await ownsPane(input.sessionID)) return hooks["tool.execute.before"](input, output);
    },
    "tool.execute.after": async (input, output) => {
      if (await ownsPane(input.sessionID)) return hooks["tool.execute.after"](input, output);
    },
  };
}
