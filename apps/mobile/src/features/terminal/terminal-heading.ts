import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";
import {
  getTerminalDisplayMeta,
  nextCenterTabSessionOscTitle,
  resolveAgentForTitle,
  type ContestedOwnersMap,
  type TerminalTitleAgent,
} from "@atmos/shared/terminal";
import { MOBILE_TERMINAL_AGENTS } from "@/features/terminal/mobile-terminal-agents";

const programStatusLabels = {
  idle: "Idle",
  working: "Working",
  blocked: "Waiting",
  permission: "Waiting for approval",
  question: "Waiting for input",
  auth: "Waiting for sign-in",
  done: "Done",
  error: "Error",
};

export function mobileProgramStatusLabel(status?: TerminalProgramStatus | null) {
  const key = status?.state === "blocked" ? (status.kind ?? "blocked") : status?.state;
  return key && programStatusLabels[key];
}

export type MobileTerminalHeading = {
  agentId?: string;
  sessionOscTitle?: string;
  title: string;
};

/** Same title as the web center terminal tab: stable broadcast topic, not live spinner text. */
export function resolveMobileTerminalHeading(input: {
  baseTitle?: string;
  reportedApp?: string | null;
  configuredAgents?: TerminalTitleAgent[];
  contestedOwners?: ContestedOwnersMap;
  dynamicTitle?: string;
  oscTitle?: string;
  sessionOscTitle?: string;
}): MobileTerminalHeading {
  const baseTitle = input.baseTitle?.trim() ?? "";
  const agents = input.configuredAgents?.length
    ? [...input.configuredAgents, ...MOBILE_TERMINAL_AGENTS]
    : MOBILE_TERMINAL_AGENTS;
  const shapeAgent = agents.find(
    (agent) => agent.label.trim().toLowerCase() === baseTitle.toLowerCase(),
  );
  const sessionOscTitle = nextCenterTabSessionOscTitle(
    input.sessionOscTitle,
    input.oscTitle ?? input.sessionOscTitle,
    {
      dynamicTitle: input.dynamicTitle,
      toolbarAgent:
        resolveAgentForTitle(input.dynamicTitle, agents, {
          contestedOwners: input.contestedOwners,
        }) ?? shapeAgent,
    },
  );
  const auto = getTerminalDisplayMeta({
    baseTitle,
    reportedApp: input.reportedApp,
    configuredAgents: agents,
    contestedOwners: input.contestedOwners,
    dynamicTitle: input.dynamicTitle,
    oscTitle: sessionOscTitle,
  });
  const title =
    (auto.displayTitle || auto.primaryTitle || "").trim() ||
    auto.toolbarAgent?.label?.trim() ||
    baseTitle ||
    "Terminal";

  return {
    agentId: auto.toolbarAgent?.id,
    sessionOscTitle,
    title,
  };
}
