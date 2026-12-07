"use client";

import { useState } from "react";
import { useTranslations } from "next-intl";
import { Popover, PopoverContent, PopoverTrigger } from "@workspace/ui";
import type { DiscoveredGitRepository } from "@atmos/api-types/ws/dto/git";
import { cn } from "@/shared/lib/utils";

const CARD_CLASS =
  "flex min-h-12 min-w-0 cursor-pointer flex-col justify-center rounded-md bg-muted/45 px-3 py-1.5 text-left hover:bg-muted/70 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring data-[selected=true]:bg-accent data-[selected=true]:hover:bg-accent";

export type ChangesRepositoryPicker = {
  repositories: readonly DiscoveredGitRepository[];
  onSelectRepository: (path: string) => void;
};

export function ChangesRepositoryCards({
  repositories,
  selectedPath,
  onSelectRepository,
}: ChangesRepositoryPicker & { selectedPath: string | null }) {
  const t = useTranslations("AppShell.chrome.changes.repositories");
  const [moreOpen, setMoreOpen] = useState(false);
  if (repositories.length < 2) return null;
  const hasMore = repositories.length > 4;
  const card = (repo: DiscoveredGitRepository) => (
    <button
      key={repo.path}
      type="button"
      title={repo.relative_path || repo.path}
      aria-pressed={selectedPath === repo.path}
      data-selected={selectedPath === repo.path}
      onClick={() => {
        onSelectRepository(repo.path);
        setMoreOpen(false);
      }}
      className={CARD_CLASS}
    >
      <span className="w-full truncate text-xs font-medium">{repo.name}</span>
      <span className="w-full truncate font-mono text-[11px] text-muted-foreground">
        {repo.branch ??
          (repo.detached_head ? t("detached", { commit: repo.detached_head }) : t("unknownBranch"))}
      </span>
    </button>
  );

  return (
    <div
      className="grid grid-cols-2 gap-2"
      aria-label={t("section")}
      data-changes-repository-cards=""
    >
      {repositories.slice(0, hasMore ? 3 : 4).map(card)}
      {hasMore ? (
        <Popover open={moreOpen} onOpenChange={setMoreOpen}>
          <PopoverTrigger asChild>
            <button
              type="button"
              data-selected={repositories.slice(3).some((repo) => repo.path === selectedPath)}
              className={cn(CARD_CLASS, "text-xs")}
            >
              {t("more")}
            </button>
          </PopoverTrigger>
          <PopoverContent align="end" className="w-[min(24rem,85vw)]">
            <div className="grid max-h-[55vh] grid-cols-2 gap-2 overflow-y-auto p-0.5">
              {repositories.slice(3).map(card)}
            </div>
          </PopoverContent>
        </Popover>
      ) : null}
    </div>
  );
}
