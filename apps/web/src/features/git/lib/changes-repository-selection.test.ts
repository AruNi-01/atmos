import { describe, expect, test } from "bun:test";
import type { DiscoveredGitRepository } from "@atmos/api-types/ws/dto/git";
import { selectChangesRepository } from "./changes-repository-selection";
import {
  buildDiffGroupPath,
  getDiffGroupKind,
  getDiffGroupRepository,
} from "@/features/diff/lib/diff-editor-paths";

const checkout = (relative: string): DiscoveredGitRepository => ({
  path: relative ? `/project/${relative}` : "/project",
  relative_path: relative,
  name: relative || "project",
  branch: "main",
  detached_head: null,
});

describe("Changes repository selection", () => {
  test("uses the remembered repository and recovers when it disappears", () => {
    const root = checkout("");
    const child = checkout("child");
    expect(selectChangesRepository([root, child], child.path)).toBe(child.path);
    expect(selectChangesRepository([child, root], "/project/gone")).toBe(root.path);
    expect(selectChangesRepository([child], root.path)).toBe(child.path);
    expect(selectChangesRepository([], root.path)).toBeNull();
  });

  test("two checkouts with the same relative files get independent Diff identities", () => {
    const first = buildDiffGroupPath("unstaged", { repoPath: "/project/one" });
    const second = buildDiffGroupPath("unstaged", { repoPath: "/project/two ?#&/é" });
    expect(first).not.toBe(second);
    expect(getDiffGroupKind(second)).toBe("unstaged");
    expect(getDiffGroupRepository(second)?.repoPath).toBe("/project/two ?#&/é");
    expect(getDiffGroupKind("diff-group://unstaged")).toBe("unstaged");
    expect(getDiffGroupRepository("diff-group://unstaged")).toBeNull();
  });

  test("a commit or alternate base is restored with its repository", () => {
    expect(
      getDiffGroupRepository(
        buildDiffGroupPath("commit", {
          repoPath: "/project/one",
          commitRef: "abad1dea",
        }),
      ),
    ).toEqual({ repoPath: "/project/one", commitRef: "abad1dea", baseBranch: null });
    const branch = buildDiffGroupPath("branch", {
      repoPath: "/project/one",
      baseBranch: "release/1",
    });
    expect(getDiffGroupRepository(branch)?.baseBranch).toBe("release/1");
  });
});
