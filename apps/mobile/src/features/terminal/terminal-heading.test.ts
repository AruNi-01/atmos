// @ts-expect-error bun:test is available at runtime but not in tsconfig types
import { describe, expect, test } from "bun:test";
import { resolveMobileTerminalHeading } from "./terminal-heading";

describe("mobile terminal heading", () => {
  test("uses the stable broadcast session topic and the agent icon", () => {
    const heading = resolveMobileTerminalHeading({
      baseTitle: "zsh",
      dynamicTitle: "grok",
      oscTitle: "Greeting and asking who Grok is - grok",
    });

    expect(heading.title).toBe("Greeting and asking who Grok is");
    expect(heading.agentId).toBe("grok-build");
    expect(heading.sessionOscTitle).toBe("Greeting and asking who Grok is");
  });

  test("keeps the session topic when a later broadcast is only activity", () => {
    const heading = resolveMobileTerminalHeading({
      baseTitle: "zsh",
      dynamicTitle: "grok",
      oscTitle: "Responding - grok",
      sessionOscTitle: "Greeting and asking who Grok is",
    });

    expect(heading.title).toBe("Greeting and asking who Grok is");
    expect(heading.agentId).toBe("grok-build");
  });
});

test("uses the reported agent and restores a server session topic without a live OSC", () => {
  const heading = resolveMobileTerminalHeading({
    baseTitle: "1",
    dynamicTitle: "node",
    reportedApp: "claude-code",
    sessionOscTitle: "Code review",
  });
  expect(heading.agentId).toBe("claude");
  expect(heading.title).toBe("Code review");
});

test("keeps a manually launched agent's branded OSC topic on a numerically named window", () => {
  const heading = resolveMobileTerminalHeading({
    baseTitle: "3",
    dynamicTitle: "opencode",
    oscTitle: "OC | Review; notes",
  });
  expect(heading.title).toBe("OC | Review; notes");
  expect(heading.agentId).toBe("opencode");
  expect(resolveMobileTerminalHeading({ baseTitle: "3", oscTitle: "3" }).title).toBe("3");
});
