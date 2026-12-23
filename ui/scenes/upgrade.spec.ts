import { expect, test, type Page } from "@playwright/test";

const sent = (page: Page, command: string) =>
  page.evaluate((name) => window.sent.filter((call) => call.command === name), command);

const open = async (page: Page, state: string) => {
  await page.goto(`/scene.html?fixture=apps&upgrade=${state}`);
  await page.waitForLoadState("load");
  await page.locator(".row.selected").waitFor();
};

test("a new version sits first in Suggestions and opens its screen", async ({ page }) => {
  await open(page, "available");
  const first = page.locator(".row").first();
  await expect(first).toHaveClass(/selected/);
  await expect(first).toContainText("Upgrade Raiden0.3.0 to 0.4.0New version");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-title")).toHaveText("Raiden 0.4.0");
  await expect(page.locator(".up-sub")).toHaveText("You have 0.3.0. Released 2 days ago.");
  await expect(page.locator(".up-notes li")).toHaveText([
    "NewLanterns light the harbor at dusk",
    "NewTide tables open from the search field",
    "FixedThe ferry list keeps its place after a refresh",
  ]);
  await expect(page.locator("footer")).toContainText("Upgrade and Restart");
  await page.keyboard.press("Enter");
  await expect
    .poll(() => sent(page, "start_upgrade"))
    .toEqual([{ command: "start_upgrade", args: { version: "0.4.0" } }]);
  await expect(page.locator(".up-step.now")).toHaveText(/Downloading/);
  await expect(page.locator(".up-bar i")).toHaveAttribute("style", /width: 35%/);
});

test("a first offer discovered on the open screen requires review", async ({ page }) => {
  await open(page, "latest");
  await page.keyboard.type("upgrade");
  await page.keyboard.press("Enter");
  await expect(page.locator("footer")).toContainText("Check Again");
  await page.evaluate(() => window.emitUpgrade?.("0.4.0"));
  await expect(page.locator("footer")).toContainText("Review Raiden 0.4.0");
  await page.keyboard.press("Enter");
  await expect(page.locator("footer")).toContainText("Upgrade and Restart");
  expect(await sent(page, "start_upgrade")).toHaveLength(0);
});

test("a changed offer requires reviewing the new release before installing", async ({ page }) => {
  await open(page, "available");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-title")).toHaveText("Raiden 0.4.0");
  await page.evaluate(() => window.emitUpgrade?.("0.5.0"));
  await expect(page.locator("footer")).toContainText("Review Raiden 0.5.0");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-notes")).toBeVisible();
  expect(await sent(page, "start_upgrade")).toHaveLength(0);
  await page.keyboard.press("Enter");
  await expect
    .poll(() => sent(page, "start_upgrade"))
    .toEqual([{ command: "start_upgrade", args: { version: "0.5.0" } }]);
});

test("Check Again keeps the offer and explains a failed refresh", async ({ page }) => {
  await open(page, "available&offline=1");
  await page.keyboard.press("Enter");
  await expect(page.locator("footer")).toContainText("Upgrade and Restart");
  await page.keyboard.press("Meta+k");
  await expect(page.getByText("Check Again", { exact: true })).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-fail")).toHaveText("Couldn't reach GitHub.");
  await expect(page.locator(".up-title")).toHaveText("Raiden 0.4.0");
  await expect(page.locator("footer")).toContainText("Upgrade and Restart");
  expect(await sent(page, "start_upgrade")).toHaveLength(0);
});

test("discovery updates the next opening without moving a selection", async ({ page }) => {
  await open(page, "latest");
  const selected = page.locator(".row.selected");
  await page.keyboard.press("ArrowDown");
  const title = selected.locator(".title");
  const picked = await title.innerText();
  await page.evaluate(() => window.emitUpgrade?.("0.4.0"));
  await expect(title).toHaveText(picked);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  const first = page.locator(".row").first();
  await expect(first).toContainText("Upgrade Raiden0.3.0 to 0.4.0New version");
  await expect(page.locator(".row").filter({ hasText: "Upgrade Raiden" })).toHaveCount(1);
  await expect(title).toHaveText(picked);

  await page.keyboard.type("upgrade");
  await page.evaluate(() => window.emitUpgrade?.(null));
  await expect(page.locator("input").first()).toHaveValue("upgrade");
  await expect(selected).toContainText("Upgrade RaidenRaiden");
  await expect(selected).not.toContainText("New version");
  await page.keyboard.press("Escape");
  await expect(first).not.toContainText("Upgrade Raiden");
});

test("an availability change beats an older listing still in flight", async ({ page }) => {
  await page.goto("/scene.html?fixture=apps&upgrade=available&appswait=1");
  await page.waitForFunction(() => !!window.finishApps);
  await page.evaluate(() => {
    window.emitUpgrade?.("0.5.0");
    window.finishApps?.();
  });
  await expect(page.locator(".row.selected")).toContainText("0.3.0 to 0.5.0New version");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-title")).toHaveText("Raiden 0.5.0");
});

test("a stopped upgrade says why, marks the step and offers to try again", async ({ page }) => {
  await open(page, "failed&step=1");
  await page.keyboard.type("upgrade");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-step.done")).toHaveText(["Downloading"]);
  await expect(page.locator(".up-step.bad")).toHaveText(
    "Checking the download matches the release",
  );
  await expect(page.locator(".up-fail")).toContainText("Raiden didn't install the new version.");
  await expect(page.locator("footer")).toContainText("Try Again");
  await page.keyboard.press("Meta+k");
  await expect(page.getByText("Check Again", { exact: true })).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "check_upgrade")).toHaveLength(1);
  expect(await sent(page, "start_upgrade")).toHaveLength(0);
  await expect(page.locator("footer")).toContainText("Try Again");
  await page.keyboard.press("Enter");
  await expect
    .poll(() => sent(page, "start_upgrade"))
    .toEqual([{ command: "start_upgrade", args: { version: "0.4.0" } }]);
});

test("a copy built here explains it can't upgrade and offers nothing", async ({ page }) => {
  await open(page, "built");
  await page.keyboard.type("upgrade");
  await expect(page.locator(".row.selected")).toContainText("Upgrade RaidenRaiden");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-title")).toHaveText("Raiden 0.3.0");
  await expect(page.locator(".up-sub")).toContainText("built on this Mac");
  await expect(page.locator("footer")).not.toContainText("Upgrade and Restart");
});

test("an up-to-date copy offers to look again", async ({ page }) => {
  await open(page, "latest");
  await page.keyboard.type("upgrade");
  await page.keyboard.press("Enter");
  await expect(page.locator(".up-sub")).toHaveText("This is the newest version.");
  await expect.poll(async () => (await sent(page, "upgrade_view")).length).toBeGreaterThan(1);
  expect(await sent(page, "check_upgrade")).toHaveLength(0);
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "check_upgrade")).toHaveLength(1);
});
