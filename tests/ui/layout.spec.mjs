// Playwright layout guards for the Reelden web pages (front-end rules 1 & 2):
//
//   rule 1  no horizontal overflow: the document and every visible element must
//           not be wider than the viewport, at every tested width, across the
//           populated / loading / error states.
//   rule 2  no layout shift on interaction: opening/closing a dialog must not
//           move the header or the main region (checked while open and closed).
//
// Pages render against the backend-free harness (tests/ui/server.mjs) with the
// stress fixtures in tests/ui/fixtures.mjs (long titles/URLs/folders). Loading
// and error states are forced per-test with page.route. Screenshot baselines
// are opt-in (UI_SCREENSHOTS=1) to avoid cross-platform font flakiness.

import { test, expect } from "@playwright/test";

const WIDTHS = [360, 768, 1024, 1180, 1440];
const PAGES = ["/", "/watch", "/pair", "/devices"];
const HEIGHT = 900;

// Fail a test if the page throws an uncaught error (a real JS/layout break).
test.beforeEach(({ page }) => {
  page.on("pageerror", (err) => {
    throw err;
  });
});

// Navigate and wait for a settled layout without arbitrary sleeps: DOM parsed,
// web fonts ready, and (when data is expected) the first row rendered.
async function gotoSettled(page, path, { expectContent = false } = {}) {
  await page.goto(path, { waitUntil: "domcontentloaded" });
  await page.evaluate(() => document.fonts.ready);
  await expect(page.locator("main")).toBeVisible();
  if (expectContent) {
    await expect(page.locator("#jobs .job, .poster, #transfers .job").first()).toBeVisible();
  }
}

// Assert no horizontal overflow of the document or any visible element.
async function expectNoOverflow(page, width) {
  const doc = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    clientWidth: document.documentElement.clientWidth,
  }));
  expect(
    doc.scrollWidth,
    `document overflows by ${doc.scrollWidth - doc.clientWidth}px`,
  ).toBeLessThanOrEqual(doc.clientWidth);

  const widest = await page.evaluate((vw) => {
    let worst = null;
    for (const el of document.querySelectorAll("body *")) {
      const r = el.getBoundingClientRect();
      if (r.width > vw + 1 && r.height > 0) {
        const over = Math.round(r.width - vw);
        if (!worst || over > worst.over) worst = { tag: el.tagName.toLowerCase(), cls: String(el.className), over };
      }
    }
    return worst;
  }, width);
  expect(widest, widest ? `${widest.tag}.${widest.cls} is ${widest.over}px too wide` : "").toBeNull();
}

test.describe("rule 1: no horizontal overflow (populated)", () => {
  for (const path of PAGES) {
    for (const width of WIDTHS) {
      test(`${path} @ ${width}`, async ({ page }) => {
        await page.setViewportSize({ width, height: HEIGHT });
        await gotoSettled(page, path, { expectContent: path === "/" });
        await expectNoOverflow(page, width);
      });
    }
  }
});

test.describe("rule 1: no horizontal overflow (loading & error states)", () => {
  test("/ loading state @ 360", async ({ page }) => {
    // Hold /api/jobs open so the page stays in its initial/loading shell.
    await page.route("**/api/jobs", async (route) => {
      await new Promise((r) => setTimeout(r, 30_000));
      await route.fulfill({ status: 200, contentType: "application/json", body: "{}" }).catch(() => {});
    });
    await page.setViewportSize({ width: 360, height: HEIGHT });
    await gotoSettled(page, "/");
    await expectNoOverflow(page, 360);
    await page.unroute("**/api/jobs");
  });

  test("/ error state @ 360", async ({ page }) => {
    await page.route("**/api/jobs", (route) =>
      route.fulfill({ status: 503, contentType: "application/json", body: "{}" }),
    );
    await page.setViewportSize({ width: 360, height: HEIGHT });
    await gotoSettled(page, "/");
    await expectNoOverflow(page, 360);
  });
});

test.describe("rule 2: no layout shift when a dialog opens/closes", () => {
  test("/ folder dialog keeps header and main in place", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: HEIGHT });
    await gotoSettled(page, "/", { expectContent: true });

    // Reelden's web layout is a sticky header + centred main (no persistent
    // sidebar), so both are measured; a dialog is an overlay and must move
    // neither.
    const boxes = async () => ({
      header: await page.locator("header").boundingBox(),
      main: await page.locator("main").boundingBox(),
    });
    const before = await boxes();
    const same = (now, label) => {
      for (const part of ["header", "main"]) {
        expect(now[part].x, `${label}: ${part} x moved`).toBeCloseTo(before[part].x, 0);
        expect(now[part].y, `${label}: ${part} y moved`).toBeCloseTo(before[part].y, 0);
        expect(now[part].width, `${label}: ${part} width changed`).toBeCloseTo(before[part].width, 0);
      }
    };

    const dialog = page.locator("#folder-dialog");
    for (let i = 0; i < 5; i++) {
      await page.evaluate(() => document.getElementById("folder-dialog")?.showModal());
      await expect(dialog).toBeVisible();
      same(await boxes(), `cycle ${i + 1} open`);
      await page.evaluate(() => document.getElementById("folder-dialog")?.close());
      await expect(dialog).toBeHidden();
      same(await boxes(), `cycle ${i + 1} closed`);
    }
  });
});

// Opt-in visual baseline for the stable home shell.
test.describe("rule 4 (opt-in): visual baseline", () => {
  test.skip(!process.env.UI_SCREENSHOTS, "set UI_SCREENSHOTS=1 to run screenshot baselines");
  test("home shell @ 1440", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: HEIGHT });
    await gotoSettled(page, "/", { expectContent: true });
    await expect(page).toHaveScreenshot("home-1440.png", { maxDiffPixelRatio: 0.01 });
  });
});
