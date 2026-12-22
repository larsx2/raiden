import { createSignal } from "solid-js";
import type { Action, Call } from "../../extensions/frame";

export const UPGRADE_VIEW = "raiden:upgrade";
export const UPGRADE_TITLE = "Upgrade Raiden";
export const POLL_MS = 250;
export const STEPS = [
  "Downloading",
  "Checking the download matches the release",
  "Checking Apple's signature",
  "Replacing Raiden",
  "Restarting",
] as const;

export const RESTARTING = 4;

export type Phase = "built" | "checking" | "latest" | "available" | "working" | "failed";
export type Note = { kind: "new" | "fixed"; text: string };
export type UpgradeView = {
  phase: Phase;
  refreshing: boolean;
  app: string;
  current: string;
  latest: string | null;
  published: string;
  notes: Note[];
  step: number;
  percent: number;
  problem: string | null;
};
export type StepState = "done" | "now" | "bad" | "waiting";

const problemOf = (error: unknown) =>
  typeof error === "string" ? error : "Raiden couldn't start the upgrade.";

export function released(published: string, now: number): string {
  const at = Date.parse(published);
  if (Number.isNaN(at)) {
    return "";
  }
  const days = Math.floor((now - at) / 86_400_000);
  if (days <= 0) {
    return "Released today.";
  }
  return days === 1 ? "Released yesterday." : `Released ${days} days ago.`;
}

export function headline(view: UpgradeView): string {
  if (
    view.latest &&
    (view.phase === "available" || view.phase === "working" || view.phase === "failed")
  ) {
    return `Raiden ${view.latest}`;
  }
  return `Raiden ${view.current}`;
}

export function subline(view: UpgradeView, now: number): string {
  if (view.refreshing) {
    return "Checking for a newer release…";
  }
  switch (view.phase) {
    case "built":
      return view.problem ?? "";
    case "checking":
      return "Looking for a new version…";
    case "latest":
      return view.problem ?? "This is the newest version.";
    case "available":
      return [`You have ${view.current}.`, released(view.published, now)].filter(Boolean).join(" ");
    case "working":
      return "Raiden restarts by itself when it's done.";
    case "failed":
      return view.step >= RESTARTING ? "The new version is in place." : "Nothing was changed.";
  }
}

export function stepState(view: UpgradeView, at: number): StepState {
  if (view.phase === "failed") {
    return at < view.step ? "done" : at === view.step ? "bad" : "waiting";
  }
  return at < view.step ? "done" : at === view.step ? "now" : "waiting";
}

export function pinFirst(rows: Uint32Array, index: number): Uint32Array {
  if (index < 0) {
    return rows;
  }
  const rest = Array.from(rows).filter((row) => row !== index);
  return Uint32Array.from([index, ...rest]);
}

export function createUpgrade(call: Call) {
  const [view, setView] = createSignal<UpgradeView | null>(null);
  const [starting, setStarting] = createSignal("");
  const [changed, setChanged] = createSignal(false);
  let timer: ReturnType<typeof setInterval> | undefined;
  let request = 0;
  let applied = 0;
  let revision = 0;

  const load = async (command = "upgrade_view") => {
    const id = ++request;
    const found = await call<UpgradeView>(command).catch(() => {
      if (command === "check_upgrade" && id > applied) {
        applied = id;
        setStarting("Raiden couldn't check for upgrades.");
      }
      return null;
    });
    if (!found || id <= applied) {
      return;
    }
    applied = id;
    const old = view();
    if (found.phase !== "available") {
      setChanged(false);
    } else if (old && (old.phase !== "available" || old.latest !== found.latest)) {
      setChanged(true);
    }
    if (
      old?.phase !== found.phase ||
      old.latest !== found.latest ||
      old.step !== found.step ||
      old.refreshing !== found.refreshing
    ) {
      revision++;
      setStarting("");
    }
    setView(found);
  };

  const hide = () => {
    if (timer !== undefined) {
      clearInterval(timer);
      timer = undefined;
    }
    applied = ++request;
    revision++;
    setView(null);
    setChanged(false);
    setStarting("");
  };

  const show = async () => {
    hide();
    timer = setInterval(() => void load(), POLL_MS);
    await load();
  };

  const action = (title: string, keys: string, version?: string): Action => {
    const offered = revision;
    const run = () => {
      if (offered !== revision) {
        return;
      }
      applied = ++request;
      setStarting("");
      if (!version) {
        void load("check_upgrade");
        return;
      }
      const id = applied;
      call("start_upgrade", { version }).then(
        () => {
          if (id === applied) {
            void load();
          }
        },
        (error: unknown) => {
          if (id === applied) {
            setStarting(problemOf(error));
          }
        },
      );
    };
    return { title, keys, hides: false, run };
  };

  const primary = (): Action | undefined => {
    const shown = view();
    if (shown?.refreshing) {
      return undefined;
    }
    switch (shown?.phase) {
      case "available":
        if (changed()) {
          const offered = revision;
          return {
            title: `Review Raiden ${shown.latest}`,
            keys: "↵",
            hides: false,
            run: () => {
              if (offered === revision) {
                setChanged(false);
              }
            },
          };
        }
        return shown.latest ? action("Upgrade and Restart", "↵", shown.latest) : undefined;
      case "failed":
        return shown.latest && shown.step < RESTARTING
          ? action("Try Again", "↵", shown.latest)
          : undefined;
      case "latest":
        return action("Check Again", "↵");
      default:
        return undefined;
    }
  };

  const secondary = () => {
    const shown = view();
    if (!shown || shown.refreshing) {
      return undefined;
    }
    const retryable = shown.phase === "failed" && shown.step < RESTARTING;
    return shown.phase === "available" || retryable ? action("Check Again", "") : undefined;
  };

  return { view, starting, changed, show, hide, primary, secondary };
}

export type Upgrade = ReturnType<typeof createUpgrade>;
