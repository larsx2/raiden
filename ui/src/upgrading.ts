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
  let timer: ReturnType<typeof setInterval> | undefined;
  let shown = false;

  const load = async () => {
    const found = await call<UpgradeView>("upgrade_view").catch(() => null);
    if (found && shown) {
      setView(found);
    }
  };

  const stop = () => {
    if (timer !== undefined) {
      clearInterval(timer);
      timer = undefined;
    }
  };

  const show = async () => {
    shown = true;
    setStarting("");
    await load();
    if (shown && timer === undefined) {
      timer = setInterval(() => void load(), POLL_MS);
    }
  };

  const hide = () => {
    shown = false;
    stop();
  };

  const check = async () => {
    const found = await call<UpgradeView>("check_upgrade").catch(() => null);
    if (found && shown) {
      setView(found);
    }
  };

  const start = () => {
    setStarting("");
    call("start_upgrade").then(
      () => void load(),
      (error: unknown) => setStarting(problemOf(error)),
    );
  };

  const primary = (): Action | undefined => {
    switch (view()?.phase) {
      case "available":
        return { title: "Upgrade and Restart", keys: "↵", hides: false, run: start };
      case "failed":
        return (view()?.step ?? 0) >= RESTARTING
          ? undefined
          : { title: "Try Again", keys: "↵", hides: false, run: start };
      case "latest":
        return { title: "Check Again", keys: "↵", hides: false, run: () => void check() };
      default:
        return undefined;
    }
  };

  return { view, starting, show, hide, primary, check };
}

export type Upgrade = ReturnType<typeof createUpgrade>;
