import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  POLL_MS,
  createUpgrade,
  headline,
  pinFirst,
  released,
  stepState,
  subline,
  type UpgradeView,
} from "./upgrading";

const DAY = 86_400_000;
const NOW = Date.parse("2027-01-06T12:00:00Z");

const viewOf = (extra: Partial<UpgradeView> = {}): UpgradeView => ({
  refreshing: false,
  phase: "available",
  app: "/Applications/Raiden.app",
  current: "0.3.0",
  latest: "0.4.0",
  published: "2027-01-04T10:00:00Z",
  notes: [{ kind: "new", text: "Lanterns light the harbor" }],
  step: 0,
  percent: 0,
  problem: null,
  ...extra,
});

const settle = async () => {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve();
  }
};

describe("what the screen says", () => {
  it("names the new version while there is one, else the running one", () => {
    expect(headline(viewOf())).toBe("Raiden 0.4.0");
    expect(headline(viewOf({ phase: "latest" }))).toBe("Raiden 0.3.0");
    expect(headline(viewOf({ phase: "built", latest: null }))).toBe("Raiden 0.3.0");
  });

  it("says when the version came out", () => {
    expect(released("2027-01-06T08:00:00Z", NOW)).toBe("Released today.");
    expect(released(new Date(NOW - DAY).toISOString(), NOW)).toBe("Released yesterday.");
    expect(released("2027-01-04T10:00:00Z", NOW)).toBe("Released 2 days ago.");
    expect(released("", NOW)).toBe("");
    expect(subline(viewOf(), NOW)).toBe("You have 0.3.0. Released 2 days ago.");
  });

  it("explains why a copy can't upgrade, and what went wrong", () => {
    const built = viewOf({ phase: "built", problem: "Move Raiden to Applications first." });
    expect(subline(built, NOW)).toBe("Move Raiden to Applications first.");
    expect(subline(viewOf({ phase: "latest" }), NOW)).toBe("This is the newest version.");
    expect(subline(viewOf({ phase: "latest", problem: "No GitHub." }), NOW)).toBe("No GitHub.");
    expect(subline(viewOf({ phase: "failed" }), NOW)).toBe("Nothing was changed.");
    expect(subline(viewOf({ phase: "failed", step: 4 }), NOW)).toBe("The new version is in place.");
  });

  it("marks steps done, under way, waiting or where it stopped", () => {
    const working = viewOf({ phase: "working", step: 2 });
    expect([0, 1, 2, 3].map((at) => stepState(working, at))).toEqual([
      "done",
      "done",
      "now",
      "waiting",
    ]);
    const failed = viewOf({ phase: "failed", step: 1 });
    expect([0, 1, 2].map((at) => stepState(failed, at))).toEqual(["done", "bad", "waiting"]);
  });
});

describe("the suggestions", () => {
  it("puts a waiting upgrade first, once", () => {
    expect(Array.from(pinFirst(Uint32Array.from([4, 9, 2]), 9))).toEqual([9, 4, 2]);
    expect(Array.from(pinFirst(Uint32Array.from([4, 2]), 9))).toEqual([9, 4, 2]);
    expect(Array.from(pinFirst(Uint32Array.from([4, 2]), -1))).toEqual([4, 2]);
  });
});

