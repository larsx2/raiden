import { expect, test, type Page } from "@playwright/test";

const sent = (page: Page, command: string) =>
  page.evaluate((name) => window.sent.filter((call) => call.command === name), command);

const search = async (page: Page, params: string, query = "invoice") => {
  await page.goto(`/scene.html?fixture=files${params}`);
  await page.waitForLoadState("load");
  await page.locator(".row.selected").waitFor();
  await page.keyboard.type(query);
  await expect(page.locator(".sec").first()).toHaveText("Files");
};

const answer = (page: Page, allowed: boolean) =>
  page.evaluate((yes) => window.answerPrompt?.(yes), allowed);

const folders = (page: Page) => page.locator(".folders .f");
const states = (page: Page) => page.locator(".folders .f .state");

const openScreen = async (page: Page, params = "&access=notasked") => {
  await search(page, params);
  await page.keyboard.press("Meta+Shift+f");
  await expect(page.locator("#chip")).toHaveText("File search");
};

test.describe("the offer in file results", () => {
  test("shows on a file result while a folder is closed, and counts once", async ({ page }) => {
    await search(page, "&access=notasked");
    await expect(page.locator(".row.selected .title")).toHaveText("Invoice-2026-11.pdf");
    await expect(page.locator("#ctx")).toContainText("Some folders aren't set up yet");
    await expect(page.locator("#ctx .why")).toHaveText("Set up");
    await expect(page.locator("#ctx kbd")).toHaveText(["⌘", "⇧", "F"]);
    await page.keyboard.press("ArrowDown");
    await page.keyboard.type(" t");
    await expect(page.locator(".row.selected .title")).toHaveText("Invoice template.pages");
    await expect(page.locator("#ctx")).toContainText("Some folders aren't set up yet");
    expect(await sent(page, "count_file_offer")).toEqual([{ command: "count_file_offer" }]);
  });

  test("shows on results from anywhere, since a closed folder hides its files from Spotlight too", async ({
    page,
  }) => {
    await search(page, "&access=notasked", "agents");
    await expect(page.locator("#ctx")).toContainText("Some folders aren't set up yet");
  });

  test("a search with no match names the folders it can't reach and how to open them", async ({
    page,
  }) => {
    await page.goto("/scene.html?fixture=files&access=notasked");
    await page.waitForLoadState("load");
    await page.locator(".row.selected").waitFor();
    await page.keyboard.type("qqqzzz");
    await expect(page.locator(".none")).toContainText(
      "Files in Desktop, Documents and Downloads can be missing. Press ⌘ ⇧ F to set up file search.",
    );
  });

  test("stays away after three searches, after Not now and with Full Disk Access", async ({
    page,
  }) => {
    for (const params of ["&access=notasked&offered=3", "&access=notnow", "&access=fulldisk"]) {
      await search(page, params);
      await expect(page.locator("#ctx")).toHaveText("Files");
    }
    await page.keyboard.press("Meta+Shift+f");
    await expect(page.locator("#chip")).toBeHidden();
  });

  test("⌘K on a file from a guarded folder lists Set up file search", async ({ page }) => {
    await search(page, "&access=notasked");
    await page.keyboard.press("Meta+k");
    await expect(page.locator(".act", { hasText: "Set up file search" })).toContainText("⌘⇧F");
    await page.keyboard.type("set up");
    await page.keyboard.press("Enter");
    await expect(page.locator("#chip")).toHaveText("File search");
  });
});

