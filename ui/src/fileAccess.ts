import { createSignal } from "solid-js";
import type { Action } from "../../extensions/frame";

export type FolderState = "spotlight" | "waiting" | "asking" | "allowed" | "declined";
export type FolderRow = {
  folder: string;
  name: string;
  path: string;
  state: FolderState;
};
export type AccessChoice = "notAsked" | "notNow" | "chosen" | "fullDisk";
export type AccessView = {
  choice: AccessChoice;
  folders: FolderRow[];
  asking: boolean;
  answered: number;
  offer: boolean;
  folderIcon: string;
  problem: string | null;
};

type Call = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export const FILE_SEARCH_ID = "raiden:file-search";
export const FILE_SEARCH_TITLE = "File search";
export const FILE_SEARCH_KEYS = "⌘ ⇧ F";
export const SET_UP_TITLE = "Set up file search";
export const FILE_SEARCH_HEADLINE = "Find new files the moment they're saved";
export const READS_NAMES_ONLY =
  "Raiden reads file names only, never what's inside, and nothing leaves your Mac.";
export const CHANGE_LATER = "You can change this later in Settings";
const ASKED_EVERY_MS = 300;

export function namesOf(names: string[]): string {
  if (names.length < 2) {
    return names.join("");
  }
  return `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

const inside = (path: string, folder: string) => path.startsWith(`${folder}/`);

export function withheld(view: AccessView | null): string[] {
  return (view?.folders ?? [])
    .filter((row) => row.state !== "allowed" && row.state !== "declined")
    .map((row) => row.path);
}

export function fromWithheld(path: string, view: AccessView | null): boolean {
  return withheld(view).some((folder) => inside(path, folder));
}

export function offersSetUp(view: AccessView | null): boolean {
  return view?.offer === true && withheld(view).length > 0;
}

export function unsearched(view: AccessView | null): string {
  const paths = new Set(withheld(view));
  const names = (view?.folders ?? []).filter((row) => paths.has(row.path)).map((row) => row.name);
  if (names.length === 0) {
    return "";
  }
  const verb = names.length === 1 ? "isn't" : "aren't";
  return `${namesOf(names)} ${verb} searched yet. Press ${FILE_SEARCH_KEYS} to set up file search.`;
}

export function stateLabel(state: FolderState): string {
  switch (state) {
    case "spotlight":
      return "Not searched yet";
    case "waiting":
      return "Waiting";
    case "asking":
      return "macOS is asking";
    case "allowed":
      return "Allowed";
    case "declined":
      return "Declined, turn on in System Settings";
  }
}

const named = (view: AccessView, state: FolderState) =>
  view.folders.filter((row) => row.state === state).map((row) => row.name);

export function folderNames(view: AccessView | null): string {
  return namesOf(view?.folders.map((row) => row.name) ?? ["Desktop", "Documents", "Downloads"]);
}

export function summaryOf(view: AccessView): {
  text: string;
  allowed: boolean;
} {
  const allowed = named(view, "allowed").length;
  const all = view.folders.length;
  if (allowed === all) {
    return { text: "Allowed", allowed: true };
  }
  if (allowed === 0) {
    return { text: "Not searched", allowed: false };
  }
  return { text: `${allowed} of ${all}`, allowed: false };
}

export function hintOf(view: AccessView): { text: string; warn: boolean } {
  const declined = named(view, "declined");
  const left = named(view, "spotlight");
  if (declined.length > 0) {
    const one = declined.length === 1;
    return {
      text: `${namesOf(declined)} ${one ? "isn't" : "aren't"} searched. Turn ${one ? "it" : "them"} on in System Settings`,
      warn: true,
    };
  }
  if (left.length === view.folders.length) {
    return {
      text: "Raiden can't search these until you allow access",
      warn: false,
    };
  }
  if (left.length > 0) {
    return {
      text: `${namesOf(left)} ${left.length === 1 ? "isn't" : "aren't"} searched until you allow access`,
      warn: false,
    };
  }
  return {
    text: "Raiden searches these itself, so results are instant",
    warn: false,
  };
}

export function nextStep(view: AccessView | null): string {
  if (!view) {
    return "";
  }
  if (view.asking) {
    return "Answer the macOS prompt. The next one follows on its own.";
  }
  if (named(view, "spotlight").length > 0) {
    return "macOS then asks once for each folder. Choose Allow each time.";
  }
  if (named(view, "declined").length > 0) {
    return "macOS asks only once, so a declined folder can only be turned on in System Settings.";
  }
  return "Raiden searches these itself now.";
}

export function settingAction(
  view: AccessView,
  open: () => void,
  openSystemSettings: () => void,
): Action | undefined {
  if (view.choice === "fullDisk") {
    return undefined;
  }
  if (view.asking || named(view, "spotlight").length > 0) {
    return { title: "Allow access", keys: "↵", hides: false, run: open };
  }
  if (named(view, "declined").length > 0) {
    return {
      title: "Open System Settings",
      keys: "↵",
      hides: true,
      run: openSystemSettings,
    };
  }
  return undefined;
}

export function createFileAccess(options: { call: Call; wait?: (ms: number) => Promise<void> }) {
  const { call } = options;
  const wait =
    options.wait ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
  const [view, setView] = createSignal<AccessView | null>(null);
  const [stopping, setStopping] = createSignal(false);
  let following = false;
  let counted = false;

  const load = async () => {
    const found = await call<AccessView | null>("file_access").catch(() => null);
    if (found) {
      setView(found);
    }
    return found;
  };

  const follow = async () => {
    if (following) {
      return;
    }
    following = true;
    try {
      let now = view();
      while (now?.asking) {
        await wait(ASKED_EVERY_MS);
        now = (await load()) ?? now;
      }
    } finally {
      following = false;
      setStopping(false);
    }
  };

  const asking = () => view()?.asking === true;

  const allow = async () => {
    const before = view();
    if (before) {
      setView({ ...before, asking: true });
    }
    const started = await call<AccessView | null>("allow_file_access").catch(() => null);
    if (started) {
      setView(started);
    }
    await follow();
  };

  const stop = () => {
    if (asking()) {
      setStopping(true);
      void call("stop_file_access");
    }
  };

  const decline = () => {
    const now = view();
    if (now?.choice === "notAsked") {
      setView({ ...now, choice: "notNow", offer: false });
      void call("decline_file_access");
    }
  };

  const noteOffer = () => {
    if (!counted) {
      counted = true;
      void call("count_file_offer");
    }
  };

  const forgetOffer = () => {
    counted = false;
  };

  const openSystemSettings = () => void call("open_files_and_folders");

  const primary = (): Action | undefined => {
    const now = view();
    if (!now || now.asking || now.choice === "fullDisk") {
      return undefined;
    }
    if (named(now, "spotlight").length > 0) {
      return {
        title: "Allow",
        keys: "↵",
        hides: false,
        run: () => void allow(),
      };
    }
    if (named(now, "declined").length > 0) {
      return {
        title: "Open System Settings",
        keys: "↵",
        hides: true,
        run: openSystemSettings,
      };
    }
    return undefined;
  };

  const leaving = () => {
    const now = view();
    if (now?.asking) {
      return "Stop asking";
    }
    return now?.choice === "chosen" ? "Done" : "Not now";
  };

  const context = () => {
    const now = view();
    if (!now) {
      return "";
    }
    if (now.asking) {
      return stopping()
        ? "Stops after this prompt"
        : `${now.answered} of ${now.folders.length} answered`;
    }
    return now.problem ?? CHANGE_LATER;
  };

  const back = () => {
    if (asking()) {
      stop();
      return true;
    }
    if (leaving() === "Not now") {
      decline();
    }
    return false;
  };

  return {
    view,
    load,
    follow,
    asking,
    allow,
    stop,
    back,
    noteOffer,
    forgetOffer,
    primary,
    leaving,
    context,
    openSystemSettings,
  };
}

export type FileAccess = ReturnType<typeof createFileAccess>;
