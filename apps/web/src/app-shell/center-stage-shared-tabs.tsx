"use client";

import React from "react";
import { useTranslations } from "next-intl";
import {
  Circle,
  GitCompare,
  LayoutDashboard,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  X,
  getFileIconProps,
} from "@workspace/ui";
import {
  Tabs as MotionTabs,
  TabsList as MotionTabsList,
  TabsTrigger as MotionTabsTrigger,
} from "@workspace/ui/components/motion/tabs";
import {
  BookOpen,
  Bot,
  FileCheckCorner,
  FileDiff,
  FolderTree,
  GitBranch,
  GitPullRequest,
  GitMergeIcon,
  GitCommitHorizontal,
  GitGraph,
  Globe,
  MessagesSquare,
  Play,
  SquareTerminal as TerminalIcon,
  Workflow,
} from "lucide-react";
import { Github } from "@workspace/ui/components/icons/lucide-brand-icons";
import { SimulatorTabIcon } from "@/features/simulator/components/SimulatorTabIcon";

import {
  EDITOR_REVIEW_DIFF_PREFIX,
  getEditorDisplayPath,
  isConflictResolveEditorPath,
  isReviewGroupEditorPath,
  type OpenFile,
} from "@/features/editor/store/use-editor-store";
import { isDiffGroupEditorPath } from "@/features/diff/lib/diff-editor-paths";
import { AgentIcon } from "@/features/agent/components/AgentIcon";
import { useTerminalCenterTabPresentation } from "@/features/terminal/hooks/use-terminal-center-tab-presentation";
import { cn } from "@/shared/lib/utils";
import { CenterTabHeldShortcut } from "@/app-shell/HeldShortcutBadge";
import {
  AgentChatTabStatusIndicator,
  CenterStageShortcutTooltipBody,
  TerminalTabAgentIndicatorWithPanes,
  type TabGroupItem,
} from "@/app-shell/center-stage-tabs";
import { preventNonPrimaryTabActivate } from "@/app-shell/center-stage-tab-model";

/** Tasks-page motion pill trigger density, on Atmos surfaces. */
export const CENTER_STAGE_TAB_CLASS =
  "pointer-events-auto group h-7 shrink-0 gap-1.5 px-1.5 text-xs aria-selected:!text-foreground";

export const CENTER_STAGE_TAB_INDICATOR_CLASS = "bg-active";

/** Icon-only pills stay circular (h-7) instead of collapsing into an oval. */
export const CENTER_STAGE_ICON_TAB_CLASS = "w-7 px-0";

/** Hover control that replaces the leading tab icon. Defaults to close. */
export function CenterStageTabCloseButton({
  children,
  className,
  label,
  onClose,
}: {
  children?: React.ReactNode;
  className?: string;
  label: string;
  onClose: () => void;
}) {
  return (
    <span
      role="button"
      aria-label={label}
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => {
        event.stopPropagation();
        onClose();
      }}
      className={cn(
        "flex size-3.5 shrink-0 cursor-pointer items-center justify-center rounded-full hover:bg-current/15",
        className,
      )}
    >
      {children ?? <X className="size-3" />}
    </span>
  );
}

/** Leading glyph that swaps to close, or a custom hover action, on tab hover. */
export function CenterStageTabIconSlot({
  children,
  closeLabel,
  hoverIcon,
  hoverLabel,
  onClose,
  onHoverAction,
}: {
  children: React.ReactNode;
  closeLabel?: string;
  hoverIcon?: React.ReactNode;
  hoverLabel?: string;
  onClose?: () => void;
  onHoverAction?: () => void;
}) {
  const hover = onClose
    ? { label: closeLabel ?? "", icon: <X className="size-3" />, onAction: onClose }
    : onHoverAction
      ? { label: hoverLabel ?? "", icon: hoverIcon, onAction: onHoverAction }
      : null;

  return (
    <span className="relative flex size-3.5 shrink-0 items-center justify-center">
      <span className={cn("flex items-center justify-center", hover && "group-hover:invisible")}>
        {children}
      </span>
      {hover ? (
        <CenterStageTabCloseButton
          label={hover.label}
          onClose={hover.onAction}
          className="pointer-events-none absolute inset-0 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100"
        >
          {hover.icon}
        </CenterStageTabCloseButton>
      ) : null}
    </span>
  );
}

export const CenterStageTab = React.forwardRef<
  HTMLButtonElement,
  React.ComponentProps<typeof MotionTabsTrigger>