test.describe("the File search screen", () => {
  test("⌘⇧F opens it from anywhere, with no file selected", async ({ page }) => {
    await page.goto("/scene.html?fixture=files&access=notasked");
    await page.waitForLoadState("load");
    await page.locator(".row.selected").waitFor();
    await page.keyboard.press("Meta+Shift+f");
    await expect(page.locator("#chip")).toHaveText("File search");
    await expect(page.locator("#q")).not.toBeEditable();
  });

  test("puts the gain first, then the folders, with Allow and Not now", async ({ page }) => {
    await openScreen(page);
    await expect(page.locator(".access .lead")).toHaveText(
      "Find new files the moment they're saved",
    );
    await expect(page.locator(".access .tell").first()).toHaveText(
      "Files in Desktop, Documents and Downloads can be slow to show or missing until you allow Raiden to read their names.",
    );
    await expect(folders(page)).toHaveText([
      "DesktopNot set up",
      "DocumentsNot set up",
      "DownloadsNot set up",
    ]);
    await expect(folders(page).first().locator("img")).toHaveAttribute(
      "src",
      "/scenes/icons/folder-desktop.png",
    );
    await expect(page.locator(".access img.big")).toHaveAttribute(
      "src",
      "/scenes/icons/folder.png",
    );
    await expect(page.locator(".access .tell.next")).toHaveText(
      "macOS then asks once for each folder. Choose Allow each time.",
    );
    await expect(page.locator("#ctx")).toHaveText("You can change this later in Settings");
    await expect(page.locator("#primary")).toHaveText("Allow ↵");
    await expect(page.locator("#notNow")).toHaveText("Not now esc");
    await expect(page.locator("#openActions")).toBeHidden();
  });

  test("Not now goes back to the search and turns the offer off", async ({ page }) => {
    await openScreen(page);
    await page.keyboard.press("Escape");
    await expect(page.locator("#chip")).toBeHidden();
    await expect(page.locator("#q")).toHaveValue("invoice");
    expect(await sent(page, "decline_file_access")).toEqual([{ command: "decline_file_access" }]);
    await expect(page.locator("#ctx")).toHaveText("Files");
  });

  test("Allow asks for each folder in order and shows each answer", async ({ page }) => {
    await openScreen(page);
    await page.keyboard.press("Enter");
    await expect(states(page)).toHaveText(["macOS is asking", "Waiting", "Waiting"]);
    await expect(page.locator(".folders .f.asking")).toHaveText("DesktopmacOS is asking");
    await expect(page.locator("#ctx")).toHaveText("0 of 3 answered");
    await expect(page.locator("#primary")).toBeHidden();
    await expect(page.locator("#notNow")).toHaveText("Stop asking esc");
    await expect(page.locator(".access .tell.next")).toHaveText(
      "Answer the macOS prompt. The next one follows on its own.",
    );
    await answer(page, true);
    await expect(states(page)).toHaveText(["Allowed", "macOS is asking", "Waiting"]);
    await expect(page.locator("#ctx")).toHaveText("1 of 3 answered");
    await answer(page, true);
    await answer(page, false);
    await expect(states(page)).toHaveText([
      "Allowed",
      "Allowed",
      "Declined, turn on in System Settings",
    ]);
    await expect(states(page).last()).toHaveClass(/\bwarn\b/);
    await expect(states(page).first()).toHaveClass(/\bok\b/);
    await expect(page.locator("#primary")).toHaveText("Open System Settings ↵");
    await expect(page.locator("#notNow")).toHaveText("Done esc");
    await page.keyboard.press("Enter");
    await expect
      .poll(() => sent(page, "open_files_and_folders"))
      .toEqual([{ command: "open_files_and_folders" }]);
  });

  test("Esc stops asking after the current prompt and leaves the rest not set up", async ({
    page,
  }) => {
    await openScreen(page);
    await page.keyboard.press("Enter");
    await expect(states(page).first()).toHaveText("macOS is asking");
    await page.keyboard.press("Escape");
    await expect(page.locator("#chip")).toHaveText("File search");
    await expect(page.locator("#ctx")).toHaveText("Stops after this prompt");
    expect(await sent(page, "stop_file_access")).toEqual([{ command: "stop_file_access" }]);
    await answer(page, true);
    await expect(states(page)).toHaveText(["Allowed", "Not set up", "Not set up"]);
    await expect(page.locator("#primary")).toHaveText("Allow ↵");
    await expect(page.locator("#notNow")).toHaveText("Done esc");
    await page.keyboard.press("Escape");
    await expect(page.locator("#chip")).toBeHidden();
    expect(await sent(page, "decline_file_access")).toEqual([]);
  });

  test("folders macOS already allows show as allowed at once, with nothing left to follow", async ({
    page,
  }) => {
    await openScreen(page, "&access=notasked&granted=1");
    await page.keyboard.press("Enter");
    await expect(states(page)).toHaveText(["Allowed", "Allowed", "Allowed"]);
    await expect(page.locator("#primary")).toBeHidden();
    await expect(page.locator("#notNow")).toHaveText("Done esc");
    await expect(page.locator(".access .tell:not(.next):not(.small)")).toHaveCount(0);
    await expect(page.locator(".access .tell.next")).toHaveText(
      "Raiden searches these itself now.",
    );
    await expect(page.locator("#ctx")).toHaveText("You can change this later in Settings");
    const looked = (await sent(page, "file_access")).length;
    await page.waitForTimeout(700);
    expect(await sent(page, "file_access")).toHaveLength(looked);
  });

  test("a look that lands while an answer is being saved keeps the folder as asking", async ({
    page,
  }) => {
    await openScreen(page);
    await page.keyboard.press("Enter");
    await answer(page, true);
    await answer(page, true);
    await expect(states(page)).toHaveText(["Allowed", "Allowed", "macOS is asking"]);
    await page.evaluate(() => window.saveAnswer?.(true));
    const looked = (await sent(page, "file_access")).length;
    await expect.poll(async () => (await sent(page, "file_access")).length).toBeGreaterThan(looked);
    await expect(states(page)).toHaveText(["Allowed", "Allowed", "macOS is asking"]);
    await expect(page.locator("#ctx")).toHaveText("2 of 3 answered");
    await expect(page.locator("#notNow")).toHaveText("Stop asking esc");
    await page.evaluate(() => window.markAnswer?.());
    await expect(states(page)).toHaveText(["Allowed", "Allowed", "Allowed"]);
    await expect(page.locator("#notNow")).toHaveText("Done esc");
    await expect(page.locator("#primary")).toBeHidden();
  });

  test("losing focus to a macOS prompt keeps the screen", async ({ page }) => {
    await openScreen(page);
    await page.keyboard.press("Enter");
    await expect(states(page).first()).toHaveText("macOS is asking");
    await page.evaluate(() => window.dispatchEvent(new Event("blur")));
    await expect(page.locator("#chip")).toHaveText("File search");
    await expect(states(page).first()).toHaveText("macOS is asking");
  });

  test("lists iCloud Drive as a fourth folder where it exists", async ({ page }) => {
    await openScreen(page, "&access=notasked&icloud=1");
    await expect(page.locator(".access .tell").first()).toHaveText(
      "Files in Desktop, Documents, Downloads and iCloud Drive can be slow to show or missing until you allow Raiden to read their names.",
    );
    await expect(folders(page).last()).toHaveText("iCloud DriveNot set up");
    await expect(folders(page).last().locator("img")).toHaveAttribute(
      "src",
      "/scenes/icons/folder-icloud.png",
    );
  });
});

