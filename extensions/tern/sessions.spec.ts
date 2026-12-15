import { expect, test, type Page } from "@playwright/test";
import { SCENE_TIME } from "../harness";

const sent = (page: Page, command: string) =>
  page.evaluate((name) => window.sent.filter((call) => call.command === name), command);

const openSessions = async (page: Page, params = "") => {
  await page.clock.setFixedTime(new Date(SCENE_TIME));
  await page.goto(`/scene.html?fixture=tern${params}`);
  await page.waitForLoadState("load");
  await expect(page.locator("#chip")).toHaveText("Sessions");
};

const rows = (page: Page) => page.locator(".tn-row .tn-name");
const HARBOR = { id: "111", window: "2" };

test("typing finds Sessions under Tern, and Enter opens it", async ({ page }) => {
  await page.clock.setFixedTime(new Date(SCENE_TIME));
  await page.goto("/scene.html?fixture=apps&commands=1");
  await page.waitForLoadState("load");
  await page.locator(".row.selected").waitFor();
  await page.keyboard.type("sessi");
  await expect(page.locator(".row.selected .title")).toHaveText("Sessions");
  await expect(page.locator(".row.selected .sub")).toHaveText("Tern");
  await expect(page.locator(".row.selected .ico.tern")).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(page.locator("#chip")).toHaveText("Sessions");
  await expect(page.locator("#chip .ico.tern")).toBeVisible();
  await expect(page.locator("#q")).toHaveAttribute("placeholder", "Search sessions");
  expect(await sent(page, "plugin:tern|view")).toEqual([
    { command: "plugin:tern|view", args: { query: "sessi", row: 0 } },
  ]);
  await page.keyboard.press("Escape");
  await expect(page.locator("#chip")).toBeHidden();
  await expect(page.locator("#q")).toHaveValue("sessi");
});

test("lists each tab under its Tern session, with the chosen tab's last screen", async ({
  page,
}) => {
  await openSessions(page);
  await expect(page.locator(".tn-sec > span:first-child")).toHaveText([
    "harbor",
    "ledger",
    "beacon.site",
  ]);
  await expect(page.locator(".tn-sec .tn-on")).toHaveText(["on screen"]);
  await expect(rows(page)).toHaveText([
    "Explain the tide tables",
    "LAMP: Lighthouse rollout plan",
    "harbor",
    "Reconcile the March invoices",
    "notes.md",
    "Polish the beacon landing page",
  ]);
  await expect(page.locator(".tn-row .tn-mark")).toHaveText(["", "", "$", "", "n", "◇"]);
  await expect(page.locator(".tn-row .tn-mark.brand svg")).toHaveCount(1);
  await expect(page.locator(".tn-row .tn-mark.image img")).toHaveCount(2);
  await expect(page.locator(".tn-row .tn-extra")).toHaveText(["lighthouse", "Notes"]);
  await expect(page.locator(".tn-row.selected .tn-name")).toHaveText("Explain the tide tables");
  await expect(page.locator(".tn-title")).toHaveText("Explain the tide tables");
  await expect(page.locator(".tn-meta")).toHaveText([
    "Claude Code in ~/Code/harbor",
    "Tab 1 of the harbor session",
  ]);
  await expect(page.locator(".tn-screen div").last()).toHaveText("✻ Done in 41s");
  await expect(page.locator("#primary")).toContainText("Go to Tab");
});

test("the arrows stop at the first and last tab, and the screen follows", async ({ page }) => {
  await openSessions(page);
  await page.keyboard.press("ArrowUp");
  await expect(page.locator(".tn-row").first()).toHaveClass(/selected/);
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(".tn-meta").first()).toHaveText(
    "omp in ~/Code/harbor/.worktrees/lighthouse",
  );
  await expect(page.locator(".tn-screen div").first()).toHaveText(
    "Rollout plan written: three steps, one per pier.",
  );
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(".tn-meta").first()).toHaveText("A shell in ~/Code/harbor");
  for (const _ of Array.from({ length: 10 })) {
    await page.keyboard.press("ArrowDown");
  }
  await expect(page.locator(".tn-row").last()).toHaveClass(/selected/);
  await expect(page.locator(".tn-meta").first()).toHaveText("OpenCode in ~/Code/beacon.site");
  await expect(page.locator(".tn-screen div")).toHaveCount(0);
});