>(function CenterStageTab({ className, ...props }, ref) {
  return (
    <MotionTabsTrigger
      ref={ref}
      className={cn(CENTER_STAGE_TAB_CLASS, className)}
      indicatorClassName={CENTER_STAGE_TAB_INDICATOR_CLASS}
      {...props}
    />
  );
});

type SessionDisplay = {
  sessionTitle?: string | null;
  revisionLabel?: string | null;
} | null;

export type CenterStageSurfaceTabVariant =
  | "file"
  | "diff"
  | "diff-group"
  | "review-diff"
  | "conflict"
  | "github-pr"
  | "github-issue"
  | "github-action"
  | "git-commit"
  | "browser";

export function CenterStageTabList({
  actions,
  afterTabs,
  children,
  className,
  isReordering,
  onValueChange,
  orientation = "horizontal",
  value,
}: {
  /** Always-right chrome (fullscreen, tab groups). */
  actions?: React.ReactNode;
  /** Follows the last tab; pins to the strip end when tabs overflow. */
  afterTabs?: React.ReactNode;
  children: React.ReactNode;
  className?: string;
  isReordering?: boolean;
  onValueChange?: (value: string) => void;
  orientation?: "horizontal" | "vertical";
  value: string;
}) {
  const vertical = orientation === "vertical";
  return (
    <div
      className={cn(
        vertical
          ? "desktop-no-drag relative z-20 flex shrink-0 flex-col items-stretch gap-0.5 px-1 py-2"
          : "desktop-no-drag relative z-20 flex w-full shrink-0 items-center gap-0.5 px-2 py-1",
        className,
      )}
    >
      <MotionTabs
        value={value}
        onValueChange={onValueChange}
        variant="pill"
        orientation={orientation}
        className={
          vertical
            ? "flex h-full min-h-0 min-w-0 flex-[0_1_auto] flex-col items-stretch"
            : "flex min-h-0 min-w-0 flex-[0_1_auto] items-center"
        }
      >
        <MotionTabsList
          className={
            vertical
              ? "flex h-full max-h-full min-h-0 w-11 flex-col items-center justify-start overflow-hidden bg-[color-mix(in_oklab,var(--popover),black_10%)] p-1"
              : "flex h-8 max-w-full min-w-0 justify-start overflow-hidden bg-background py-0.5 pr-0 pl-0.5"
          }
          indicatorClassName={CENTER_STAGE_TAB_INDICATOR_CLASS}
          isReordering={isReordering}
          trailing={afterTabs}
        >
          {children}
        </MotionTabsList>
      </MotionTabs>
      {actions ? (
        <div
          className={
            vertical ? "mt-auto flex shrink-0 items-center" : "ml-auto flex shrink-0 items-center"
          }
        >
          {actions}
        </div>
      ) : null}
    </div>
  );
}

export function CenterStageScrollableTabs({
  children,
  className,
  orientation = "horizontal",
  scrollableTabsRef,
  ...rest
}: {
  children: React.ReactNode;
  className?: string;
  orientation?: "horizontal" | "vertical";
  scrollableTabsRef?: React.Ref<HTMLDivElement | null>;
} & React.HTMLAttributes<HTMLDivElement>) {
  const vertical = orientation === "vertical";
  return (
    <div
      ref={scrollableTabsRef}
      className={cn(
        vertical
          ? "no-scrollbar flex min-h-0 flex-1 flex-col overflow-y-auto"
          : "no-scrollbar flex min-w-0 flex-1 items-center overflow-x-auto",
        className,
      )}
      {...rest}
      data-center-tabs-scroll=""
      data-orientation={orientation}
    >
      {children}
    </div>
  );
}

export function CenterStageStickyTabActions({
  children,
  className,
}: {
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        // Above the list-level active pill (z-0); opaque so scroll cannot show it through + / group chrome.
        "pointer-events-auto relative isolate z-20 flex h-7 shrink-0 items-center gap-0.5 bg-background",
        className,
      )}
      onPointerDown={(event) => event.stopPropagation()}
    >
      {children}
    </div>
  );
}

export function CenterStageOverviewTab({
  className,
  closeLabel,
  label,
  onClose,
  onContextMenu,
  shortcutDigit = 0,
  value = "overview",
}: {
  className?: string;
  closeLabel?: string;
  label: string;
  onClose?: () => void;
  onContextMenu?: (event: React.MouseEvent) => void;
  shortcutDigit?: number | null;
  value?: string;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <CenterStageTab
          value={value}
          aria-label={label}
          onPointerDown={(event) => {
            preventNonPrimaryTabActivate(event);
            event.stopPropagation();
          }}
          onContextMenu={onContextMenu}
          className={className}
        >
          <CenterStageTabIconSlot closeLabel={closeLabel} onClose={onClose}>
            <LayoutDashboard className="size-3.5" />
          </CenterStageTabIconSlot>
          <span className="max-w-[180px] truncate whitespace-nowrap">{label}</span>
          <CenterTabHeldShortcut digit={shortcutDigit} />
        </CenterStageTab>
      </TooltipTrigger>
      <TooltipContent side="bottom">
        <CenterStageShortcutTooltipBody digit={shortcutDigit}>
          {label}
        </CenterStageShortcutTooltipBody>
      </TooltipContent>
    </Tooltip>
  );
}