const openSettings = async (page: Page, params: string) => {
  await page.goto(`/scene.html?fixture=apps&commands=1${params}`);
  await page.waitForLoadState("load");
  await page.locator(".row.selected").waitFor();
  await page.keyboard.press("Meta+Comma");
  await expect(page.locator(".set").first()).toBeVisible();
};

const folderRow = (page: Page) => page.locator('.set[data-row="folders"]');

const selectFolders = async (page: Page) => {
  for (let step = 0; step < 5; step++) {
    await page.keyboard.press("ArrowDown");
  }
  await expect(page.locator(".set.selected")).toHaveAttribute("data-row", "folders");
};

test.describe("Settings", () => {
  test("keeps the offer in a File search group, and Allow access opens the screen", async ({
    page,
  }) => {
    await openSettings(page, "&access=notasked");
    await expect(page.locator(".prefs .sec").nth(1)).toHaveText("File search");
    await expect(folderRow(page).locator(".name")).toHaveText("Desktop, Documents and Downloads");
    await expect(folderRow(page).locator(".hint")).toHaveText(
      "Files here can be slow to show or missing until you allow access",
    );
    await expect(folderRow(page).locator(".value")).toHaveText("Not set up");
    await selectFolders(page);
    await expect(page.locator("#primary")).toHaveText("Allow access ↵");
    await page.keyboard.press("Enter");
    await expect(page.locator("#chip")).toHaveText("File search");
    await page.keyboard.press("Escape");
    await expect(page.locator("#chip")).toHaveText("Settings");
  });

  test("says Allowed once every folder is", async ({ page }) => {
    await openSettings(page, "&access=allowed");
    await expect(folderRow(page).locator(".value")).toHaveText("Allowed");
    await expect(folderRow(page).locator(".value .done")).toBeVisible();
    await expect(folderRow(page).locator(".hint")).toHaveText(
      "Raiden searches these itself, so results are instant",
    );
  });

  test("names the folder declined in macOS and opens System Settings for it", async ({ page }) => {
    await openSettings(page, "&access=chosen&folders=allowed,allowed,declined");
    await expect(folderRow(page).locator(".value")).toHaveText("2 of 3");
    await expect(folderRow(page).locator(".hint.warn")).toHaveText(
      "Downloads isn't set up. Turn it on in System Settings",
    );
    await selectFolders(page);
    await expect(page.locator("#primary")).toHaveText("Open System Settings ↵");
    await page.keyboard.press("Enter");
    await expect
      .poll(() => sent(page, "open_files_and_folders"))
      .toEqual([{ command: "open_files_and_folders" }]);
  });
});
