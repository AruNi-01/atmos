import { describe, expect, it } from "bun:test";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { resolveHostAppIconPath } from "./host-branding.ts";

describe("desktop-use host icon", () => {
  it("resolves a real product icns from electron resources or crate assets", () => {
    const p = resolveHostAppIconPath();
    expect(p).toBeTruthy();
    expect(readFileSync(p!).subarray(0, 4).toString()).toBe("icns");
  });

  it("resolves icon.icns from extraRoots before falling back", () => {
    const root = mkdtempSync(join(tmpdir(), "atmos-du-icon-root-"));
    const icns = join(root, "icon.icns");
    writeFileSync(icns, Buffer.concat([Buffer.from("icns"), Buffer.alloc(8, 1)]));
    expect(resolveHostAppIconPath({ extraRoots: [root] })).toBe(icns);
  });
});
