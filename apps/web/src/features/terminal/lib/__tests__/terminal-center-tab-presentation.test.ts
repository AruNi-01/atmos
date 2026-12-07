// @ts-expect-error bun:test is available at runtime but not in tsconfig types
import { describe, expect, it } from "bun:test";
import type { TerminalPaneProps } from "../../types/index";
import {
  pickRepresentativeTerminalPaneId,
  resolvePaneTitleForCenterTab,
  resolvePaneToolbarTitle,
  resolveTerminalCenterTabPresentation,
} from "../terminal-center-tab-presentation";

const claudeAgent = {
  id: "claude",
  label: "Claude Code",
  command: "claude",
  iconType: "built-in" as const,
};

const codexAgent = {
  id: "codex",
  label: "Codex",
  command: "codex",
  iconType: "built-in" as const,
};

const grokAgent = {
  id: "grok-build",
  label: "Grok Build",
  command: "grok",
  iconType: "built-in" as const,
};

function pane(
  partial: Partial<TerminalPaneProps> & Pick<TerminalPaneProps, "id" | "label">,
): TerminalPaneProps {
  return {
    sessionId: partial.sessionId ?? `session-${partial.id}`,
    workspaceId: partial.workspaceId ?? "ws",
    ...partial,
  };
}

describe("pickRepresentativeTerminalPaneId", () => {
  it("returns the only pane when there is one", () => {
    const panes = {
      a: pane({ id: "a", label: "1" }),
    };
    expect(
      pickRepresentativeTerminalPaneId({
        panes,
        layout: "a",
        lastActivePaneId: null,
      }),
    ).toBe("a");
  });

  it("prefers last active over maximized and layout order", () => {
    const panes = {
      a: pane({ id: "a", label: "1" }),
      b: pane({ id: "b", label: "Claude Code", agent: claudeAgent }),
      c: pane({ id: "c", label: "3" }),
    };
    expect(
      pickRepresentativeTerminalPaneId({
        panes,
        layout: {
          direction: "row",
          first: "a",
          second: {
            direction: "column",
            first: "b",
            second: "c",
          },
        },
        lastActivePaneId: "c",
        maximizedPaneId: "b",
      }),
    ).toBe("c");
  });

  it("falls back to maximized then first layout leaf", () => {
    const panes = {
      a: pane({ id: "a", label: "1" }),
      b: pane({ id: "b", label: "2" }),
    };
    expect(
      pickRepresentativeTerminalPaneId({
        panes,
        layout: { direction: "row", first: "a", second: "b" },
        lastActivePaneId: "gone",
        maximizedPaneId: "b",
      }),
    ).toBe("b");
    expect(
      pickRepresentativeTerminalPaneId({
        panes,
        layout: { direction: "row", first: "a", second: "b" },
        lastActivePaneId: null,
        maximizedPaneId: null,
      }),
    ).toBe("a");
  });
});

