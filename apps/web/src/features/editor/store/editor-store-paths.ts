import { detectCodeLanguage } from "@/shared/lib/code-language";
import {
  getDiffGroupRepository,
  getDiffGroupTabLabel,
  isDiffGroupEditorPath,
} from "@/features/diff/lib/diff-editor-paths";
import { createTranslator } from "next-intl";
import enMessages from "../../../../messages/en.json";
import zhMessages from "../../../../messages/zh.json";
import { currentAppLocale } from "@/shared/lib/current-app-locale";

/** @deprecated Per-file diff tabs — use `diff-group://` instead */
export const EDITOR_DIFF_PREFIX = "diff://";
export const EDITOR_REVIEW_DIFF_PREFIX = "review-diff://";
export const EDITOR_REVIEW_GROUP_PREFIX = "review-group://";
export const EDITOR_CONFLICT_RESOLVE_PREFIX = "git-conflict-resolve://";
export const EDITOR_CONFLICT_RESOLVE_ALL_PATH = `${EDITOR_CONFLICT_RESOLVE_PREFIX}merge-conflicts`;
/** Read-only conflict viewer (no accept/reject), e.g. PR Checks for a non-local PR. */
export const EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT = "ro";
export const EDITOR_CONFLICT_RESOLVE_READONLY_ALL_PATH = `${EDITOR_CONFLICT_RESOLVE_PREFIX}${EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT}/merge-conflicts`;

type EditorPathSuffixKind = "diff" | "review" | "conflict";

const EDITOR_PATH_SUFFIXES: Record<EditorPathSuffixKind, string[]> = {
  diff: [" (Diff)", "（对比）"],
  review: [" (Review)", "（审查）"],
  conflict: [" (Conflict)", "（冲突）"],
};

let cachedEditorPathsLocale: "en" | "zh" | null = null;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
let cachedEditorPathsTranslator: any = null;

function editorPathsT(key: string): string {
  const locale = currentAppLocale("en") === "zh" ? "zh" : "en";
  if (!cachedEditorPathsTranslator || cachedEditorPathsLocale !== locale) {
    cachedEditorPathsLocale = locale;
    cachedEditorPathsTranslator = createTranslator({
      locale,
      messages: locale === "zh" ? zhMessages : enMessages,
      namespace: "Editor.chrome.paths",
    });
  }
  return cachedEditorPathsTranslator(key as never);
}

function getEditorPathSuffix(kind: EditorPathSuffixKind): string {
  return editorPathsT(`suffixes.${kind}`);
}

function ensureEditorPathSuffix(name: string, kind: EditorPathSuffixKind): string {
  const suffix = getEditorPathSuffix(kind);
  const candidates = new Set([suffix, ...EDITOR_PATH_SUFFIXES[kind]]);
  for (const candidate of candidates) {
    if (name.endsWith(candidate)) {
      return name;
    }
  }
  return `${name}${suffix}`;
}

export function isReviewGroupEditorPath(path: string): boolean {
  return path.startsWith(EDITOR_REVIEW_GROUP_PREFIX);
}

export function isGroupedDiffEditorPath(path: string): boolean {
  return isDiffGroupEditorPath(path) || isReviewGroupEditorPath(path);
}

export function isDiffEditorPath(path: string): boolean {
  return (
    path.startsWith(EDITOR_DIFF_PREFIX) ||
    isGroupedDiffEditorPath(path) ||
    path.startsWith(EDITOR_REVIEW_DIFF_PREFIX)
  );
}

export function isConflictResolveEditorPath(path: string): boolean {
  return path.startsWith(EDITOR_CONFLICT_RESOLVE_PREFIX);
}

export function isConflictResolveReadOnlyPath(path: string): boolean {
  return path.startsWith(
    `${EDITOR_CONFLICT_RESOLVE_PREFIX}${EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT}/`,
  );
}

export type ConflictResolvePrRef = {
  owner: string;
  repo: string;
  prNumber: number;
};

