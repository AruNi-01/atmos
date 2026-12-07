"use client";

import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";
import {
  Circle,
  CircleAlert,
  CircleCheck,
  CircleHelp,
  KeyRound,
  LoaderCircle,
  Pause,
  ShieldQuestion,
} from "lucide-react";
import { useTranslations } from "next-intl";
import { cn } from "@/shared/lib/utils";

const indicators = {
  idle: Circle,
  working: LoaderCircle,
  done: CircleCheck,
  error: CircleAlert,
  blocked: Pause,
  permission: ShieldQuestion,
  auth: KeyRound,
  question: CircleHelp,
};

export function terminalProgramStatusKey(status: TerminalProgramStatus) {
  return status.state === "blocked" ? (status.kind ?? "blocked") : status.state;
}

export function TerminalProgramIndicator({
  status,
  compact,
  className,
}: {
  status: TerminalProgramStatus;
  compact?: boolean;
  className?: string;
}) {
  const t = useTranslations("Terminal.chrome.programStatus");
  const key = terminalProgramStatusKey(status);
  const Icon = indicators[key];
  const label = t(key);
  return (
    <span
      role="img"
      aria-label={label}
      title={label}
      data-program-state={status.state}
      data-program-kind={status.kind || undefined}
      data-program-app={status.app || undefined}
      className={cn(
        "inline-flex shrink-0 items-center gap-1 text-xs text-muted-foreground",
        status.state === "error" && "text-destructive",
        status.state === "blocked" && "text-amber-600 dark:text-amber-400",
        className,
      )}
    >
      <Icon
        aria-hidden
        className={cn("size-3", status.state === "working" && "motion-safe:animate-spin")}
      />
      {!compact && label}
    </span>
  );
}
