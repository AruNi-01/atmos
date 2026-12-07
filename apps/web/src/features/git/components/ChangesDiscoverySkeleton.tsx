"use client";

import { useTranslations } from "next-intl";
import { Skeleton, cn } from "@workspace/ui";

export function ChangesDiscoverySkeleton({ surface }: { surface: "landing" | "sidebar" | "diff" }) {
  const t = useTranslations("AppShell.chrome.changes.repositories");
  const sidebar = surface === "sidebar";

  return (
    <div
      role={sidebar ? undefined : "status"}
      aria-hidden={sidebar || undefined}
      data-changes-discovery-skeleton={surface}
      className={cn(
        "flex flex-col gap-3 motion-safe:animate-pulse",
        sidebar && "p-3",
        surface === "diff" && "mx-auto w-full max-w-md px-6 pt-[min(18vh,7.5rem)]",
      )}
    >
      {sidebar ? null : <span className="sr-only">{t("checking")}</span>}
      {surface === "landing" ? (
        <div className="grid grid-cols-2 gap-2" aria-hidden="true">
          {["w-3/4", "w-2/3"].map((width) => (
            <div
              key={width}
              className="flex min-h-12 flex-col justify-center gap-1.5 rounded-md bg-muted/45 px-3"
            >
              <Skeleton className={cn("h-2.5", width)} />
              <Skeleton className="h-2 w-2/5" />
            </div>
          ))}
        </div>
      ) : null}
      <div className="flex flex-col gap-3 px-2" aria-hidden="true">
        <Skeleton className="h-2.5 w-20" />
        {["w-3/4", "w-1/2", "w-2/3"].map((width) => (
          <div key={width} className="flex items-center gap-2">
            <Skeleton className="size-3.5 shrink-0" />
            <Skeleton className={cn("h-2.5", width)} />
          </div>
        ))}
      </div>
    </div>
  );
}
