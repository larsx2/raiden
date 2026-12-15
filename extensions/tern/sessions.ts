import { batch, createMemo, createSignal } from "solid-js";
import { clamp } from "../clamp";
import type { Action, Frame, Picked, Start } from "../frame";

export type Agent = "claude" | "omp" | "codex" | "opencode" | "shell" | "other";
export type Tab = {
  id: string;
  window: string;
  title: string;
  folder: string;
  shown: string;
  number: number;
  agent: Agent;
  program: string;
};
export type Group = {
  id: string;
  name: string;
  onScreen: boolean;
  tabs: Tab[];
};
export type State = "open" | "closed" | "missing";
export type SessionsView = { state: State; groups: Group[] };
export type Line = { tab: Tab; group: Group };

export const SESSIONS_TITLE = "Sessions";
export const SESSIONS_PLACEHOLDER = "Search sessions";
export const GO_KEYS = "↵";
export const NEW_TAB_KEYS = "⌘ N";
export const COPY_PATH_KEYS = "⌘ ⇧ C";
export const REVEAL_KEYS = "⌘ ↵";
export const REFRESH_MS = 2000;

export const AGENT_NAMES: Record<Agent, string> = {
  claude: "Claude Code",
  omp: "omp",
  codex: "Codex",
  opencode: "OpenCode",
  shell: "A shell",
  other: "",
};

export const AGENT_MARKS: Record<Agent, string> = {
  claude: "✳",
  omp: "π",
  codex: "◎",
  opencode: "◇",
  shell: "$",
  other: "",
};

const lastPart = (path: string) => path.split("/").filter(Boolean).pop() ?? path;

export const programOf = (tab: Tab) =>
  tab.agent === "other" ? tab.program : AGENT_NAMES[tab.agent];

export const markOf = (tab: Tab) =>
  tab.agent === "other" ? ([...tab.program][0] ?? "?") : AGENT_MARKS[tab.agent];

export function titleOf(tab: Tab): string {
  if (tab.title) {
    return tab.title;
  }
  return tab.agent === "shell" ? lastPart(tab.shown) : programOf(tab);
}

export function extraOf(tab: Tab, group: Group): string {
  const worktree = /\/\.worktrees\/([^/]+)/.exec(tab.shown)?.[1];
  if (worktree) {
    return worktree;
  }
  const folder = lastPart(tab.shown);
  const named = group.name.toLowerCase();
  const stem = named.split(".")[0] ?? named;
  return folder.toLowerCase().startsWith(stem) || tab.shown === "~" ? "" : folder;
}

export const keyOf = (line: Line) => `${line.tab.window}/${line.tab.id}`;

export function matches(line: Line, query: string): boolean {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const text = [
    line.group.name,
    titleOf(line.tab),
    line.tab.shown,
    line.tab.folder,
    programOf(line.tab),
  ]
    .join(" ")
    .toLowerCase();
  return words.every((word) => text.includes(word));
}

export function linesOf(groups: Group[], query: string): Line[] {
  return groups
    .flatMap((group) => group.tabs.map((tab) => ({ tab, group })))
    .filter((line) => matches(line, query));
}

export function keptSelection(before: Line | undefined, at: number, after: Line[]): number {
  if (after.length === 0) {
    return 0;
  }
  const key = before ? keyOf(before) : "";
  const found = after.findIndex((line) => keyOf(line) === key);
  return found >= 0 ? found : Math.min(at, after.length - 1);
}

const problemOf = (error: unknown) =>
  error instanceof Error ? error.message : typeof error === "string" ? error : String(error);

