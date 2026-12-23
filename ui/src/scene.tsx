import { render } from "solid-js/web";
import tauri from "../../tauri.conf.json";
import { SCENES } from "../../extensions/scenes";
import recorded from "../scenes/answer.json";
import {
  FIXTURE_ANSWERS,
  FIXTURE_APPS,
  FIXTURE_CLIPS,
  FIXTURE_FILES,
  FIXTURE_FOLDERS,
  FIXTURE_HISTORY,
  FIXTURE_STATE_FOLDER,
  FIXTURE_TERMINALS,
  QUICK_MESSAGE,
  SPOTLIGHT_REFUSAL,
  type Fixture,
} from "../scenes/scenes";
import {
  App,
  type Call,
  type Hear,
  type InstalledApp,
  type Listen,
  type Listing,
  type Opens,
  type Upgrades,
} from "./App";
import { Hud } from "./Hud";
import type { Account, AnswerEvent, Conversation, Front } from "./ask";
import type { AtLogin, Effort, SettingsView } from "./settings";
import type { AccessChoice, AccessView, FolderState } from "./fileAccess";
import type { TerminalId, TerminalRow } from "./terminals";
import { fetchSearch } from "./search";
import { EXPANDED } from "./window";
import type { Phase, UpgradeView } from "./upgrading";

const params = new URLSearchParams(location.search);
const fixture = (params.get("fixture") ?? "empty") as Fixture;
const query = params.get("query") ?? "";
const moment = params.get("moment");
const scene = SCENES.find((one) => one.fixture === params.get("fixture"));

const shown = fixture === "empty" ? [] : FIXTURE_APPS;
const HOME = "/Users/me";
const fixtureFiles =
  fixture === "files"
    ? FIXTURE_FILES.map(([path, key]) => {
        const name = path.slice(path.lastIndexOf("/") + 1);
        const folder = path.slice(0, path.lastIndexOf("/")).replace(HOME, "~");
        return { name, path, folder, icon: key };
      })
    : [];
const commands: InstalledApp[] =
  params.get("commands") === "1"
    ? [
        { name: "Fix grammar", path: "raiden:fix-grammar" },
        {
          name: "Clipboard History",
          path: "raiden:clipboard",
          under: "Raiden",
        },
        ...SCENES.map((one) => one.row),
        { name: "Settings", path: "raiden:settings", under: "Raiden" },
        {
          name: "Open Settings File",
          path: "raiden:settings-file",
          under: "raiden.toml",
        },
      ]
    : [];
const settings: InstalledApp[] =
  params.get("settings") === "1"
    ? [
        {
          name: "Display",
          path: "x-apple.systempreferences:com.apple.Accessibility-Settings.extension?display",
          under: "Accessibility",
        },
        {
          name: "Displays",
          path: "x-apple.systempreferences:com.apple.Displays-Settings.extension",
          under: "System Settings",
        },
      ]
    : [];
const upgradeParam = params.get("upgrade");
let upgradeState: UpgradeView = {
  refreshing: false,
  phase: (upgradeParam ?? "latest") as Phase,
  app: "",
  current: "0.3.0",
  latest: upgradeParam === "latest" || upgradeParam === "built" ? null : "0.4.0",
  published: new Date(Date.now() - 2 * 86_400_000).toISOString(),
  notes: [
    { kind: "new", text: "Lanterns light the harbor at dusk" },
    { kind: "new", text: "Tide tables open from the search field" },
    { kind: "fixed", text: "The ferry list keeps its place after a refresh" },
  ],
  step: Number(params.get("step") ?? 0),
  percent: Number(params.get("percent") ?? 0),
  problem:
    upgradeParam === "built"
      ? "This copy was built on this Mac, so it can't upgrade itself. Install Raiden from its GitHub release to get upgrades."
      : upgradeParam === "failed"
        ? "The download doesn't match the release, so it may have been changed on the way. Your copy is untouched."
        : null,
};
const upgradeRow: InstalledApp[] =
  upgradeParam === null
    ? []
    : [
        {
          name: "Upgrade Raiden",
          path: "raiden:upgrade",
          under: upgradeParam === "available" ? "0.3.0 to 0.4.0" : "Raiden",
          accessory: upgradeParam === "available" ? "New version" : "",
        },
      ];
