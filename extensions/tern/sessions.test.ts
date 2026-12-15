import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "./sessions.fixture.json";
import {
  REFRESH_MS,
  createSessions,
  extraOf,
  keptSelection,
  linesOf,
  markOf,
  matches,
  programOf,
  titleOf,
  type Group,
  type TerminalView,
  type State,
} from "./sessions";

const GROUPS = fixture.groups as Group[];
const [harbor, ledger, beacon] = GROUPS as [Group, Group, Group];
const lineOf = (group: Group, at: number) => ({
  group,
  tab: group.tabs[at]!,
  terminal: "tern" as const,
});
type SessionsView = { state: State; groups: Group[] };
const asViews = (view: SessionsView): TerminalView[] => [
  { terminal: "tern", ...view, problem: null },
];
const asView = (groups: Group[]) => asViews({ state: "open", groups });

describe("what a line shows", () => {
  it("uses the tab's title, else the folder for a shell and the program for anything else", () => {
    expect(titleOf(harbor.tabs[0]!)).toBe("Explain the tide tables");
    expect(titleOf(harbor.tabs[2]!)).toBe("harbor");
    expect(titleOf({ ...ledger.tabs[1]!, title: "" })).toBe("nvim");
    expect(titleOf({ ...harbor.tabs[0]!, title: "" })).toBe("Claude Code");
  });

  it("names the program and marks it", () => {
    expect(programOf(harbor.tabs[0]!)).toBe("Claude Code");
    expect(programOf(ledger.tabs[1]!)).toBe("nvim");
    expect(markOf(harbor.tabs[1]!)).toBe("π");
    expect(markOf(ledger.tabs[1]!)).toBe("n");
    expect(markOf({ ...ledger.tabs[1]!, program: "" })).toBe("?");
  });

  it("adds the worktree, or a folder the session's name does not already say", () => {
    expect(extraOf(harbor.tabs[1]!, harbor)).toBe("lighthouse");
    expect(extraOf(harbor.tabs[0]!, harbor)).toBe("");
    expect(extraOf(ledger.tabs[1]!, ledger)).toBe("Notes");
    expect(extraOf(beacon.tabs[0]!, beacon)).toBe("");
    expect(extraOf({ ...beacon.tabs[0]!, shown: "~" }, beacon)).toBe("");
  });
});

describe("searching", () => {
  it("matches every word against the session, title, folder and program", () => {
    expect(matches(lineOf(harbor, 1), "lighthouse plan")).toBe(true);
    expect(matches(lineOf(harbor, 1), "lighthouse invoices")).toBe(false);
    expect(matches(lineOf(ledger, 0), "codex")).toBe(true);
    expect(matches(lineOf(ledger, 1), "NOTES nvim")).toBe(true);
    expect(matches(lineOf(beacon, 0), "beacon.site")).toBe(true);
    expect(matches(lineOf(beacon, 0), "  ")).toBe(true);
    expect(matches(lineOf(beacon, 0), "/Users/robin/Code/beacon")).toBe(true);
  });

  it("keeps the sessions' order and their tabs' order", () => {
    expect(linesOf(asView(GROUPS), "").map((line) => line.tab.id)).toEqual([
      "111",
      "112",
      "113",
      "211",
      "212",
      "311",
    ]);
    expect(linesOf(asView(GROUPS), "harbor").map((line) => line.tab.id)).toEqual([
      "111",
      "112",
      "113",
    ]);
  });

  it("keeps the same tab selected when the list changes, else the same place", () => {
    const all = linesOf(asView(GROUPS), "");
    const fewer = all.filter((line) => line.tab.id !== "111");
    expect(keptSelection(all[2], 2, fewer)).toBe(1);
    expect(keptSelection(all[0], 5, fewer)).toBe(4);
    expect(keptSelection(undefined, 9, fewer)).toBe(4);
    expect(keptSelection(all[0], 0, [])).toBe(0);
  });
});

type Sent = { command: string; args?: Record<string, unknown> };