test("typing narrows the tabs, and Esc clears it", async ({ page }) => {
  await openSessions(page);
  await page.keyboard.type("ledger nvim");
  await expect(rows(page)).toHaveText(["notes.md"]);
  await expect(page.locator(".tn-sec > span:first-child")).toHaveText(["ledger"]);
  await page.keyboard.type("x");
  await expect(page.locator(".tn-full .none")).toHaveText(
    "No session matches “ledger nvimx”.Press Esc to clear the search.",
  );
  await expect(page.locator("#primary")).toBeHidden();
  await page.keyboard.press("Escape");
  await expect(rows(page)).toHaveCount(6);
});

test("Enter goes to the tab in Tern", async ({ page }) => {
  await openSessions(page);
  await page.keyboard.press("Enter");
  await expect
    .poll(() => sent(page, "plugin:tern|focus"))
    .toEqual([{ command: "plugin:tern|focus", args: HARBOR }]);
});

test("clicking a tab goes to it", async ({ page }) => {
  await openSessions(page);
  await rows(page).nth(3).click();
  await expect
    .poll(() => sent(page, "plugin:tern|focus"))
    .toEqual([{ command: "plugin:tern|focus", args: { id: "211", window: "2" } }]);
});

test("the actions open a tab beside it, copy its folder and show it in Finder", async ({
  page,
}) => {
  await openSessions(page);
  await page.keyboard.press("Meta+k");
  await expect(page.locator("#actions .head")).toHaveText("Explain the tide tables");
  await expect(page.locator("#actions .act-t")).toHaveText([
    "Go to Tab",
    "New Tab in harbor",
    "Copy Path",
    "Show in Finder",
    "Expand Window",
  ]);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Meta+Shift+c");
  await expect(page.locator("#ctx")).toHaveText("Copied the path");
  expect(await sent(page, "copy_text")).toEqual([
    { command: "copy_text", args: { text: "/Users/robin/Code/harbor" } },
  ]);
  await page.keyboard.press("Meta+n");
  await expect
    .poll(() => sent(page, "plugin:tern|open_tab"))
    .toEqual([{ command: "plugin:tern|open_tab", args: HARBOR }]);
  await page.keyboard.press("Meta+Enter");
  await expect
    .poll(() => sent(page, "plugin:tern|reveal"))
    .toEqual([{ command: "plugin:tern|reveal", args: HARBOR }]);
});

test("when Tern is closed, Enter opens it", async ({ page }) => {
  await openSessions(page, "&tern=closed");
  await expect(page.locator(".tn-et")).toHaveText("Tern is closed");
  await expect(page.locator("#primary")).toContainText("Open Tern");
  await page.keyboard.press("Enter");
  await expect
    .poll(() => sent(page, "plugin:tern|launch"))
    .toEqual([{ command: "plugin:tern|launch" }]);
  expect(await sent(page, "plugin:tern|screen")).toEqual([]);
});

test("says so when Tern is not installed or has no tabs", async ({ page }) => {
  await openSessions(page, "&tern=missing");
  await expect(page.locator(".tn-et")).toHaveText("Tern is not installed");
  await expect(page.locator("#primary")).toBeHidden();
  await openSessions(page, "&tabs=none");
  await expect(page.locator(".tn-full .none")).toHaveText("No tabs are open in Tern.");
});

test("says why when Tern cannot be read", async ({ page }) => {
  await openSessions(page, "&readfails=1");
  await expect(page.locator(".tn-full .none")).toHaveText("Raiden could not reach Tern.");
});