export function CenterStageFileIcon({ className, name }: { className?: string; name: string }) {
  const iconProps = getFileIconProps({ name, isDir: false, className });
  // eslint-disable-next-line @next/next/no-img-element -- file icons are tiny decorative SVG/data assets from the UI package.
  return <img {...iconProps} alt="" />;
}

export function getCenterStageSurfaceTabVariant(path: string): CenterStageSurfaceTabVariant {
  if (path.startsWith(EDITOR_REVIEW_DIFF_PREFIX) || isReviewGroupEditorPath(path)) {
    return "review-diff";
  }
  if (isDiffGroupEditorPath(path)) {
    return "diff-group";
  }
  if (isConflictResolveEditorPath(path)) {
    return "conflict";
  }
  return "file";
}

export function BrowserTabFavicon({
  className,
  faviconUrl,
}: {
  className?: string;
  faviconUrl?: string | null;
}) {
  const resolvedFaviconUrl = faviconUrl?.trim() || "";

  return (
    <span className={cn("relative size-3.5 shrink-0", className)}>
      <Globe
        className={cn("absolute inset-0 size-3.5 text-current/70", resolvedFaviconUrl && "hidden")}
      />
      {resolvedFaviconUrl ? (
        // eslint-disable-next-line @next/next/no-img-element -- Dynamic external favicons are tiny and may not be configured for next/image domains.
        <img
          key={resolvedFaviconUrl}
          src={resolvedFaviconUrl}
          alt=""
          className="absolute inset-0 size-3.5 rounded-[2px]"
          onError={(event) => {
            event.currentTarget.style.display = "none";
            event.currentTarget.previousElementSibling?.classList.remove("hidden");
          }}
        />
      ) : null}
    </span>
  );
}

export function CenterStageSurfaceContentTab({
  closeLabel,
  faviconUrl,
  isDirty = false,
  isPreview = false,
  name,
  onClose,
  onContextMenu,
  onDoubleClick,
  path,
  shortcutDigit,
  tooltip,
  value,
  variant = "file",
}: {
  closeLabel?: string;
  faviconUrl?: string;
  isDirty?: boolean;
  isPreview?: boolean;
  name: string;
  onClose?: () => void;
  onContextMenu?: (event: React.MouseEvent<HTMLButtonElement>) => void;
  onDoubleClick?: () => void;
  path: string;
  shortcutDigit?: number | null;
  tooltip?: React.ReactNode;
  value: string;
  variant?: CenterStageSurfaceTabVariant;
}) {
  const t = useTranslations("appShell.centerStageSharedTabs");
  const resolvedTooltip = tooltip ?? path;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <CenterStageTab
          value={value}
          onPointerDown={preventNonPrimaryTabActivate}
          onContextMenu={onContextMenu}
          onDoubleClick={onDoubleClick}
        >
          <CenterStageTabIconSlot
            closeLabel={onClose ? (closeLabel ?? t("closeTab")) : undefined}
            onClose={onClose}
          >
            {variant === "review-diff" ? (
              <FileCheckCorner className="size-3.5 shrink-0 text-blue-400" />
            ) : variant === "diff" || variant === "diff-group" ? (
              <GitCompare className="size-3.5 shrink-0 text-emerald-500" />
            ) : variant === "conflict" ? (
              <GitMergeIcon className="size-3.5 shrink-0 text-amber-500" />
            ) : variant === "github-pr" ? (
              <GitPullRequest className="size-3.5 shrink-0" />
            ) : variant === "github-issue" ? (
              <Circle className="size-3.5 shrink-0" />
            ) : variant === "github-action" ? (
              <Workflow className="size-3.5 shrink-0" />
            ) : variant === "git-commit" ? (
              <GitCommitHorizontal className="size-3.5 shrink-0" />
            ) : variant === "browser" ? (
              <BrowserTabFavicon faviconUrl={faviconUrl} />
            ) : (
              <CenterStageFileIcon name={name} className="size-3.5 shrink-0" />
            )}
          </CenterStageTabIconSlot>
          <span
            className={cn(
              "max-w-[180px] truncate whitespace-nowrap",
              variant === "review-diff" && "text-blue-400",
              variant === "diff-group" && "text-emerald-500",
              variant === "conflict" && "text-amber-500",
              isPreview && "italic",
            )}
          >
            {name}
          </span>
          {isDirty ? (
            <Circle className="size-1.5 shrink-0 fill-current group-hover:invisible" />
          ) : null}
          <CenterTabHeldShortcut digit={shortcutDigit} />
        </CenterStageTab>
      </TooltipTrigger>
      <TooltipContent side="bottom" className="max-w-md break-all">
        <CenterStageShortcutTooltipBody digit={shortcutDigit}>
          {resolvedTooltip}
        </CenterStageShortcutTooltipBody>
      </TooltipContent>
    </Tooltip>
  );
}

