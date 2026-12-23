// Playwright layout guards for the Reelden web pages (front-end rules 1 & 2):
//
//   rule 1  no horizontal overflow: documentElement and the main region must
//           not hold more content than their width, at every tested viewport.
//   rule 2  no layout shift on interaction: opening and closing a dialog must
//           not move the main region (checked across repeated open/close).
//
// Pages render against the backend-free harness in tests/ui/server.mjs (empty,
// stable library). Screenshot baselines are opt-in (UI_SCREENSHOTS=1) to keep
// CI free of cross-platform font-rendering flakiness; see docs/ui-guards.md.

import { test, expect } from "@playwright/test";

const WIDTHS = [360, 768, 1024, 1180, 1440];
const PAGES = ["/", "/pair", "/devices"];
const HEIGHT = 900;

async function settle(page) {
  // The library page polls on an interval, so "networkidle" never fires; wait
  // for the initial render + one paint instead.
  await page.waitForLoadState("load");
  await page.waitForTimeout(250);
}

test.describe("rule 1: no horizontal overflow", () => {
  for (const path of PAGES) {
    for (const width of WIDTHS) {
      test(`${path} @ ${width}`, async ({ page }) => {
        await page.setViewportSize({ width, height: HEIGHT });
        await page.goto(path);
        await settle(page);

        const doc = await page.evaluate(() => ({
          scrollWidth: document.documentElement.scrollWidth,
          clientWidth: document.documentElement.clientWidth,
        }));
        expect(
          doc.scrollWidth,
          `document overflows by ${doc.scrollWidth - doc.clientWidth}px`,
        ).toBeLessThanOrEqual(doc.clientWidth);

        // No individual visible element may be wider than the viewport.
        const widest = await page.evaluate((vw) => {
          let worst = null;
          for (const el of document.querySelectorAll("body *")) {
            const r = el.getBoundingClientRect();
            if (r.width > vw + 1 && r.height > 0) {
              const over = Math.round(r.width - vw);
              if (!worst || over > worst.over) {
                worst = { tag: el.tagName.toLowerCase(), cls: el.className, over };
              }
            }
          }
          return worst;
        }, width);
        expect(widest, widest ? `${widest.tag}.${widest.cls} is ${widest.over}px too wide` : "").toBeNull();
      });
    }
  }
});

test.describe("rule 2: no layout shift when a dialog opens/closes", () => {
  test("/ folder dialog open/close keeps main in place", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: HEIGHT });
    await page.goto("/");
    await settle(page);

    const mainBox = () => page.locator("main").boundingBox();
    const before = await mainBox();

    const sameAsBefore = (box, label) => {
      expect(box.x, `${label}: main x moved`).toBeCloseTo(before.x, 0);
      expect(box.y, `${label}: main y moved`).toBeCloseTo(before.y, 0);
      expect(box.width, `${label}: main width changed`).toBeCloseTo(before.width, 0);
    };

    for (let i = 0; i < 5; i++) {
      // Expanded (open) state must not push main...
      await page.evaluate(() => document.getElementById("folder-dialog")?.showModal());
      await page.waitForTimeout(80);
      sameAsBefore(await mainBox(), `cycle ${i + 1} open`);
      // ...and neither must the closed state (no residual drift).
      await page.evaluate(() => document.getElementById("folder-dialog")?.close());
      await page.waitForTimeout(80);
      sameAsBefore(await mainBox(), `cycle ${i + 1} closed`);
    }
  });
});

// Opt-in visual baseline for the stable empty home shell.
test.describe("rule 4 (opt-in): visual baseline", () => {
  test.skip(!process.env.UI_SCREENSHOTS, "set UI_SCREENSHOTS=1 to run screenshot baselines");
  test("home shell @ 1440", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: HEIGHT });
    await page.goto("/");
    await settle(page);
    await expect(page).toHaveScreenshot("home-1440.png", { maxDiffPixelRatio: 0.01 });
  });
});
