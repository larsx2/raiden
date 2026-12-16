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
  await expect.poll(() => sent(page, "start_upgrade")).toHaveLength(1);
  await expect(page.locator(".up-step.now")).toHaveText(/Downloading/);
  await expect(page.locator(".up-bar i")).toHaveAttribute("style", /width: 35%/);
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
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "check_upgrade")).toHaveLength(1);
});