const apps: InstalledApp[] = [
  ...upgradeRow,
  ...shown.map(([name]) => ({ name, path: `/Applications/${name}.app` })),
  ...settings,
  ...commands,
];
const pickedSetting = params.get("picked") === "setting" ? `${shown.length}\t1\t\n`.repeat(9) : "";
const picks =
  shown
    .flatMap(([, , uses], index) => Array.from({ length: uses }, () => `${index}\t1\t\n`))
    .join("") + pickedSetting;
const fixtureTerminals: TerminalRow[] = FIXTURE_TERMINALS.map(([id, name, app]) => ({
  id,
  name,
  app,
}));
const iconByPath = new Map([
  ...shown.map(([name, icon]): [string, string] => [`/Applications/${name}.app`, icon]),
  ...fixtureTerminals.flatMap(({ id, app }): Array<[string, string]> => (app ? [[app, id]] : [])),
  ...(fixture === "files"
    ? FIXTURE_FILES.map(([, key, icon]): [string, string] => [key, icon])
    : []),
  ...FIXTURE_FOLDERS.map(([, , path, icon]): [string, string] => [path, icon]),
  [FIXTURE_STATE_FOLDER, "folder"],
]);

const accessParam = params.get("access") ?? "allowed";
const CHOICES: Record<string, AccessChoice> = {
  notasked: "notAsked",
  notnow: "notNow",
  fulldisk: "fullDisk",
};
let accessChoice: AccessChoice = CHOICES[accessParam] ?? "chosen";
const shownFolders = FIXTURE_FOLDERS.slice(0, params.get("icloud") === "1" ? 4 : 3);
const startingStates = (params.get("folders") ?? "").split(",");
let folderStates: FolderState[] = shownFolders.map(
  (_, at) =>
    (startingStates[at] as FolderState | undefined) ||
    (accessChoice === "chosen" || accessChoice === "fullDisk" ? "allowed" : "spotlight"),
);
let offered = Number(params.get("offered") ?? 0);
let stopping = false;
const accessView = (): AccessView => ({
  choice: accessChoice,
  folders: shownFolders.map(([folder, name, path], at) => ({
    folder,
    name,
    path,
    state: folderStates[at] ?? "spotlight",
  })),
  asking: folderStates.some((state) => state === "waiting" || state === "asking"),
  answered: folderStates.filter((state) => state === "allowed" || state === "declined").length,
  offer: accessChoice === "notAsked" && offered < 3,
  folderIcon: FIXTURE_STATE_FOLDER,
  problem: null,
});
const askNext = () => {
  if (stopping) {
    stopping = false;
    folderStates = folderStates.map((state) => (state === "waiting" ? "spotlight" : state));
    return;
  }
  const next = folderStates.indexOf("waiting");
  if (next >= 0) {
    folderStates = folderStates.map((state, at) => (at === next ? "asking" : state));
  }
};
const markAnswer = (allowed: boolean) => {
  folderStates = folderStates.map((state) =>
    state === "asking" ? (allowed ? "allowed" : "declined") : state,
  );
  askNext();
};
window.answerPrompt = (allowed) => {
  accessChoice = "chosen";
  markAnswer(allowed);
};
let savedAnswer: boolean | undefined;
window.saveAnswer = (allowed) => {
  accessChoice = "chosen";
  savedAnswer = allowed;
};
window.markAnswer = () => {
  if (savedAnswer !== undefined) {
    markAnswer(savedAnswer);
    savedAnswer = undefined;
  }
};

const now = Date.now() / 1000;
const fixtureConversation = (
  turns: string[],
  hours: number,
  at: number,
  name: string,
): Conversation => ({
  id: `${name}-${at}`,
  at: now - hours * 3600,
  model: params.get("historymodel") ?? recorded.events.model,
  turns: turns.map((question) => ({ question, answer: `About ${question}` })),
});
const answers: Conversation[] = [
  ...(fixture === "recent-answers"
    ? FIXTURE_ANSWERS.map(([question, hours], at) =>
        fixtureConversation([question], hours, at, "fixture"),
      )
    : []),
  ...(params.get("history") === "1"
    ? FIXTURE_HISTORY.map(([turns, hours], at) => fixtureConversation(turns, hours, at, "history"))
    : []),
];
const asked = new Set<string>();
const clips =
  fixture === "clipboard" || params.get("clips") === "1"
    ? FIXTURE_CLIPS.map((clip, at) => ({ ...clip, id: `clip-${at}` }))
    : [];