export function createSessions(options: Pick<Frame, "call" | "copyText">) {
  const { call, copyText } = options;
  const [open, setOpen] = createSignal(false);
  const [view, setView] = createSignal<SessionsView | null>(null);
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal(0);
  const [notice, setNotice] = createSignal("");
  const [unread, setUnread] = createSignal<string | null>(null);
  const [screen, setScreen] = createSignal<{
    key: string;
    lines: string[];
  } | null>(null);
  let reads = 0;
  let screens = 0;
  let reading = false;
  let ticker: ReturnType<typeof setInterval> | undefined;

  const lines = createMemo(() => linesOf(view()?.groups ?? [], query()));
  const at = () => clamp(selected(), lines().length);
  const selectedLine = (): Line | undefined => lines()[at()];
  const state = () => view()?.state ?? null;
  const screenLines = () => {
    const line = selectedLine();
    const shown = screen();
    return line && shown && shown.key === keyOf(line) ? shown.lines : [];
  };

  const loadScreen = async () => {
    const line = selectedLine();
    if (!line || state() !== "open") {
      return;
    }
    const mine = ++screens;
    const key = keyOf(line);
    const found = await call<string[]>("screen", {
      id: line.tab.id,
      window: line.tab.window,
    }).catch(() => null);
    const now = selectedLine();
    if (found && mine === screens && open() && now && keyOf(now) === key) {
      setScreen({ key, lines: found });
    }
  };

  const take = (next: SessionsView) => {
    const before = selectedLine();
    const was = at();
    batch(() => {
      setView(next);
      setSelected(keptSelection(before, was, linesOf(next.groups, query())));
    });
    void loadScreen();
  };

  const read = async (picked?: Picked) => {
    const mine = ++reads;
    reading = true;
    const found = await call<SessionsView>("view", picked).catch((error: unknown) => {
      if (mine === reads && !view()) {
        setUnread(problemOf(error));
      }
      return null;
    });
    if (mine !== reads) {
      return;
    }
    reading = false;
    if (found) {
      setUnread(null);
      take(found);
    }
  };

  const tick = () => {
    if (!reading) {
      void read();
    }
  };

  const show = async (start?: Start, picked?: Picked) => {
    reads++;
    screens++;
    reading = false;
    batch(() => {
      setOpen(true);
      setView(null);
      setQuery(start?.query ?? "");
      setSelected(0);
      setNotice("");
      setUnread(null);
      setScreen(null);
    });
    clearInterval(ticker);
    ticker = setInterval(tick, REFRESH_MS);
    await read(picked);
  };

  const hide = () => {
    reads++;
    screens++;
    reading = false;
    clearInterval(ticker);
    batch(() => {
      setOpen(false);
      setView(null);
      setNotice("");
      setUnread(null);
      setScreen(null);
    });
  };

  const chose = (next: number) => {
    batch(() => {
      setSelected(next);
      setNotice("");
    });
    void loadScreen();
  };

  const filter = (text: string) => {
    batch(() => setQuery(text));
    chose(0);
  };

  const page = (by: number) => {
    const count = lines().length;
    if (count > 0) {
      chose(clamp(at() + by, count));
    }
  };

  const failed = (error: unknown) => setNotice(problemOf(error));

  const go = (line: Line) => {
    call("focus", { id: line.tab.id, window: line.tab.window }).catch(failed);
  };
  const newTab = (line: Line) => {
    call("open_tab", { id: line.tab.id, window: line.tab.window }).catch(failed);
  };
  const reveal = (line: Line) => {
    call("reveal", { id: line.tab.id, window: line.tab.window }).catch(failed);
  };
  const copyPath = (line: Line) => {
    copyText(line.tab.folder).then(() => setNotice("Copied the path"), failed);
  };
  const launch = () => {
    call("launch").catch(failed);
  };

  const primary = (): Action | undefined => {
    if (state() === "closed") {
      return { title: "Open Tern", keys: GO_KEYS, hides: true, run: launch };
    }
    const line = selectedLine();
    return line && state() === "open"
      ? { title: "Go to Tab", keys: GO_KEYS, hides: true, run: () => go(line) }
      : undefined;
  };

  const actions = (): Action[] => {
    const line = selectedLine();
    if (!line || state() !== "open") {
      return [];
    }
    return [
      { title: "Go to Tab", keys: GO_KEYS, hides: true, run: () => go(line) },
      {
        title: `New Tab in ${line.group.name}`,
        keys: NEW_TAB_KEYS,
        hides: true,
        run: () => newTab(line),
      },
      {
        title: "Copy Path",
        keys: COPY_PATH_KEYS,
        hides: false,
        run: () => copyPath(line),
      },
      {
        title: "Show in Finder",
        keys: REVEAL_KEYS,
        hides: true,
        run: () => reveal(line),
      },
    ];
  };

  const shortcut = (keys: string): boolean => {
    const line = selectedLine();
    if (!line || state() !== "open") {
      return false;
    }
    switch (keys) {
      case NEW_TAB_KEYS:
        newTab(line);
        return true;
      case COPY_PATH_KEYS:
        copyPath(line);
        return true;
      case REVEAL_KEYS:
        reveal(line);
        return true;
      default:
        return false;
    }
  };

  return {
    open,
    view,
    state,
    unread,
    loaded: () => view() !== null,
    query,
    lines,
    selected: at,
    selectedLine,
    screenLines,
    select: chose,
    show,
    hide,
    filter,
    move: page,
    page,
    primary,
    actions,
    shortcut,
    context: notice,
  };
}

export type Sessions = ReturnType<typeof createSessions>;