function harness(state: State = "open", groups: Group[] = GROUPS) {
  const sent: Sent[] = [];
  const copied: string[] = [];
  const screens: Record<string, (lines: string[]) => void> = {};
  let view: SessionsView = { state, groups };
  const call = vi.fn(async (command: string, args?: Record<string, unknown>) => {
    sent.push(args === undefined ? { command } : { command, args });
    if (command === "view") {
      return asViews(view);
    }
    if (command === "screen") {
      return new Promise<string[]>((resolve) => {
        screens[String(args?.["id"])] = resolve;
      });
    }
    return null;
  });
  const copyText = vi.fn(async (text: string) => {
    copied.push(text);
  });
  let dispose = () => {};
  const sessions = createRoot((done) => {
    dispose = done;
    return createSessions({ call: call as never, copyText });
  });
  return {
    sessions,
    sent,
    copied,
    screens,
    dispose,
    change: (next: SessionsView) => {
      view = next;
    },
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("the screen", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] }));
  afterEach(() => vi.useRealTimers());

  it("reads Tern when shown, notes the pick and loads the first tab's screen", async () => {
    const { sessions, sent, screens, dispose } = harness();
    await sessions.show({ query: "" }, { query: "sess", row: 0 });
    expect(sent[0]).toEqual({
      command: "view",
      args: { query: "sess", row: 0, only: null },
    });
    expect(sessions.selectedLine()?.tab.id).toBe("111");
    expect(sent).toContainEqual({
      command: "screen",
      args: { terminal: "tern", id: "111", window: "2" },
    });
    expect(sessions.screenLines()).toEqual([]);
    screens["111"]?.(["⏺ Done"]);
    await settle();
    expect(sessions.screenLines()).toEqual(["⏺ Done"]);
    dispose();
  });

  it("shows nothing from a screen that arrives after another tab was chosen", async () => {
    const { sessions, screens, dispose } = harness();
    await sessions.show();
    sessions.move(1);
    screens["111"]?.(["the first tab"]);
    await settle();
    expect(sessions.screenLines()).toEqual([]);
    screens["112"]?.(["the second tab"]);
    await settle();
    expect(sessions.screenLines()).toEqual(["the second tab"]);
    dispose();
  });

  it("stops at the first and last tab", async () => {
    const { sessions, dispose } = harness();
    await sessions.show();
    sessions.move(-1);
    expect(sessions.selected()).toBe(0);
    sessions.page(99);
    expect(sessions.selected()).toBe(5);
    sessions.move(1);
    expect(sessions.selected()).toBe(5);
    dispose();
  });

  it("reads Tern again every two seconds while shown, and keeps the tab chosen", async () => {
    const { sessions, sent, change, dispose } = harness();
    await sessions.show();
    sessions.move(1);
    change({
      state: "open",
      groups: [{ ...harbor, tabs: harbor.tabs.slice(1) }],
    });
    vi.advanceTimersByTime(REFRESH_MS);
    await settle();
    expect(sent.filter((one) => one.command === "view")).toHaveLength(2);
    expect(sessions.selectedLine()?.tab.id).toBe("112");
    sessions.hide();
    vi.advanceTimersByTime(REFRESH_MS * 3);
    expect(sent.filter((one) => one.command === "view")).toHaveLength(2);
    dispose();
  });

  it("goes to the tab with Enter, and its actions reach the tab they were shown for", async () => {
    const { sessions, sent, copied, dispose } = harness();
    await sessions.show();
    const tab = { terminal: "tern", id: "111", window: "2" };
    expect(sessions.primary()).toMatchObject({
      title: "Go to Tab",
      keys: "↵",
      hides: true,
    });
    sessions.primary()?.run();
    const actions = sessions.actions();
    expect(actions.map((action) => [action.title, action.keys, action.hides])).toEqual([
      ["Go to Tab", "↵", true],
      ["New Tab in harbor", "⌘ N", true],
      ["Copy Path", "⌘ ⇧ C", false],
      ["Show in Finder", "⌘ ↵", true],
    ]);
    for (const action of actions.slice(1)) {
      action.run();
    }
    await settle();
    expect(sent).toContainEqual({ command: "focus", args: tab });
    expect(sent).toContainEqual({ command: "open_tab", args: tab });
    expect(sent).toContainEqual({ command: "reveal", args: tab });
    expect(copied).toEqual(["/Users/robin/Code/harbor"]);
    expect(sessions.context()).toBe("Copied the path");
    dispose();
  });

  it("answers its shortcuts only while a tab is chosen", async () => {
    const { sessions, sent, dispose } = harness();
    await sessions.show({ query: "nothing like this" });
    expect(sessions.shortcut("⌘ N")).toBe(false);
    sessions.filter("ledger");
    expect(sessions.shortcut("⌘ N")).toBe(true);
    expect(sessions.shortcut("⌘ ↵")).toBe(true);
    expect(sessions.shortcut("⌘ R")).toBe(false);
    expect(sent).toContainEqual({
      command: "open_tab",
      args: { terminal: "tern", id: "211", window: "2" },
    });
    expect(sent).toContainEqual({
      command: "reveal",
      args: { terminal: "tern", id: "211", window: "2" },
    });
    dispose();
  });

  it("opens Tern when it is closed, and offers nothing when it is not installed", async () => {
    const closed = harness("closed", []);
    await closed.sessions.show();
    expect(closed.sessions.primary()).toMatchObject({
      title: "Open Tern",
      hides: true,
    });
    closed.sessions.primary()?.run();
    expect(closed.sent).toContainEqual({ command: "launch", args: { terminal: "tern" } });
    expect(closed.sessions.actions()).toEqual([]);
    expect(closed.sent.some((one) => one.command === "screen")).toBe(false);
    closed.dispose();
    const missing = harness("missing", []);
    await missing.sessions.show();
    expect(missing.sessions.primary()).toBeUndefined();
    missing.dispose();
  });

  it("starts no read while one is still running, and a failed read keeps the list", async () => {
    let views = 0;
    let answer: ((view: TerminalView[]) => void) | undefined;
    let fail: ((reason: string) => void) | undefined;
    const sessions = createRoot(() =>
      createSessions({
        call: (async (command: string) => {
          if (command !== "view") {
            return [];
          }
          views++;
          if (views === 1) {
            return asViews({ state: "open", groups: GROUPS });
          }
          return new Promise<TerminalView[]>((resolve, reject) => {
            answer = resolve;
            fail = reject;
          });
        }) as never,
        copyText: async () => {},
      }),
    );
    await sessions.show();
    sessions.move(1);
    vi.advanceTimersByTime(REFRESH_MS * 3);
    expect(views).toBe(2);
    fail?.("Tern did not answer. Raiden will try again.");
    await settle();
    expect(sessions.selectedLine()?.tab.id).toBe("112");
    expect(sessions.unread()).toBeNull();
    expect(sessions.state()).toBe("open");
    vi.advanceTimersByTime(REFRESH_MS);
    expect(views).toBe(3);
    answer?.(asViews({ state: "open", groups: [ledger] }));
    await settle();
    expect(sessions.lines().map((line) => line.tab.id)).toEqual(["211", "212"]);
    sessions.hide();
  });

  it("keeps a terminal's list when a later read of it fails", async () => {
    let views = 0;
    const sessions = createRoot(() =>
      createSessions({
        call: (async (command: string) => {
          if (command !== "view") {
            return [];
          }
          views++;
          return views === 1
            ? asViews({ state: "open", groups: GROUPS })
            : [
                {
                  terminal: "tern",
                  state: "closed",
                  groups: [],
                  problem: "Tern did not answer. Raiden will try again.",
                },
              ];
        }) as never,
        copyText: async () => {},
      }),
    );
    await sessions.show();
    sessions.move(1);
    vi.advanceTimersByTime(REFRESH_MS);
    await settle();
    expect(views).toBe(2);
    expect(sessions.view()?.problem).toBe("Tern did not answer. Raiden will try again.");
    expect(sessions.lines()).toHaveLength(6);
    expect(sessions.selectedLine()?.tab.id).toBe("112");
    sessions.hide();
  });

  it("ignores a read that answers after Sessions was left", async () => {
    let answer: ((view: TerminalView[]) => void) | undefined;
    const sessions = createRoot(() =>
      createSessions({
        call: (async (command: string) =>
          command === "view"
            ? new Promise<TerminalView[]>((resolve) => {
                answer = resolve;
              })
            : []) as never,
        copyText: async () => {},
      }),
    );
    void sessions.show();
    sessions.hide();
    answer?.(asViews({ state: "open", groups: GROUPS }));
    await settle();
    expect(sessions.loaded()).toBe(false);
  });

  it("moves between terminals with Tab and ⌘ numbers, stops at the ends, and refreshes only the one shown", async () => {
    const sent: Sent[] = [];
    const rex: TerminalView = {
      terminal: "rex",
      state: "open",
      groups: [{ ...ledger, id: "r1", name: "dune" }],
      problem: null,
    };
    const herdr: TerminalView = { terminal: "herdr", state: "closed", groups: [], problem: null };
    const sessions = createRoot(() =>
      createSessions({
        call: (async (command: string, args?: Record<string, unknown>) => {
          sent.push(args === undefined ? { command } : { command, args });
          if (command !== "view") {
            return [];
          }
          const all = [...asViews({ state: "open", groups: GROUPS }), rex, herdr];
          return args?.["only"] ? all.filter((view) => view.terminal === args["only"]) : all;
        }) as never,
        copyText: async () => {},
      }),
    );
    await sessions.show();
    expect(sessions.scopes()).toEqual(["all", "tern", "rex", "herdr"]);
    expect(sessions.scope()).toBe("all");
    expect(sessions.lines().map((line) => line.terminal)).toEqual([
      "tern",
      "tern",
      "tern",
      "tern",
      "tern",
      "tern",
      "rex",
      "rex",
    ]);
    sessions.filter("dune");
    expect(sessions.lines().map((line) => [line.terminal, line.tab.id])).toEqual([
      ["rex", "211"],
      ["rex", "212"],
    ]);
    sessions.filter("");
    sessions.tab(-1);
    expect(sessions.scope()).toBe("all");
    sessions.tab(1);
    expect(sessions.scope()).toBe("tern");
    sessions.tab(1);
    expect(sessions.scope()).toBe("rex");
    expect(sessions.lines().map((line) => [line.terminal, line.tab.id])).toEqual([
      ["rex", "211"],
      ["rex", "212"],
    ]);
    expect(sessions.shortcut("⌘ 4")).toBe(true);
    expect(sessions.scope()).toBe("herdr");
    expect(sessions.state()).toBe("closed");
    expect(sessions.primary()).toBeUndefined();
    sessions.tab(1);
    expect(sessions.scope()).toBe("herdr");
    sessions.shortcut("⌘ 3");
    vi.advanceTimersByTime(REFRESH_MS);
    await settle();
    expect(sent.filter((one) => one.command === "view").at(-1)?.args?.["only"]).toBe("rex");
    expect(sessions.lines()).toHaveLength(2);
    sessions.shortcut("⌘ 1");
    vi.advanceTimersByTime(REFRESH_MS);
    await settle();
    expect(sent.filter((one) => one.command === "view").at(-1)?.args?.["only"]).toBeNull();
    sessions.hide();
  });

  it("opens on the terminal it was asked for", async () => {
    const sessions = createRoot(() =>
      createSessions({
        call: (async (command: string) =>
          command === "view"
            ? [
                ...asViews({ state: "open", groups: GROUPS }),
                { terminal: "rex", state: "open", groups: [ledger], problem: null },
              ]
            : []) as never,
        copyText: async () => {},
      }),
    );
    await sessions.show({ tab: "rex" });
    expect(sessions.scope()).toBe("rex");
    sessions.hide();
  });

  it("says why when an action fails", async () => {
    const failing = createRoot(() =>
      createSessions({
        call: (async (command: string) => {
          if (command === "view") {
            return asViews({ state: "open", groups: GROUPS });
          }
          if (command === "focus") {
            throw "That tab is no longer open in Tern.";
          }
          return [];
        }) as never,
        copyText: async () => {},
      }),
    );
    await failing.show();
    failing.primary()?.run();
    await settle();
    expect(failing.context()).toBe("That tab is no longer open in Tern.");
    failing.hide();
  });

  it("says why when Tern cannot be read at all", async () => {
    const failing = createRoot(() =>
      createSessions({
        call: (async () => {
          throw "Raiden could not reach Tern.";
        }) as never,
        copyText: async () => {},
      }),
    );
    await failing.show();
    expect(failing.loaded()).toBe(false);
    expect(failing.unread()).toBe("Raiden could not reach Tern.");
    failing.hide();
  });
});