const front: Front | null = fixture === "answer" || fixture === "clipboard" ? recorded.front : null;
let signedIn = params.get("signedout") !== "1";
let chatgptSignedIn = params.get("chatgptsignedout") !== "1";
let chosenAi = params.get("ai") ?? "claude";
let chosenEffort = (params.get("effort") ?? "low") as Effort;
let vimKeys = params.get("vim") !== null && params.get("vim") !== "0";
let terminalInUse = (params.get("terminal") ?? "ghostty") as TerminalId;
const CHATGPT_MODEL = "gpt-6-luna";
const settingsFile = {
  hotkey: params.get("hotkey") ?? "⌥Space",
  clipboardHotkey: params.get("clipboardhotkey") ?? "⌃⌥V",
  atLogin: {
    on: params.get("login") !== "off",
    canChange: true,
    note: null,
  } as AtLogin,
};
window.editSettings = (edit) => {
  if (edit.hotkey) {
    settingsFile.hotkey = edit.hotkey;
  }
  if (edit.ai) {
    chosenAi = edit.ai;
  }
  if (edit.effort) {
    chosenEffort = edit.effort as Effort;
  }
  if (edit.vim !== undefined) {
    vimKeys = edit.vim;
  }
};

window.sent = [];
const waitingFiles: Array<{ query: string; resolve: () => void }> = [];
window.finishFiles = (query) => {
  const released = waitingFiles.filter((waiting) => query === undefined || waiting.query === query);
  for (const waiting of released) {
    waitingFiles.splice(waitingFiles.indexOf(waiting), 1);
    waiting.resolve();
  }
};

const opening = scene && { mode: scene.row.path, start: scene.start(query) };

let expanded = params.get("size") === "expanded";
const fitRoot = () => {
  const box = document.querySelector<HTMLElement>("#app");
  const shown = expanded ? EXPANDED : tauri.app.windows[0];
  if (box && shown && fixture !== "quick") {
    box.style.width = `${shown.width}px`;
    box.style.height = `${shown.height}px`;
  }
};

let listener: ((event: AnswerEvent) => void) | undefined;
const emit = (event: AnswerEvent) => listener?.(event);
window.emitAnswer = emit;

const replay = (id: string, followingUp: boolean, model: string) => {
  const { hidden } = recorded.events;
  const told = followingUp ? recorded.followUp.deltas : recorded.events.deltas;
  const deltas = Array.from({ length: Number(params.get("long") ?? 1) }, () => told).flat();
  const shownDeltas = moment === "streaming" ? deltas.slice(0, recorded.streaming) : deltas;
  for (const text of shownDeltas) {
    emit({ id, kind: "delta", text, model, hidden });
  }
  if (moment !== "streaming" && params.get("hold") !== "1") {
    emit({ id, kind: "done", text: deltas.join(""), model, hidden });
  }
};

const accounts = (): Account[] => [
  { id: "claude", name: "Claude", through: "Claude Code", signedIn },
  {
    id: "chatgpt",
    name: "ChatGPT",
    through: "Codex",
    signedIn: chatgptSignedIn,
  },
];

