import { expect, test } from "bun:test";
import { kiloSessionHooks } from "./kilo-session-hooks.js";

test("child success, idle and error cannot end the active Kilo pane", async () => {
  const forwarded = [];
  const client = {
    session: {
      get: async ({ path }) => ({
        data: { id: path.id, parentID: path.id === "child" ? "lead" : undefined },
      }),
    },
  };
  const hooks = kiloSessionHooks(
    {
      event: ({ event }) => forwarded.push(event.type),
      "chat.message": ({ sessionID }) => forwarded.push(`prompt:${sessionID}`),
    },
    client,
    (event) => forwarded.push(event.type),
  );
  const send = (type, properties) => hooks.event({ event: { type, properties } });
  const finish = (sessionID) =>
    send("message.updated", {
      info: { sessionID, role: "assistant", finish: "stop", time: { completed: 1 } },
    });

  // A resumed lead and child both lack a session.created event in this process.
  await hooks["chat.message"]({ sessionID: "lead" }, {});
  await finish("child");
  await send("session.idle", { sessionID: "child" });
  await send("session.error", { sessionID: "child" });
  await send("permission.asked", { sessionID: "child" });
  await send("permission.replied", { sessionID: "child" });
  await finish("lead");
  await send("session.idle", { sessionID: "lead" });
  await send("session.created", { sessionID: "next", info: { id: "next" } });
  await finish("lead");
  expect(forwarded).toEqual([
    "prompt:lead",
    "permission.asked",
    "permission.replied",
    "agent.completed",
    "session.idle",
    "session.created",
  ]);
});