describe("resolveTerminalCenterTabPresentation", () => {
  it("keeps a custom tab title and the selected pane’s detected agent icon", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Claude Code",
        agent: claudeAgent,
        dynamicTitle: "claude",
      }),
    };
    expect(
      resolveTerminalCenterTabPresentation({
        fallbackTitle: "Term",
        customTitle: "My Tab",
        panes,
        layout: "a",
        configuredAgents: [claudeAgent],
      }),
    ).toEqual({
      displayTitle: "My Tab",
      toolbarAgent: expect.objectContaining({ id: claudeAgent.id }),
      sourcePaneId: "a",
      sessionOscTitle: undefined,
    });
  });

  it("mirrors the single pane agent icon + stable session OSC (not live churn)", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Claude Code",
        agent: claudeAgent,
        dynamicTitle: "claude",
        oscTitle: "debugging auth",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [claudeAgent],
    });
    expect(result.displayTitle).toBe("debugging auth");
    expect(result.displayTitle).not.toContain("|");
    expect(result.sessionOscTitle).toBe("debugging auth");
    expect(result.toolbarAgent?.id).toBe("claude");
    expect(result.sourcePaneId).toBe("a");
  });

  it("strips Grok realtime OSC prefixes down to the fixed session name", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Grok Build",
        agent: grokAgent,
        dynamicTitle: "grok",
        // Default Grok title items: action/spinner/activity/session-name/grok
        oscTitle: "Action Required - ⠋ - Responding - Optimize Terminal Tab - grok",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [grokAgent],
    });
    expect(result.displayTitle).toBe("Optimize Terminal Tab");
    expect(result.displayTitle).not.toContain("|");
    expect(result.sessionOscTitle).toBe("Optimize Terminal Tab");
    expect(result.displayTitle).not.toContain("Responding");
    expect(result.displayTitle).not.toContain("Action Required");
    expect(result.toolbarAgent?.id).toBe("grok-build");
  });

  it("keeps the sticky session topic when live OSC becomes pure realtime", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Grok Build",
        agent: grokAgent,
        dynamicTitle: "grok",
        // Spinner frame only — no session segment this tick
        oscTitle: "⠋ - Responding - grok",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [grokAgent],
      previousSessionOscByPaneId: { a: "Optimize Terminal Tab" },
    });
    expect(result.displayTitle).toBe("Optimize Terminal Tab");
    expect(result.displayTitle).not.toContain("|");
    expect(result.sessionOscTitle).toBe("Optimize Terminal Tab");
  });

  it("clears the sticky session topic when OSC is cleared", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Grok Build",
        agent: grokAgent,
        dynamicTitle: "grok",
        oscTitle: undefined,
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [grokAgent],
      previousSessionOscByPaneId: { a: "Optimize Terminal Tab" },
    });
    expect(result.displayTitle).toBe("Grok Build");
    expect(result.sessionOscTitle).toBeUndefined();
    expect(result.toolbarAgent?.id).toBe("grok-build");
  });

  it("does not treat a typed agent command line as the session topic", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "1",
        dynamicTitle: "grok --always-approve",
        oscTitle: "grok --always-approve",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [grokAgent],
    });
    expect(result.displayTitle).toBe("Grok Build");
    expect(result.sessionOscTitle).toBeUndefined();
    expect(result.toolbarAgent?.id).toBe("grok-build");
  });

  it("shows the agent name when the pane has no session topic or cwd", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Claude Code",
        agent: claudeAgent,
        dynamicTitle: "claude",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [claudeAgent],
    });
    expect(result.displayTitle).toBe("Claude Code");
    expect(result.toolbarAgent?.id).toBe("claude");
  });

  it("does not prefix the agent name onto a session topic", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Claude Code",
        agent: claudeAgent,
        dynamicTitle: "claude",
        oscTitle: "debugging auth",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [claudeAgent],
    });
    expect(result.displayTitle).toBe("debugging auth");
    expect(result.displayTitle).not.toContain("Claude Code");
    expect(result.toolbarAgent?.id).toBe("claude");
  });

  it("keeps the native topic separator on manually launched OpenCode and Kilo", () => {
    for (const [command, title] of [
      ["opencode", "OC | Fix tests"],
      ["kilo", "Kilo CLI | Fix tests"],
    ] as const) {
      const current = pane({ id: "a", label: "5", dynamicTitle: command, oscTitle: title });
      expect(resolvePaneTitleForCenterTab(current).displayTitle).toBe(title);
      expect(resolvePaneToolbarTitle(current).displayTitle).toBe(title);
    }
  });

  it("discards unrelated pipelines even with a persisted agent brand", () => {
    const current = pane({
      id: "a",
      label: "1",
      agent: claudeAgent,
      dynamicTitle: "node",
      oscTitle: "git status | cat",
    });
    expect(resolvePaneToolbarTitle(current).displayTitle).not.toContain("git status");
  });

  it("keeps numeric OSC and custom titles without leaking the attach index", () => {
    const options = {
      fallbackTitle: "6",
      layout: "a",
      panes: {
        a: pane({ id: "a", label: "6", tmuxWindowName: "6", dynamicTitle: "node" }),
      },
    };
    expect(resolveTerminalCenterTabPresentation(options).displayTitle).toBe("Terminal");
    for (const oscTitle of ["6", "topic; phase"]) {
      const current = { ...options.panes.a, oscTitle };
      expect(resolvePaneToolbarTitle(current).displayTitle).toBe(oscTitle);
      expect(
        resolveTerminalCenterTabPresentation({ ...options, panes: { a: current } }).displayTitle,
      ).toBe(oscTitle);
    }
    expect(
      resolveTerminalCenterTabPresentation({ ...options, customTitle: "6" }).displayTitle,
    ).toBe("6");
  });

  it("shows the last cwd instead of the tmux window index", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "1",
        tmuxWindowName: "1",
        dynamicTitle: "OpenSource/atmos",
      }),
    };
    expect(
      resolveTerminalCenterTabPresentation({
        fallbackTitle: "Term",
        panes,
        layout: "a",
      }).displayTitle,
    ).toBe("OpenSource/atmos");
  });

  it("shows live cwd after an agent pane returns to the shell", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Claude Code",
        agent: claudeAgent,
        dynamicTitle: "OpenSource/atmos",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: "a",
      configuredAgents: [claudeAgent],
    });
    expect(result.displayTitle).toBe("OpenSource/atmos");
    expect(result.toolbarAgent).toBeUndefined();
  });

  it("uses the last-active pane when multiple panes exist", () => {
    const panes = {
      a: pane({ id: "a", label: "1", dynamicTitle: ".../proj" }),
      b: pane({
        id: "b",
        label: "Codex",
        agent: codexAgent,
        dynamicTitle: "codex",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "Term",
      panes,
      layout: { direction: "row", first: "a", second: "b" },
      lastActivePaneId: "b",
      configuredAgents: [claudeAgent, codexAgent],
    });
    expect(result.displayTitle).toBe("Codex");
    expect(result.toolbarAgent?.id).toBe("codex");
    expect(result.sourcePaneId).toBe("b");
  });

  it("follows live OSC on the pane toolbar, not the sticky center-tab topic", () => {
    expect(
      resolvePaneToolbarTitle(
        pane({
          id: "a",
          label: "Claude Code",
          agent: claudeAgent,
          dynamicTitle: "claude",
          oscTitle: "debugging auth",
        }),
        { configuredAgents: [claudeAgent] },
      ),
    ).toEqual({
      displayTitle: "debugging auth",
      toolbarAgent: expect.objectContaining({ id: "claude" }),
    });
  });

  it("falls back to the agent name on the toolbar when there is no OSC", () => {
    expect(
      resolvePaneToolbarTitle(
        pane({
          id: "a",
          label: "Claude Code",
          agent: claudeAgent,
          dynamicTitle: "claude",
        }),
        { configuredAgents: [claudeAgent] },
      ),
    ).toEqual({
      displayTitle: "Claude Code",
      toolbarAgent: expect.objectContaining({ id: "claude" }),
    });
  });

  it("composes pane custom labels like the toolbar", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "Claude Code",
        agent: claudeAgent,
        customLabel: "Review",
        keepAgentName: true,
        dynamicTitle: "claude",
      }),
    };
    expect(resolvePaneTitleForCenterTab(panes.a, { configuredAgents: [claudeAgent] })).toEqual({
      displayTitle: "Review · Claude Code",
      toolbarAgent: expect.objectContaining({ id: "claude" }),
      sessionOscTitle: undefined,
    });
    expect(
      resolvePaneTitleForCenterTab(
        pane({
          ...panes.a,
          keepAgentName: false,
        }),
        { configuredAgents: [claudeAgent] },
      ),
    ).toEqual({
      displayTitle: "Review",
      toolbarAgent: expect.objectContaining({ id: "claude" }),
      sessionOscTitle: undefined,
    });
  });

  it("falls back to the tab title when there are no panes", () => {
    expect(
      resolveTerminalCenterTabPresentation({
        fallbackTitle: "Term",
        panes: {},
        layout: null,
      }),
    ).toEqual({
      displayTitle: "Term",
      toolbarAgent: undefined,
      sourcePaneId: null,
      sessionOscTitle: undefined,
    });
  });

  it("does not use a tmux window index when there are no panes", () => {
    expect(
      resolveTerminalCenterTabPresentation({
        fallbackTitle: "1",
        panes: {},
        layout: null,
      }).displayTitle,
    ).toBe("Terminal");
  });

  it("follows the window title for a typed grok binary without a stored agent", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "1",
        tmuxWindowName: "1",
        dynamicTitle: "grok-1.0.46",
        oscTitle: "Atmos monorepo architecture exploration - grok",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "1",
      panes,
      layout: "a",
    });
    expect(result.displayTitle).toBe("Atmos monorepo architecture exploration");
    expect(result.displayTitle).not.toContain("grok-1.0.46");
    expect(result.displayTitle).not.toBe("1");
    expect(result.toolbarAgent?.id).toBe("grok-build");
    expect(result.sessionOscTitle).toBe("Atmos monorepo architecture exploration");
  });

  it("shows the agent name instead of the tmux index when the window title clears", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "1",
        tmuxWindowName: "1",
        dynamicTitle: "grok",
        oscTitle: undefined,
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "1",
      panes,
      layout: "a",
    });
    expect(result.displayTitle).toBe("Grok Build");
    expect(result.sessionOscTitle).toBeUndefined();
    expect(result.toolbarAgent?.id).toBe("grok-build");
  });

  it("prefers a configured agent label over the builtin with the same id", () => {
    const panes = {
      a: pane({
        id: "a",
        label: "1",
        dynamicTitle: "grok",
      }),
    };
    const result = resolveTerminalCenterTabPresentation({
      fallbackTitle: "1",
      panes,
      layout: "a",
      configuredAgents: [{ ...grokAgent, label: "My Grok" }],
    });
    expect(result.displayTitle).toBe("My Grok");
    expect(result.toolbarAgent?.label).toBe("My Grok");
  });
});