const call: Call = async <T,>(command: string, args?: Record<string, unknown>) => {
  window.sent.push(args === undefined ? { command } : { command, args });
  const answering = SCENES.find((one) => command.startsWith(one.commands));
  if (answering) {
    return (await answering.call(command, args)) as T;
  }
  switch (command) {
    case "window_size":
      return expanded as T;
    case "upgrade_view":
      return upgradeState as T;
    case "check_upgrade":
      if (params.has("offline")) {
        upgradeState = { ...upgradeState, problem: "Couldn't reach GitHub." };
      }
      return upgradeState as T;
    case "start_upgrade":
      upgradeState = { ...upgradeState, phase: "working", step: 0, percent: 35, problem: null };
      return null as T;
    case "expand_window":
      expanded = args?.["expanded"] === true;
      fitRoot();
      return expanded as T;
    case "apps": {
      if (params.get("appswait") === "1") {
        await new Promise<void>((resolve) => {
          window.finishApps = resolve;
        });
      }
      const listing: Listing = {
        apps,
        catalog: `${apps.map((app) => app.name).join("\n")}\n\n${picks}`,
      };
      return listing as T;
    }
    case "icon":
      return `/scenes/icons/${iconByPath.get(String(args?.["path"])) ?? ""}.png` as T;
    case "conversations":
      return [...answers] as T;
    case "clipboard_items":
      return clips.map(({ minutesAgo, ...clip }) => ({
        ...clip,
        at: Math.floor(Date.now() / 1000) - minutesAgo * 60,
        width: 0,
        height: 0,
        thumb: clip.thumb === true,
      })) as T;
    case "files": {
      const wanted = String(args?.["query"]);
      const rest = args?.["rest"] === true;
      const spotlight = params.get("spotlight");
      const held = rest
        ? spotlight === "wait"
        : params.get("fileswait") === "1" && wanted !== params.get("filesnowait");
      if (held) {
        await new Promise<void>((resolve) => {
          waitingFiles.push({ query: wanted, resolve });
        });
      }
      const words = wanted.toLowerCase().split(/\s+/).filter(Boolean);
      const inDocuments = (file: { path: string }) => file.path.startsWith(`${HOME}/Documents/`);
      const found = fixtureFiles
        .filter((file) => words.every((word) => file.name.toLowerCase().includes(word)))
        .filter((file) => spotlight === null || rest || !inDocuments(file))
        .toSorted(
          (a, b) =>
            Number(spotlight !== null && inDocuments(b)) -
            Number(spotlight !== null && inDocuments(a)),
        );
      return {
        query: wanted,
        files: words.some((word) => word.length >= 3) ? found : [],
        indexOff: params.get("indexoff") === "1",
        more: spotlight !== null && !rest,
      } as T;
    }
    case "file_access":
      return accessView() as T;
    case "allow_file_access":
      if (params.get("granted") === "1") {
        accessChoice = "chosen";
        folderStates = folderStates.map((state) => (state === "spotlight" ? "allowed" : state));
        return accessView() as T;
      }
      folderStates = folderStates.map((state) => (state === "spotlight" ? "waiting" : state));
      askNext();
      return accessView() as T;
    case "stop_file_access":
      stopping = true;
      return null as T;
    case "decline_file_access":
      if (accessChoice === "notAsked") {
        accessChoice = "notNow";
      }
      return null as T;
    case "count_file_offer":
      offered++;
      return null as T;
    case "typed_ahead":
      return (window.typedAhead?.shift() ?? null) as T;
    case "clipboard_thumb":
      return "/scenes/icons/shot.png" as T;
    case "clipboard_delete": {
      const at = clips.findIndex((clip) => clip.id === args?.["id"]);
      if (at >= 0) {
        clips.splice(at, 1);
      }
      return null as T;
    }
    case "front_context":
      if (params.get("frontwaits") === "1") {
        await new Promise<void>((resolve) => {
          window.finishFront = resolve;
        });
      }
      return front as T;
    case "ai_accounts":
      return accounts() as T;
    case "ai_sign_in":
      if (params.get("signinwaits") === "1") {
        await new Promise<void>((resolve) => {
          window.finishSignIn = resolve;
        });
      }
      if (args?.["id"] === "chatgpt") {
        chatgptSignedIn = true;
      } else {
        signedIn = true;
      }
      return null as T;
    case "chosen_ai":
      return chosenAi as T;
    case "settings_view": {
      const view: SettingsView = {
        hotkey: settingsFile.hotkey,
        clipboardHotkey: settingsFile.clipboardHotkey,
        ai: chosenAi === "chatgpt" ? "chatgpt" : "claude",
        effort: chosenEffort,
        vim: vimKeys,
        terminal: terminalInUse,
        terminals: fixtureTerminals,
        file: "~/.config/raiden/raiden.toml",
        atLogin: settingsFile.atLogin,
        fileAccess: accessView(),
      };
      return view as T;
    }
    case "set_hotkey": {
      const hotkey = String(args?.["hotkey"]);
      if (hotkey === "⌘Space") {
        throw SPOTLIGHT_REFUSAL;
      }
      if (!/[⌃⌥⌘]/.test(hotkey)) {
        throw `"${hotkey}" needs Control, Option or Command, or it would take that key from every app`;
      }
      const taken =
        args?.["which"] === "clipboard" ? settingsFile.hotkey : settingsFile.clipboardHotkey;
      if (hotkey === taken) {
        throw `${hotkey} already opens ${args?.["which"] === "clipboard" ? "Raiden" : "Clipboard history"}`;
      }
      if (args?.["which"] === "clipboard") {
        settingsFile.clipboardHotkey = hotkey;
      } else {
        settingsFile.hotkey = hotkey;
      }
      return hotkey as T;
    }
    case "vim_keys":
      return vimKeys as T;
    case "choose_terminal": {
      const wanted = String(args?.["id"]) as TerminalId;
      if (!fixtureTerminals.some((terminal) => terminal.id === wanted && terminal.app)) {
        throw `Raiden has no installed terminal called ${wanted}`;
      }
      terminalInUse = wanted;
      return wanted as T;
    }
    case "open_in_terminal":
      if (params.get("terminalfails") === "1") {
        throw "Ghostty did not open: no such folder.";
      }
      return null as T;
    case "set_vim_keys":
      vimKeys = args?.["on"] === true;
      return vimKeys as T;
    case "set_open_at_login":
      settingsFile.atLogin = {
        ...settingsFile.atLogin,
        on: args?.["on"] === true,
      };
      return settingsFile.atLogin as T;
    case "choose_ai":
      if (params.get("choosefails") === "1") {
        throw "raiden.toml is not valid TOML, so Raiden left it as it is";
      }
      chosenAi = String(args?.["id"]);
      return null as T;
    case "choose_effort":
      if (params.get("choosefails") === "1") {
        throw "raiden.toml is not valid TOML, so Raiden left it as it is";
      }
      if (params.get("effortwaits") === "1") {
        await new Promise((resolve) => setTimeout(resolve, 200));
      }
      chosenEffort = String(args?.["id"]) as Effort;
      return null as T;
    case "ask": {
      const id = String(args?.["answer"]);
      const conversation = String(args?.["conversation"]);
      const followingUp = asked.has(conversation);
      asked.add(conversation);
      replay(id, followingUp, args?.["id"] === "chatgpt" ? CHATGPT_MODEL : recorded.events.model);
      return id as T;
    }
    case "paste_back":
    case "clipboard_paste": {
      const failure = params.get("pastefails");
      if (failure) {
        await new Promise((resolve) => setTimeout(resolve, 500));
        throw failure;
      }
      return null as T;
    }
    case "save_turn": {
      const id = String(args?.["conversation"]);
      const before = answers.find((kept) => kept.id === id);
      const kept: Conversation = {
        id,
        at: Date.now() / 1000,
        model: String(args?.["model"]),
        turns: [
          ...(before?.turns ?? []),
          {
            question: String(args?.["question"]),
            answer: String(args?.["answer"]),
          },
        ],
      };
      answers.splice(0, answers.length, kept, ...answers.filter((other) => other.id !== id));
      return kept as T;
    }
    default:
      return null as T;
  }
};

