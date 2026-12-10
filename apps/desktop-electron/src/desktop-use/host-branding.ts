/** Resolve packaged Desktop Use assets. The CLI seals the installed host bundle. */
import {
  copyFileSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** Product icns for the host app (same plate as Atmos.app). */
export function resolveHostAppIconPath(opts?: { extraRoots?: string[] }): string | null {
  const here = dirname(fileURLToPath(import.meta.url));
  const resourcesPath = typeof process.resourcesPath === "string" ? process.resourcesPath : "";
  const roots = [
    ...(opts?.extraRoots ?? []),
    ...(resourcesPath ? [join(resourcesPath, "icons"), resourcesPath] : []),
    join(here, "resources", "icons"),
    join(here, "..", "resources", "icons"),
    join(here, "..", "..", "resources", "icons"),
    join(here, "..", "..", "..", "resources", "icons"),
    join(here, "..", "..", "..", "..", "crates", "desktop-use", "assets"),
    join(here, "..", "..", "..", "crates", "desktop-use", "assets"),
  ];
  for (const root of roots) {
    if (!root) continue;
    for (const name of ["icon.icns", "host-app-icon.icns"]) {
      const p = join(root, name);
      if (existsSync(p)) return p;
    }
  }
  return null;
}

export function injectRestartMarker(dest: string): string {
  return dest + ".restart-pending";
}

/** Keep mapped code intact and remember the replacement across Desktop restarts. */
export function replaceInjectIfChanged(src: string, dest: string): boolean {
  if (existsSync(dest) && readFileSync(src).equals(readFileSync(dest))) return false;
  const staging = mkdtempSync(join(dirname(dest), ".appshot-"));
  try {
    const next = join(staging, "inject.dylib");
    copyFileSync(src, next);
    writeFileSync(injectRestartMarker(dest), "");
    renameSync(next, dest);
    return true;
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}