function CenterStageTerminalTabGroupItemContent({
  effectiveContextId,
  tab,
  label,
  wrapLeading,
}: {
  effectiveContextId?: string;
  tab: TabGroupItem;
  label: (text: string) => React.ReactNode;
  wrapLeading: (node: React.ReactNode) => React.ReactNode;
}) {
  // Reads customTitle + representative pane title from the terminal store.
  const presentation = useTerminalCenterTabPresentation({
    contextId: effectiveContextId ?? "",
    tabId: tab.value,
    fallbackTitle: tab.label,
  });

  const displayTitle = effectiveContextId ? presentation.displayTitle : tab.label;
  const toolbarAgent = effectiveContextId ? presentation.toolbarAgent : undefined;

  const leadingIcon = toolbarAgent ? (
    toolbarAgent.iconType === "built-in" ? (
      <AgentIcon registryId={toolbarAgent.id} name={toolbarAgent.label} size={14} />
    ) : (
      <Bot className="size-3.5 shrink-0 text-muted-foreground" />
    )
  ) : (
    <TerminalIcon className="size-3.5 shrink-0" />
  );

  return (
    <>
      {wrapLeading(leadingIcon)}
      {label(displayTitle)}
      {effectiveContextId ? (
        <TerminalTabAgentIndicatorWithPanes
          contextId={effectiveContextId}
          tabId={tab.value}
          sourcePaneId={presentation.sourcePaneId}
        />
      ) : null}
    </>
  );
}

