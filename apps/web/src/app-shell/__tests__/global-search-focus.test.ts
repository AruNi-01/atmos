import { describe, expect, it } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  applyGlobalSearchTypedKey,
  isGlobalSearchShortcutKey,
  resolveGlobalSearchSelectedValue,
  resolveGlobalSearchTypeahead,
} from "@/app-shell/global-search-focus";

function read(relativePath: string) {
  return readFileSync(join(import.meta.dir, relativePath), "utf8");
}

describe("global search focus", () => {
  it("loads the file tree only while the Files search tab is open", () => {
    const search = read("../GlobalSearch.tsx");
    expect(search).toMatch(
      /const fileSearchPath\s*=\s*isGlobalSearchOpen && subView === null && globalSearchTab === "files"\s*\? \(currentEffectivePath \?\? null\)\s*: null;/,
    );
    expect(search).toContain("useFileTreeQuery(fileSearchPath, false)");
  });

  it("keeps navigation keys on the dialog, not the query", () => {
    expect(isGlobalSearchShortcutKey("Tab")).toBe(true);
    expect(isGlobalSearchShortcutKey("Enter")).toBe(true);
    expect(isGlobalSearchShortcutKey("Escape")).toBe(true);
    expect(isGlobalSearchShortcutKey("ArrowDown")).toBe(true);
    expect(isGlobalSearchShortcutKey("a")).toBe(false);
  });

  it("appends printable keys and backspaces the query", () => {
    expect(applyGlobalSearchTypedKey("", "f")).toBe("f");
    expect(applyGlobalSearchTypedKey("fi", " ")).toBe("fi ");
    expect(applyGlobalSearchTypedKey("file", "Backspace")).toBe("fil");
    expect(applyGlobalSearchTypedKey("file", "Delete")).toBe("file");
  });

  it("refocuses the input for typing when another chrome control is focused", () => {
    const input = { tagName: "INPUT" } as HTMLInputElement;
    const tab = { tagName: "BUTTON" } as HTMLButtonElement;

    expect(
      resolveGlobalSearchTypeahead(
        {
          key: "f",
          metaKey: false,
          ctrlKey: false,
          altKey: false,
          isComposing: false,
          target: tab,
        },
        input,
        "",
      ),
    ).toEqual({ focus: true, preventDefault: true, query: "f" });

    expect(
      resolveGlobalSearchTypeahead(
        {
          key: "Backspace",
          metaKey: false,
          ctrlKey: false,
          altKey: false,
          isComposing: false,
          target: tab,
        },
        input,
        "ab",
      ),
    ).toEqual({ focus: true, preventDefault: true, query: "a" });
  });

  it("leaves reserved shortcuts and already-focused typing alone", () => {
    const input = { tagName: "INPUT" } as HTMLInputElement;
    const tab = { tagName: "BUTTON" } as HTMLButtonElement;

    expect(
      resolveGlobalSearchTypeahead(
        {
          key: "ArrowDown",
          metaKey: false,
          ctrlKey: false,
          altKey: false,
          isComposing: false,
          target: tab,
        },
        input,
        "q",
      ),
    ).toBeNull();

    expect(
      resolveGlobalSearchTypeahead(
        {
          key: "f",
          metaKey: false,
          ctrlKey: false,
          altKey: false,
          isComposing: false,
          target: input,
        },
        input,
        "",
      ),
    ).toBeNull();

    expect(
      resolveGlobalSearchTypeahead(
        { key: "k", metaKey: true, ctrlKey: false, altKey: false, isComposing: false, target: tab },
        input,
        "",
      ),
    ).toBeNull();

    expect(
      resolveGlobalSearchTypeahead(
        { key: "f", metaKey: false, ctrlKey: false, altKey: false, isComposing: true, target: tab },
        input,
        "q",
      ),
    ).toEqual({ focus: true, preventDefault: false, query: "q" });
  });

  it("opens onto the command input and typeahead-focuses it while the palette is open", () => {
    const search = read("../GlobalSearch.tsx");
    expect(search).toContain("onOpenAutoFocus");
    expect(search).toContain("resolveGlobalSearchTypeahead");
    expect(search).toContain("inputRef.current?.focus()");

    const content = read("../global-search-content.tsx");
    expect(content).toContain("tabIndex={-1}");
    const inputAt = content.indexOf("CommandInputWithoutBorder");
    const wellAt = content.indexOf("rounded-t-[20px]");
    const tabsAt = content.indexOf("<Tabs");
    const scrollAt = content.indexOf("<ScrollArea");
    const listAt = content.indexOf("<CommandList");
    expect(inputAt).toBeGreaterThan(-1);
    expect(wellAt).toBeGreaterThan(inputAt);
    expect(tabsAt).toBeGreaterThan(wellAt);
    expect(scrollAt).toBeGreaterThan(tabsAt);
    expect(listAt).toBeGreaterThan(scrollAt);
    expect(content).toContain("<ScrollArea scrollFade>");
    expect(content).toContain("max-h-none overflow-visible");
    expect(content).toContain('variant="pill"');
    expect(content).toContain("h-8 gap-1 bg-transparent p-0.5");
    expect(content).toContain("h-7 gap-1.5 px-3 text-sm");

    const command = readFileSync(
      join(import.meta.dir, "../../../../../packages/ui/src/components/ui/command.tsx"),
      "utf8",
    );
    expect(command).toContain("onOpenAutoFocus");
    expect(command).toContain("ref={ref}");
  });

  it("preselects the first filtered result after the query is non-empty", () => {
    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "app",
        query: "theme",
        firstAppItemId: "theme-dark",
      }),
    ).toBe("theme-dark");

    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "files",
        query: "readme",
        firstFilePath: "README.md",
      }),
    ).toBe("README.md");

    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "code",
        query: "TODO",
        firstCodeValue: "src/lib.rs:12",
      }),
    ).toBe("src/lib.rs:12");

    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "sessions",
        query: "",
        firstSessionValue: "session:abc",
      }),
    ).toBe("session:abc");

    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "sessions",
        query: "refactor",
        firstSessionValue: "session:def",
      }),
    ).toBe("session:def");

    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "app",
        query: "missing",
      }),
    ).toBe("");

    expect(
      resolveGlobalSearchSelectedValue({
        isOpen: true,
        tab: "app",
        query: "",
        firstAppItemId: "theme-dark",
      }),
    ).toBe("");
  });

  it("disables cmdk filtering and keeps the selected value controlled", () => {
    const search = read("../GlobalSearch.tsx");
    expect(search).toContain("shouldFilter={false}");
    expect(search).toContain("value={selectedValue}");
    expect(search).toContain("onValueChange={setSelectedValue}");
    expect(search).toContain("resolveGlobalSearchSelectedValue");

    const command = readFileSync(
      join(import.meta.dir, "../../../../../packages/ui/src/components/ui/command.tsx"),
      "utf8",
    );
    expect(command).toContain("shouldFilter={shouldFilter}");
    expect(command).toContain("value={value}");
    expect(command).toContain("onValueChange={onValueChange}");
  });

  it("adds a sessions tab that reuses agent session search and the detail view", () => {
    const focus = read("../global-search-focus.ts");
    expect(focus).toContain('"sessions"');

    const search = read("../GlobalSearch.tsx");
    expect(search).toContain("GLOBAL_SEARCH_TABS");
    expect(search).toContain("SessionSubView");
    expect(search).toContain("onOpenSession={setSessionTarget}");
    expect(search).toContain("onNavigated={() => setGlobalSearchOpen(false)}");
    expect(search).toContain("sessionSyncOnMount={!sessionSourcesSynced}");
    expect(search).toContain("onSessionSourcesSynced={() => setSessionSourcesSynced(true)}");

    const panel = read("../global-search-sessions.tsx");
    expect(panel).toContain("useHostSessionList");
    expect(panel).toContain("syncOnMount");
    expect(panel).toContain("refresh()");
    expect(panel).toContain("HostSessionResultBody");
    const card = read("../../features/agent-sessions/components/HostSessionResultCard.tsx");
    expect(card).toContain('<Folder className="!size-3 shrink-0" />');
    expect(card).toContain('<MessageSquare className="!size-3 shrink-0" />');
    expect(panel).not.toContain("HostSessionFilterSortMenu");
    expect(panel).not.toContain('t("loadMore")');
    expect(panel).toContain("sessionListScrollParent");
    expect(panel).toContain("loadMore()");
    expect(panel).toContain("HostSessionDetailView");
    expect(panel).toContain("onNavigated={onNavigated}");
    expect(panel).toContain("hostSessionOpenTarget");
    expect(panel).toContain("searchQuery={searchQuery}");

    const detail = read("../../features/agent-sessions/components/HostSessionDetailView.tsx");
    expect(detail).toContain("onNavigated?.()");
    const chatResume = detail.slice(
      detail.indexOf("const handleResumeChat"),
      detail.indexOf("const handleResumeTui"),
    );
    const tuiResume = detail.slice(
      detail.indexOf("const handleResumeTui"),
      detail.indexOf("const handleCopyCommand"),
    );
    expect(chatResume).toContain("onNavigated?.()");
    expect(tuiResume).toContain("if (launched)");
    expect(tuiResume.indexOf("onNavigated?.()")).toBeGreaterThan(
      tuiResume.indexOf("if (launched)"),
    );
    expect(tuiResume.indexOf("onNavigated?.()")).toBeLessThan(
      tuiResume.indexOf("setTuiCommand(formatHostSessionTuiLaunch"),
    );

    const hook = read("../../features/agent-sessions/hooks/use-host-session-list.ts");
    expect(hook).toContain("syncOnMount = false");
    expect(hook).toContain("mountSyncPending");
    expect(hook).toContain("syncInFlight");
    const syncRequest = hook.slice(
      hook.indexOf("const sync ="),
      hook.indexOf("void hostSessionApi"),
    );
    expect(syncRequest).toContain("mountSyncPending.current && !syncInFlight.current");
    expect(syncRequest).not.toContain("mountSyncPending.current = false");
    expect(syncRequest).not.toContain("onSourcesSyncedRef.current?.()");
    const disconnected = hook.slice(hook.indexOf("if (!connected)"), hook.indexOf("let cancelled"));
    expect(disconnected).toContain("syncInFlight.current = false");
    expect(disconnected).not.toContain("onSourcesSyncedRef");
    const syncResponse = hook.slice(hook.indexOf(".then((response)"), hook.indexOf(".catch("));
    expect(syncResponse).toContain("mountSyncPending.current = false");
    expect(syncResponse).toContain("onSourcesSyncedRef.current?.()");

    const content = read("../global-search-content.tsx");
    expect(content).toContain('value="sessions"');
    expect(content).toContain("SessionSearchResults");
  });
});