export const EDITOR_CONFLICT_RESOLVE_REPO_PREFIX = `${EDITOR_CONFLICT_RESOLVE_PREFIX}repo/`;

export function buildConflictResolveRepoPath(repoPath: string): string {
  return `${EDITOR_CONFLICT_RESOLVE_REPO_PREFIX}${encodeURIComponent(repoPath)}/merge-conflicts`;
}

export function getConflictResolveRepoPath(path: string): string | null {
  if (!path.startsWith(EDITOR_CONFLICT_RESOLVE_REPO_PREFIX)) return null;
  const encoded = path.slice(EDITOR_CONFLICT_RESOLVE_REPO_PREFIX.length).split("/", 1)[0];
  try {
    return encoded ? decodeURIComponent(encoded) : null;
  } catch {
    return null;
  }
}

/** Build a conflict-resolve editor path (optional read-only, optional single file, optional PR context). */
export function buildConflictResolveEditorPath(
  sourcePath: string = "merge-conflicts",
  options?: { readOnly?: boolean; pr?: ConflictResolvePrRef },
): string {
  const normalized = sourcePath.replace(/^\/+/, "") || "merge-conflicts";
  if (options?.pr) {
    const { owner, repo, prNumber } = options.pr;
    // git-conflict-resolve://ro/pr/{owner}/{repo}/{n}/[file path | merge-conflicts]
    const body = `pr/${owner}/${repo}/${prNumber}/${normalized}`;
    return options.readOnly
      ? `${EDITOR_CONFLICT_RESOLVE_PREFIX}${EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT}/${body}`
      : `${EDITOR_CONFLICT_RESOLVE_PREFIX}${body}`;
  }
  if (options?.readOnly) {
    return `${EDITOR_CONFLICT_RESOLVE_PREFIX}${EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT}/${normalized}`;
  }
  return `${EDITOR_CONFLICT_RESOLVE_PREFIX}${normalized}`;
}

/** Parse PR context encoded in a conflict-resolve path, if any. */
export function parseConflictResolvePrRef(
  path: string,
): (ConflictResolvePrRef & { filePath: string }) | null {
  if (!isConflictResolveEditorPath(path)) return null;
  let rest = path.slice(EDITOR_CONFLICT_RESOLVE_PREFIX.length);
  if (rest.startsWith(`${EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT}/`)) {
    rest = rest.slice(EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT.length + 1);
  }
  if (!rest.startsWith("pr/")) return null;
  const parts = rest.slice(3).split("/");
  // owner / repo / prNumber / ...file
  if (parts.length < 4) return null;
  const [owner, repo, prStr, ...fileParts] = parts;
  const prNumber = Number(prStr);
  if (!owner || !repo || !Number.isFinite(prNumber) || prNumber <= 0) return null;
  const filePath = fileParts.join("/") || "merge-conflicts";
  return { owner, repo, prNumber, filePath };
}

/** UI-facing path (tab tooltip / labels). Strips virtual schemes like `untitled:`. */
export function getEditorDisplayPath(path: string): string {
  if (path.startsWith("untitled:")) {
    return path.slice("untitled:".length) || "Untitled.md";
  }
  return (
    getDiffGroupRepository(path)?.repoPath ??
    getConflictResolveRepoPath(path) ??
    getEditorSourcePath(path)
  );
}

