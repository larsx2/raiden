import type { AnswerEvent } from "../src/ask";
import type { TerminalId } from "../src/terminals";
import type { Typed } from "../src/typeahead";

export type Fixture =
  | "empty"
  | "apps"
  | "answer"
  | "recent-answers"
  | "quick"
  | "settings"
  | "clipboard"
  | "files";

declare global {
  interface Window {
    emitAnswer: (event: AnswerEvent) => void;
    emitUpgrade?: (latest: string | null) => void;
    finishSignIn?: () => void;
    finishFront?: () => void;
    finishApps?: () => void;
    finishFiles?: (query?: string) => void;
    pressHotkey?: (keys: string) => void;
    editSettings: (edit: { hotkey?: string; ai?: string; effort?: string; vim?: boolean }) => void;
    openClipboard?: (shown: boolean) => void;
    typedAhead?: Typed[][];
    answerPrompt?: (allowed: boolean) => void;
    saveAnswer?: (allowed: boolean) => void;
    markAnswer?: () => void;
  }
}

export const EXPANDED_VIEWPORT = { width: 1000, height: 760 };

export type FixtureClip = {
  kind: "text" | "link" | "file" | "image";
  text: string;
  title: string;
  app: string;
  minutesAgo: number;
  thumb?: boolean;
};

export const FIXTURE_CLIPS: FixtureClip[] = [
  {
    kind: "text",
    text: "git worktree add .cache/launcher -b launcher origin/main",
    title: "git worktree add .cache/launcher -b launcher origin/main",
    app: "Terminal",
    minutesAgo: 2,
  },
  {
    kind: "link",
    text: "https://gpui.rs/",
    title: "https://gpui.rs/",
    app: "Safari",
    minutesAgo: 9,
  },
  {
    kind: "image",
    text: "",
    title: "Image, 1280 × 720",
    app: "Preview",
    minutesAgo: 25,
    thumb: true,
  },
  {
    kind: "file",
    text: "/Users/me/Code/lantern/AGENTS.md",
    title: "~/Code/lantern/AGENTS.md",
    app: "Finder",
    minutesAgo: 31,
  },
  {
    kind: "text",
    text: "just land",
    title: "just land",
    app: "Terminal",
    minutesAgo: 26 * 60,
  },
  {
    kind: "text",
    text: "NSWindowCollectionBehavior.fullScreenAuxiliary",
    title: "NSWindowCollectionBehavior.fullScreenAuxiliary",
    app: "Zed",
    minutesAgo: 28 * 60,
  },
];

export const FIXTURE_FILES: Array<[path: string, key: string, icon: string]> = [
  ["/Users/me/Code/lantern/docs/notes.md", ".md", "file-md"],
  ["/Users/me/Documents/Release notes.txt", "public.plain-text", "file-txt"],
  ["/Users/me/Documents/Meeting notes", "public.folder", "file-folder"],
  ["/Users/me/Code/lantern/AGENTS.md", ".md", "file-md"],
  ["/Users/me/Downloads/Invoice-2026-11.pdf", "com.adobe.pdf", "file-pdf"],
  [
    "/Users/me/Documents/Studio/Invoice template.pages",
    "com.apple.iwork.pages.sffpages",
    "file-pages",
  ],
  ["/Users/me/Code/billing/invoices", "/Users/me/Code/billing/invoices", "folder"],
  [
    "/Users/me/Desktop/Q3 invoice totals.numbers",
    "com.apple.iwork.numbers.sffnumbers",
    "file-numbers",
  ],
];

export const FIXTURE_FOLDERS: Array<[folder: string, name: string, path: string, icon: string]> = [
  ["desktop", "Desktop", "/Users/me/Desktop", "folder-desktop"],
  ["documents", "Documents", "/Users/me/Documents", "folder-documents"],
  ["downloads", "Downloads", "/Users/me/Downloads", "folder-downloads"],
  [
    "icloudDrive",
    "iCloud Drive",
    "/Users/me/Library/Mobile Documents/com~apple~CloudDocs",
    "folder-icloud",
  ],
];

export const FIXTURE_STATE_FOLDER = "/Users/me/Library/Application Support/raiden";

export const FIXTURE_TERMINALS: Array<[id: TerminalId, name: string, app: string | null]> = [
  ["ghostty", "Ghostty", "/Applications/Ghostty.app"],
  ["iterm", "iTerm2", "/Applications/iTerm.app"],
  ["rex", "Rex", "/Applications/Rex.app"],
  ["tern", "Tern", "/Applications/Tern.app"],
  ["terminal", "Terminal", "/System/Applications/Utilities/Terminal.app"],
  ["kitty", "Kitty", null],
  ["alacritty", "Alacritty", null],
  ["warp", "Warp", null],
];

export const QUICK_MESSAGE = "Fixed 1 sentence in TextEdit";

export const SPOTLIGHT_REFUSAL =
  "Spotlight holds ⌘Space. Turn off its shortcut in System Settings, Keyboard, Keyboard Shortcuts, Spotlight.";

export const FIXTURE_APPS: Array<[name: string, icon: string, uses: number]> = [
  ["Calendar", "calapp", 0],
  ["Finder", "finder", 0],
  ["Mail", "mail", 3],
  ["Messages", "msgs", 5],
  ["Music", "music", 0],
  ["Notes", "notes", 0],
  ["Safari", "safari", 9],
  ["System Settings", "settings", 0],
  ["Terminal", "term", 4],
  ["Zed", "zed", 7],
];

export const FIXTURE_ANSWERS: Array<[question: string, hoursAgo: number]> = [
  ["How do I land a change?", 2],
  ["Summarize #22", 26],
];

export const FIXTURE_HISTORY: Array<[questions: string[], hoursAgo: number]> = [
  [["Summarize #22", "Which files does it touch?"], 26],
  [["What does just sync do?"], 50],
];