export function CenterStageTabGroupItemContent({
  closeLabel,
  effectiveContextId,
  onClose,
  tab,
}: {
  closeLabel?: string;
  effectiveContextId?: string;
  onClose?: () => void;
  tab: TabGroupItem;
}) {
  const textClassName = cn(
    "min-w-0 flex-1 truncate text-[13px] font-medium whitespace-nowrap",
    (tab.kind === "diff" || tab.kind === "diff-group") && "text-emerald-500",
    tab.kind === "review-diff" && "text-blue-400",
    tab.kind === "conflict" && "text-amber-500",
    tab.file?.isPreview && "italic",
  );

  // data-tab-group-label is measured by SortableTabGroupItem for truncation tooltips.
  const label = (text: string) => (
    <span data-tab-group-label className={textClassName}>
      {text}
    </span>
  );

  const leading = (node: React.ReactNode) => (
    <CenterStageTabIconSlot closeLabel={closeLabel} onClose={onClose}>
      {node}
    </CenterStageTabIconSlot>
  );

  if (tab.kind === "overview") {
    return (
      <>
        {leading(<LayoutDashboard className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "wiki") {
    return (
      <>
        {leading(<BookOpen className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "project-wiki") {
    return (
      <>
        {leading(<TerminalIcon className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "code-review") {
    return (
      <>
        {leading(<TerminalIcon className="size-3.5 shrink-0 text-primary" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "terminal") {
    return (
      <CenterStageTerminalTabGroupItemContent
        effectiveContextId={effectiveContextId}
        tab={tab}
        label={label}
        wrapLeading={leading}
      />
    );
  }

  if (
    tab.kind === "github-pr" ||
    tab.kind === "github-issue" ||
    tab.kind === "github-action" ||
    tab.kind === "git-commit"
  ) {
    return (
      <>
        {leading(
          tab.kind === "github-pr" ? (
            <GitPullRequest className="size-3.5 shrink-0" />
          ) : tab.kind === "github-issue" ? (
            <Circle className="size-3.5 shrink-0" />
          ) : tab.kind === "github-action" ? (
            <Workflow className="size-3.5 shrink-0" />
          ) : (
            <GitCommitHorizontal className="size-3.5 shrink-0" />
          ),
        )}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "simulator") {
    return (
      <>
        {leading(<SimulatorTabIcon className="size-3.5 shrink-0" contextId={effectiveContextId} />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "git-history") {
    return (
      <>
        {leading(<GitGraph className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "changes") {
    return (
      <>
        {leading(<GitBranch className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "review") {
    return (
      <>
        {leading(<FileDiff className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "run") {
    return (
      <>
        {leading(<Play className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "github") {
    return (
      <>
        {leading(<Github className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "files") {
    return (
      <>
        {leading(<FolderTree className="size-3.5 shrink-0" />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "browser") {
    return (
      <>
        {leading(<BrowserTabFavicon faviconUrl={tab.faviconUrl} />)}
        {label(tab.label)}
      </>
    );
  }

  if (tab.kind === "agent-chat") {
    const providerId = tab.providerId?.trim() || "";
    const chatId = tab.chatId?.trim() || "";
    return (
      <>
        {leading(
          providerId ? (
            <AgentIcon registryId={providerId} name={providerId} size={14} />
          ) : (
            <MessagesSquare className="size-3.5 shrink-0" />
          ),
        )}
        {label(tab.label)}
        {chatId ? <AgentChatTabStatusIndicator chatId={chatId} /> : null}
      </>
    );
  }

  if (!tab.file) {
    return (
      <>
        {leading(
          tab.kind === "review-diff" ? (
            <FileCheckCorner className="size-3.5 shrink-0 text-blue-400" />
          ) : tab.kind === "diff" || tab.kind === "diff-group" ? (
            <GitCompare className="size-3.5 shrink-0 text-emerald-500" />
          ) : tab.kind === "conflict" ? (
            <GitMergeIcon className="size-3.5 shrink-0 text-amber-500" />
          ) : (
            <CenterStageFileIcon name={tab.label} className="size-3.5 shrink-0" />
          ),
        )}
        {label(tab.label)}
      </>
    );
  }

  return (
    <>
      {leading(
        tab.kind === "review-diff" ? (
          <FileCheckCorner className="size-3.5 shrink-0 text-blue-400" />
        ) : tab.kind === "diff" || tab.kind === "diff-group" ? (
          <GitCompare className="size-3.5 shrink-0 text-emerald-500" />
        ) : tab.kind === "conflict" ? (
          <GitMergeIcon className="size-3.5 shrink-0 text-amber-500" />
        ) : (
          <CenterStageFileIcon name={tab.file.name} className="size-3.5 shrink-0" />
        ),
      )}
      {label(tab.file.name)}
      {tab.file.isDirty ? (
        <Circle className="size-1.5 shrink-0 fill-current text-muted-foreground group-hover:invisible" />
      ) : null}
    </>
  );
}

export function CenterStageOpenFileTab({
  closeLabel,
  displayPath: displayPathProp,
  file,
  onClose,
  onContextMenuRequest,
  onPreviewPin,
  sessionDisplay,
  shortcutDigit,
  tabValue,
  variant: variantProp,
}: {
  closeLabel?: string;
  displayPath?: string;
  file: OpenFile;
  onClose: (file: OpenFile) => void;
  onContextMenuRequest: (event: React.MouseEvent<HTMLButtonElement>, file: OpenFile) => void;
  onPreviewPin: (file: OpenFile) => void;
  sessionDisplay: SessionDisplay;
  shortcutDigit?: number | null;
  tabValue?: string;
  variant?: CenterStageSurfaceTabVariant;
}) {
  const variant = variantProp ?? getCenterStageSurfaceTabVariant(file.path);
  const isReviewDiff = variant === "review-diff";
  const displayPath = displayPathProp ?? getEditorDisplayPath(file.path);

  return (
    <CenterStageSurfaceContentTab
      value={tabValue ?? file.path}
      name={file.name}
      path={displayPath}
      variant={variant}
      isDirty={file.isDirty}
      isPreview={file.isPreview}
      shortcutDigit={shortcutDigit}
      closeLabel={closeLabel}
      onClose={() => onClose(file)}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onContextMenuRequest(event, file);
      }}
      onDoubleClick={() => {
        if (file.isPreview) {
          onPreviewPin(file);
        }
      }}
      tooltip={
        <>
          {displayPath}
          {isReviewDiff &&
          sessionDisplay &&
          (sessionDisplay.sessionTitle || sessionDisplay.revisionLabel) ? (
            <span className="text-background/70">
              {" "}
              /{" "}
              {[sessionDisplay.sessionTitle, sessionDisplay.revisionLabel]
                .filter(Boolean)
                .join(" - ")}
            </span>
          ) : null}
        </>
      }
    />
  );
}