export function getEditorSourcePath(path: string): string {
  if (path.startsWith(EDITOR_REVIEW_GROUP_PREFIX)) {
    return path.slice(EDITOR_REVIEW_GROUP_PREFIX.length);
  }

  if (path.startsWith(EDITOR_REVIEW_DIFF_PREFIX)) {
    const rest = path.slice(EDITOR_REVIEW_DIFF_PREFIX.length);
    const slashIdx = rest.indexOf("/");
    return slashIdx >= 0 ? rest.slice(slashIdx + 1) : rest;
  }

  if (path.startsWith(EDITOR_DIFF_PREFIX)) {
    return path.slice(EDITOR_DIFF_PREFIX.length);
  }

  if (isConflictResolveEditorPath(path)) {
    if (path.startsWith(EDITOR_CONFLICT_RESOLVE_REPO_PREFIX)) return "merge-conflicts";
    let rest = path.slice(EDITOR_CONFLICT_RESOLVE_PREFIX.length);
    if (rest.startsWith(`${EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT}/`)) {
      rest = rest.slice(EDITOR_CONFLICT_RESOLVE_READONLY_SEGMENT.length + 1);
    }
    // Strip pr/{owner}/{repo}/{n}/ prefix so tab labels use the real file path.
    const prMatch = rest.match(/^pr\/[^/]+\/[^/]+\/\d+\/(.+)$/);
    if (prMatch?.[1]) {
      return prMatch[1];
    }
    return rest;
  }

  return path;
}

export function getReviewDiffSnapshotGuid(path: string): string | null {
  if (!path.startsWith(EDITOR_REVIEW_DIFF_PREFIX)) return null;
  const rest = path.slice(EDITOR_REVIEW_DIFF_PREFIX.length);
  const slashIdx = rest.indexOf("/");
  return slashIdx >= 0 ? rest.slice(0, slashIdx) : null;
}

export function getReviewGroupRevisionGuid(path: string): string | null {
  if (!path.startsWith(EDITOR_REVIEW_GROUP_PREFIX)) return null;
  const revisionGuid = path.slice(EDITOR_REVIEW_GROUP_PREFIX.length);
  return revisionGuid || null;
}

export function getLanguageFromPath(path: string): string {
  return detectCodeLanguage(getEditorSourcePath(path));
}

export function isBinaryFile(path: string): boolean {
  const ext = getEditorSourcePath(path).split(".").pop()?.toLowerCase();
  const binaryExts = [
    "png",
    "jpg",
    "jpeg",
    "gif",
    "svg",
    "webp",
    "ico",
    "bmp",
    "tiff",
    "pdf",
    "mp4",
    "webm",
    "ogg",
    "mp3",
    "wav",
    "zip",
    "tar",
    "gz",
    "7z",
    "rar",
    // Office docs often need special handling, treat as binary for now
    "doc",
    "docx",
    "xls",
    "xlsx",
    "ppt",
    "pptx",
  ];
  return ext ? binaryExts.includes(ext) : false;
}

export function getFileNameFromPath(path: string): string {
  if (path.startsWith("untitled:")) {
    return path.slice("untitled:".length) || "Untitled.md";
  }

  if (isReviewGroupEditorPath(path)) {
    return editorPathsT("review");
  }

  if (isDiffGroupEditorPath(path)) {
    return getDiffGroupTabLabel(path);
  }

  const sourcePath = getEditorSourcePath(path);
  const baseName = sourcePath.split("/").pop() || sourcePath;

  if (path.startsWith(EDITOR_REVIEW_DIFF_PREFIX)) {
    return ensureEditorPathSuffix(baseName, "review");
  }

  if (isConflictResolveEditorPath(path)) {
    if (sourcePath === "merge-conflicts") {
      return editorPathsT("mergeConflicts");
    }
    return ensureEditorPathSuffix(baseName, "conflict");
  }

  return baseName;
}

function getDiffTabName(name: string): string {
  return ensureEditorPathSuffix(name, "diff");
}

function getReviewDiffTabName(name: string): string {
  return ensureEditorPathSuffix(name, "review");
}

export function getSpecialTabName(path: string, name: string): string {
  if (isReviewGroupEditorPath(path)) {
    return editorPathsT("review");
  }

  if (path.startsWith(EDITOR_REVIEW_DIFF_PREFIX)) {
    return getReviewDiffTabName(name);
  }

  if (isDiffGroupEditorPath(path)) {
    return getDiffGroupTabLabel(path);
  }

  if (isDiffEditorPath(path)) {
    return getDiffTabName(name);
  }

  return name;
}