const listen: Listen = async (handler) => {
  listener = handler;
  return () => {
    listener = undefined;
  };
};

const hear: Hear = async (handler) => {
  window.pressHotkey = handler;
  return () => {
    window.pressHotkey = undefined;
  };
};

const opens: Opens = async (handler) => {
  window.openClipboard = handler;
  return () => {
    window.openClipboard = undefined;
  };
};

const upgrades: Upgrades = async (handler) => {
  window.emitUpgrade = (latest) => {
    upgradeState = { ...upgradeState, latest, phase: latest ? "available" : "latest" };
    handler({ current: upgradeState.current, latest });
  };
  return () => {
    delete window.emitUpgrade;
  };
};

const earlyMs = params.get("early") === null ? undefined : Number(params.get("early"));
const root = document.querySelector<HTMLElement>("#app");
const size = tauri.app.windows[0];
if (root && fixture === "quick") {
  root.style.background = "transparent";
  render(
    () => <Hud notice={{ look: "done", text: QUICK_MESSAGE, undo: true, shown: true }} />,
    root,
  );
} else if (root && size) {
  fitRoot();
  render(
    () => (
      <App
        call={call}
        search={fetchSearch}
        listen={listen}
        hear={hear}
        opens={opens}
        upgrades={upgrades}
        opening={opening}
        earlyMs={earlyMs}
      />
    ),
    root,
  );
  const field = root.querySelector("input");
  const typed = moment && moment !== "waiting" ? recorded.question : query;
  if (field && typed && fixture !== "clipboard" && !scene) {
    field.value = typed;
    field.dispatchEvent(new InputEvent("input", { bubbles: true }));
  }
  if (field && moment) {
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
  }
  if (fixture === "clipboard") {
    window.openClipboard?.(false);
    if (field && query) {
      field.value = query;
      field.dispatchEvent(new InputEvent("input", { bubbles: true }));
    }
  }
  if (field && fixture === "settings") {
    field.dispatchEvent(new KeyboardEvent("keydown", { key: ",", metaKey: true, bubbles: true }));
  }
  if (field && moment === "thread") {
    const followUp = () => {
      if (!root.querySelector('#ai[data-phase="done"]')) {
        requestAnimationFrame(followUp);
        return;
      }
      field.value = recorded.followUp.question;
      field.dispatchEvent(new InputEvent("input", { bubbles: true }));
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    };
    followUp();
  }
}