describe("the screen", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("doesn't start polling if the screen closed during the first check", async () => {
    const call = vi.fn(async () => viewOf());
    const upgrade = createRoot(() => createUpgrade(call as never));
    const opening = upgrade.show();
    upgrade.hide();
    await opening;
    await vi.advanceTimersByTimeAsync(POLL_MS * 4);
    expect(call).toHaveBeenCalledTimes(1);
    expect(upgrade.view()).toBeNull();
  });

  it("blocks installation during a refresh and restores the same offer afterward", async () => {
    const call = vi
      .fn()
      .mockResolvedValueOnce(viewOf())
      .mockResolvedValueOnce(viewOf({ refreshing: true }))
      .mockResolvedValue(viewOf());
    const upgrade = createRoot(() => createUpgrade(call));
    await upgrade.show();
    const install = upgrade.primary();
    upgrade.secondary()?.run();
    await settle();
    install?.run();
    expect(upgrade.primary()).toBeUndefined();
    expect(upgrade.secondary()).toBeUndefined();
    expect(call).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(POLL_MS);
    expect(upgrade.primary()?.title).toBe("Upgrade and Restart");
    expect(upgrade.starting()).toBe("");
    upgrade.hide();
  });

  it("keeps newer progress when an earlier poll returns last", async () => {
    const poll = Promise.withResolvers<UpgradeView>();
    const call = vi
      .fn()
      .mockResolvedValueOnce(viewOf())
      .mockReturnValueOnce(poll.promise)
      .mockResolvedValue(viewOf({ phase: "working", step: 2 }));
    const upgrade = createRoot(() => createUpgrade(call));
    await upgrade.show();
    await vi.advanceTimersByTimeAsync(POLL_MS * 2);
    poll.resolve(viewOf());
    await settle();
    expect(upgrade.view()?.step).toBe(2);
    expect(upgrade.primary()).toBeUndefined();
    upgrade.hide();
  });

  it("discards old checks, menu actions and start errors after reopening", async () => {
    const check = Promise.withResolvers<UpgradeView>();
    const start = Promise.withResolvers<void>();
    const call = vi
      .fn()
      .mockResolvedValueOnce(viewOf())
      .mockReturnValueOnce(check.promise)
      .mockReturnValueOnce(start.promise)
      .mockResolvedValue(viewOf({ latest: "0.5.0" }));
    const upgrade = createRoot(() => createUpgrade(call));
    await upgrade.show();
    const old = upgrade.primary();
    upgrade.secondary()?.run();
    upgrade.primary()?.run();
    upgrade.hide();
    const reopening = upgrade.show();
    expect(upgrade.primary()).toBeUndefined();
    await reopening;
    check.resolve(viewOf());
    start.reject("Couldn't start.");
    await settle();
    old?.run();
    expect(call).toHaveBeenCalledTimes(4);
    expect(upgrade.view()?.latest).toBe("0.5.0");
    expect(upgrade.starting()).toBe("");
    upgrade.hide();
  });

  it("doesn't install a different offer from an open menu", async () => {
    const call = vi
      .fn()
      .mockResolvedValueOnce(viewOf())
      .mockResolvedValue(viewOf({ latest: "0.5.0" }));
    const upgrade = createRoot(() => createUpgrade(call));
    await upgrade.show();
    const action = upgrade.primary();
    await vi.advanceTimersByTimeAsync(POLL_MS);
    action?.run();
    expect(call).toHaveBeenCalledTimes(2);
    upgrade.primary()?.run();
    expect(call).toHaveBeenCalledTimes(2);
    upgrade.primary()?.run();
    expect(call).toHaveBeenCalledWith("start_upgrade", { version: "0.5.0" });
    upgrade.hide();
  });

  it("offers to upgrade, then follows the upgrade as it runs", async () => {
    const calls: string[] = [];
    let answer = viewOf();
    const upgrade = createRoot(() =>
      createUpgrade((async (command: string) => {
        calls.push(command);
        if (command === "start_upgrade") {
          answer = viewOf({ phase: "working", step: 0, percent: 40 });
          return null;
        }
        return answer;
      }) as never),
    );
    await upgrade.show();
    expect(upgrade.primary()?.title).toBe("Upgrade and Restart");
    upgrade.primary()?.run();
    await settle();
    expect(calls).toContain("start_upgrade");
    expect(upgrade.view()?.phase).toBe("working");
    expect(upgrade.primary()).toBeUndefined();
    answer = viewOf({ phase: "working", step: 3, percent: 100 });
    vi.advanceTimersByTime(POLL_MS);
    await settle();
    expect(upgrade.view()?.step).toBe(3);
    upgrade.hide();
    const asked = calls.length;
    vi.advanceTimersByTime(POLL_MS * 4);
    await settle();
    expect(calls.length).toBe(asked);
  });

  it("offers to try again, to look again, or nothing for a copy built here", async () => {
    let answer = viewOf({ phase: "failed", step: 1, problem: "It doesn't match." });
    const calls: string[] = [];
    const upgrade = createRoot(() =>
      createUpgrade((async (command: string) => {
        calls.push(command);
        return answer;
      }) as never),
    );
    await upgrade.show();
    expect(upgrade.primary()?.title).toBe("Try Again");
    answer = viewOf({ phase: "failed", step: 4, problem: "Open it from there." });
    vi.advanceTimersByTime(POLL_MS);
    await settle();
    expect(upgrade.primary()).toBeUndefined();
    expect(upgrade.secondary()).toBeUndefined();
    answer = viewOf({ phase: "latest" });
    vi.advanceTimersByTime(POLL_MS);
    await settle();
    expect(upgrade.primary()?.title).toBe("Check Again");
    upgrade.primary()?.run();
    await settle();
    expect(calls).toContain("check_upgrade");
    answer = viewOf({ phase: "built", latest: null, problem: "Built here." });
    vi.advanceTimersByTime(POLL_MS);
    await settle();
    expect(upgrade.primary()).toBeUndefined();
    upgrade.hide();
  });

  it("says why an upgrade could not start", async () => {
    const upgrade = createRoot(() =>
      createUpgrade((async (command: string) => {
        if (command === "start_upgrade") {
          throw "There's no newer version to install.";
        }
        return viewOf();
      }) as never),
    );
    await upgrade.show();
    upgrade.primary()?.run();
    await settle();
    expect(upgrade.starting()).toBe("There's no newer version to install.");
    upgrade.hide();
  });
});
