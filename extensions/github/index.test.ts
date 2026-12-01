import { createRoot } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import type { Frame } from "../frame";
import { github } from ".";
import fixture from "./pulls.fixture.json";
import type { PullsView } from "./pulls";

const NOW = Date.now() / 1000;

const viewOf = (more: Partial<PullsView> = {}): PullsView => ({
  allowed: true,
  login: fixture.login,
  pulls: fixture.pulls.map(({ hoursAgo, ...pull }) => ({
    ...pull,
    checks: pull.checks as PullsView["pulls"][number]["checks"],
    look: pull.look as PullsView["pulls"][number]["look"],
    updatedAt: NOW - hoursAgo * 3600,
  })),
  fetchedAt: NOW,
  reviewRequested: fixture.reviewRequested,
  owners: fixture.owners,
  pinned: fixture.pinned,
  lost: [],
  refreshing: false,
  problem: null,
  ...more,
});

const enter = (view: PullsView = viewOf()) => {
  const answers: Record<string, unknown> = {
    "plugin:github|view": view,
    "plugin:github|refresh": view,
    "plugin:github|context": { label: "Open pull requests", text: "#169" },
  };
  const frame = {
    call: async <T>(command: string) => (answers[command] ?? null) as T,
    setQuery: vi.fn(),
    menuOpen: () => false,
    showMenu: vi.fn(),
    pick: vi.fn(),
    ask: vi.fn(),
    rowsPerPage: vi.fn((rows: number) => rows),
  } satisfies Frame;
  let dispose = () => undefined as void;
  const screen = createRoot((done) => {
    dispose = done;
    return github.create(frame);
  });
  const leave = () => {
    screen.hide();
    dispose();
  };
  return { frame, screen, leave };
};

describe("Pull Requests as a mode", () => {
  it("steps back by clearing the filter first, and only then lets core leave", async () => {
    const { screen, leave } = enter();
    await screen.show({ only: "fernhill" });
    expect(screen.chip()?.label).toBe("fernhill");
    expect(screen.back()).toBe(true);
    expect(screen.chip()).toBe(null);
    expect(screen.back()).toBe(false);
    leave();
  });

  it("clears typed text, or keeps it and drops the filter when it only matches outside", async () => {
    const { frame, screen, leave } = enter();
    await screen.show({ only: "tidewater", query: "beacon" });
    screen.filter("beacon");
    screen.clear();
    expect(frame.setQuery).toHaveBeenCalledWith("beacon");
    expect(screen.chip()).toBe(null);
    expect(screen.query()).toBe("beacon");
    screen.clear();
    expect(screen.query()).toBe("");
    leave();
  });

  it("asks for consent first, with no rows to move through and nothing in ⌘K", async () => {
    const { screen, leave } = enter(viewOf({ allowed: false }));
    await screen.show();
    expect(screen.consent()).toBe(true);
    expect(screen.movable()).toBe(false);
    expect(screen.menu().actions).toEqual([]);
    leave();
  });

  it("opens its pickers from their keys, and pages by what core says a page holds", async () => {
    const { frame, screen, leave } = enter();
    await screen.show();
    expect(screen.shortcut("⌘ O")).toBe(true);
    expect(frame.showMenu).toHaveBeenLastCalledWith(
      expect.objectContaining({
        title: "Show only an organization",
        noun: "organizations",
        tall: true,
        primary: "Show only",
      }),
    );
    expect(screen.shortcut("⌘ ⇧ R")).toBe(true);
    expect(frame.showMenu).toHaveBeenLastCalledWith(
      expect.objectContaining({ title: "Show only a repository", noun: "repositories" }),
    );
    screen.page(1);
    expect(frame.rowsPerPage).toHaveBeenCalledWith(6, 49);
    leave();
  });

  it("names the selected pull request in ⌘K, and hands core what Ask AI attaches", async () => {
    const { frame, screen, leave } = enter();
    await screen.show();
    const menu = screen.menu();
    expect(menu.title).toBe(`#169 ${fixture.pulls[0]?.title}`);
    expect(menu.tall).toBe(true);
    menu.actions.find((action) => action.title === "Ask AI About These")?.run();
    await vi.waitFor(() =>
      expect(frame.ask).toHaveBeenCalledWith({
        kind: "pulls",
        label: "Open pull requests",
        text: "#169",
      }),
    );
    leave();
  });
});