describe("reported pane identity", () => {
  const panes = {
    a: pane({
      id: "a",
      label: "1",
      dynamicTitle: "node",
      agent: codexAgent,
      oscTitle: "Release checklist",
    }),
  };
  const options = { panes, fallbackTitle: "Terminal" };

  it("resolves exact app IDs, built-in aliases and user-defined executables ahead of stale detection", () => {
    for (const [app, id] of [
      ["claude-code", "claude"],
      ["factory-droid", "droid"],
      ["kiro-cli", "kiro"],
      ["pi", "pi"],
    ]) {
      expect(
        resolveTerminalCenterTabPresentation({ ...options, reportedApp: app }).toolbarAgent?.id,
      ).toBe(id);
    }
    const custom = {
      id: "internal-bot",
      label: "Internal bot",
      command: "/usr/local/bin/internal",
      iconType: "custom" as const,
    };
    for (const app of [
      "internal-bot",
      "internal",
      "internal.exe",
      "INTERNAL.CMD",
      "internal.bat",
      "internal.sh",
    ]) {
      expect(
        resolveTerminalCenterTabPresentation({
          ...options,
          reportedApp: app,
          configuredAgents: [custom],
        }).toolbarAgent?.id,
      ).toBe(custom.id);
    }
  });

  it("uses the reported identity for unconfigured agents and preserves terminal titles", () => {
    for (const reportedApp of ["mcode", "MCODE.EXE", "mcode.cmd", "mcode.bat", "mcode.sh"]) {
      const minimax = resolveTerminalCenterTabPresentation({ ...options, reportedApp });
      expect(minimax.toolbarAgent).toMatchObject({
        id: "minimax-code",
        label: "MiniMax Code",
        command: "",
        iconType: "built-in",
      });
      expect(minimax.displayTitle).toBe("Release checklist");
    }
    const named = resolveTerminalCenterTabPresentation({
      ...options,
      reportedApp: "goose",
      customTitle: "Review queue",
    });
    expect(named.displayTitle).toBe("Review queue");
    expect(named.toolbarAgent?.id).toBe("goose");
    const configured = { id: "mcode", command: "mycmd", label: "My agent", iconType: "custom" };
    const overridden = resolveTerminalCenterTabPresentation({
      ...options,
      reportedApp: "mcode",
      configuredAgents: [configured],
    });
    expect(overridden.toolbarAgent).toMatchObject(configured);
    for (const app of ["hugo", "agent", "node", "node.exe", "cmd.exe", "cargo"]) {
      expect(
        resolveTerminalCenterTabPresentation({ ...options, reportedApp: app }).toolbarAgent,
      ).toBeUndefined();
    }
  });

  it("preserves rename and OSC text, and never brands unknown programs with the previous agent", () => {
    expect(
      resolveTerminalCenterTabPresentation({ ...options, reportedApp: "pi" }).displayTitle,
    ).toBe("Release checklist");
    expect(
      resolveTerminalCenterTabPresentation({ ...options, reportedApp: "pi", customTitle: "QA" })
        .displayTitle,
    ).toBe("QA");
    const named = resolveTerminalCenterTabPresentation({
      ...options,
      customTitle: "Review queue",
      reportedApp: "codex",
    });
    expect(named.displayTitle).toBe("Review queue");
    expect(named.toolbarAgent?.id).toBe("codex");
    expect(
      resolveTerminalCenterTabPresentation({ ...options, reportedApp: null }).toolbarAgent,
    ).toBeUndefined();
    expect(
      resolveTerminalCenterTabPresentation({
        ...options,
        panes: { a: { ...panes.a, dynamicTitle: "claude" } },
        reportedApp: null,
      }).toolbarAgent?.id,
    ).toBe("claude");
    const unknown = resolveTerminalCenterTabPresentation({
      ...options,
      reportedApp: "custom-build-tool",
    });
    expect(unknown.toolbarAgent).toBeUndefined();
    expect(unknown.displayTitle).toContain("Release checklist");
    expect(resolveTerminalCenterTabPresentation(options).toolbarAgent?.id).toBe("codex");
  });

  it("uses the session name from Pi's structured OSC title", () => {
    const result = resolvePaneTitleForCenterTab(
      { ...panes.a, oscTitle: "π - Release - prep - atmos" },
      { reportedApp: "pi" },
    );
    expect(result.displayTitle).toBe("Release - prep");
  });
});
