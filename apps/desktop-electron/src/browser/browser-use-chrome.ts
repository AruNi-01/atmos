/**
 * Embedded Browser Use chrome helpers (Desktop Use highlight + cursor).
 * Kept out of the HTTP control plane so guest automation routing stays navigable.
 */

import { probeAtmosCliWithRequirement, runPinnedDesktopUseCli } from "../desktop-use/client.js";

/** Session id shared with Rust browser-use chrome (Desktop Use cursor palette). */
const BROWSER_USE_CHROME_SESSION = "atmos-browser-use";

/**
 * Map guest-local element rect → approximate screen (logical) coords using the
 * host BrowserWindow content origin. Best-effort: webview offset inside the
 * page is not measured (may be slightly off; click path stays CDP/DOM).
 */
export function mapGuestRectToScreen(
  hostContent: { x: number; y: number; width: number; height: number },
  rect: { x: number; y: number; width: number; height: number },
): {
  cursor: { x: number; y: number };
  bounds: { x: number; y: number; width: number; height: number };
} {
  const x = hostContent.x + rect.x;
  const y = hostContent.y + rect.y;
  const width = Math.max(1, rect.width);
  const height = Math.max(1, rect.height);
  return {
    cursor: { x: x + width / 2, y: y + height / 2 },
    bounds: { x, y, width, height },
  };
}

/** The guest action proceeds independently of best-effort local visual feedback. */
export async function showEmbeddedBrowserChrome(opts: {
  status: string;
  cursor: { x: number; y: number };
  bounds: { x: number; y: number; width: number; height: number };
  session?: string;
}): Promise<void> {
  try {
    const cli = await probeAtmosCliWithRequirement();
    if (!cli.meets_requirement) {
      console.warn(`[browser-use] chrome skipped: ${cli.code}`);
      return;
    }
    const { bounds, cursor } = opts;
    const session = opts.session?.trim() || BROWSER_USE_CHROME_SESSION;
    await Promise.all([
      runPinnedDesktopUseCli(
        [
          "drive",
          "highlight",
          "--mode",
          "window",
          "--x",
          String(Math.round(bounds.x)),
          "--y",
          String(Math.round(bounds.y)),
          "--width",
          String(Math.round(bounds.width)),
          "--height",
          String(Math.round(bounds.height)),
          "--status",
          opts.status,
          "--session",
          session,
        ],
        20_000,
        cli,
      ),
      runPinnedDesktopUseCli(
        [
          "drive",
          "move",
          "--x",
          String(Math.round(cursor.x)),
          "--y",
          String(Math.round(cursor.y)),
          "--coord-space",
          "points",
          "--session",
          session,
        ],
        20_000,
        cli,
      ),
    ]);
  } catch (error) {
    console.warn("[browser-use] chrome failed", error);
  }
}
