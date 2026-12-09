import { describe, expect, it, vi } from "vitest";
import {
  createFileAccess,
  fromWithheld,
  hintOf,
  namesOf,
  offersSetUp,
  summaryOf,
  type AccessView,
  type FolderState,
} from "./fileAccess";

const FOLDERS = [
  ["desktop", "Desktop"],
  ["documents", "Documents"],
  ["downloads", "Downloads"],
] as const;

const viewOf = (states: FolderState[], extra: Partial<AccessView> = {}): AccessView => ({
  choice: "notAsked",
  folders: FOLDERS.map(([folder, name], at) => ({
    folder,
    name,
    path: `/Users/me/${name}`,
    state: states[at] ?? "spotlight",
  })),
  asking: false,
  answered: 0,
  offer: true,
  folderIcon: "/Users/me/Library/Application Support/raiden",
  problem: null,
  ...extra,
});

const file = (path: string) => ({
  name: path.split("/").at(-1) ?? "",
  path,
  folder: "",
  icon: "",
});

describe("naming folders", () => {
  it("joins two or more with and", () => {
    expect(namesOf(["Downloads"])).toBe("Downloads");
    expect(namesOf(["Desktop", "Downloads"])).toBe("Desktop and Downloads");
    expect(namesOf(["Desktop", "Documents", "Downloads", "iCloud Drive"])).toBe(
      "Desktop, Documents, Downloads and iCloud Drive",
    );
  });
});

describe("the offer", () => {
  const spotlight = viewOf(["spotlight", "spotlight", "spotlight"]);

  it("shows only when a result sits inside a folder Raiden doesn't read yet", () => {
    expect(offersSetUp([file("/Users/me/Downloads/Invoice.pdf")], spotlight)).toBe(true);
    expect(offersSetUp([file("/Users/me/Code/invoices")], spotlight)).toBe(false);
    expect(offersSetUp([file("/Users/me/DownloadsOld/Invoice.pdf")], spotlight)).toBe(false);
  });

  it("stays away once the backend stops offering it", () => {
    const tired = { ...spotlight, offer: false };
    expect(offersSetUp([file("/Users/me/Downloads/Invoice.pdf")], tired)).toBe(false);
  });

  it("treats an allowed or declined folder as no longer withheld", () => {
    const answered = viewOf(["allowed", "declined", "asking"]);
    expect(fromWithheld("/Users/me/Desktop/a.txt", answered)).toBe(false);
    expect(fromWithheld("/Users/me/Documents/a.txt", answered)).toBe(false);
    expect(fromWithheld("/Users/me/Downloads/a.txt", answered)).toBe(true);
  });
});

describe("the Settings row", () => {
  it("says Spotlight, Allowed or how many are allowed", () => {
    expect(summaryOf(viewOf(["spotlight", "spotlight", "spotlight"]))).toEqual({
      text: "Spotlight",
      allowed: false,
    });
    expect(summaryOf(viewOf(["allowed", "allowed", "allowed"]))).toEqual({
      text: "Allowed",
      allowed: true,
    });
    expect(summaryOf(viewOf(["allowed", "allowed", "declined"])).text).toBe("2 of 3");
  });

  it("names every folder macOS declined and points to System Settings", () => {
    expect(hintOf(viewOf(["allowed", "allowed", "declined"]))).toEqual({
      text: "Downloads still uses Spotlight. Turn it on in System Settings",
      warn: true,
    });
    expect(hintOf(viewOf(["declined", "allowed", "declined"])).text).toBe(
      "Desktop and Downloads still use Spotlight. Turn them on in System Settings",
    );
  });

  it("names the folders left after asking was stopped", () => {
    expect(hintOf(viewOf(["allowed", "spotlight", "spotlight"]))).toEqual({
      text: "Documents and Downloads still use Spotlight until you allow access",
      warn: false,
    });
  });
});

describe("asking", () => {
  const backend = (views: AccessView[]) => {
    const sent: string[] = [];
    const call = async <T>(command: string): Promise<T> => {
      sent.push(command);
      if (command === "file_access" || command === "allow_file_access") {
        return (views.shift() ?? null) as T;
      }
      return null as T;
    };
    return { sent, call };
  };

  it("follows each answer until macOS has asked about every folder", async () => {
    const { sent, call } = backend([
      viewOf(["asking", "waiting", "waiting"], { asking: true }),
      viewOf(["allowed", "asking", "waiting"], { asking: true, answered: 1 }),
      viewOf(["allowed", "allowed", "declined"], {
        choice: "chosen",
        answered: 3,
      }),
    ]);
    const access = createFileAccess({ call, wait: async () => undefined });
    await access.allow();
    expect(sent).toEqual(["allow_file_access", "file_access", "file_access"]);
    expect(access.asking()).toBe(false);
    expect(access.leaving()).toBe("Done");
    expect(access.primary()?.title).toBe("Open System Settings");
  });

  it("keeps following when one look at the answers fails", async () => {
    const views: Array<AccessView | Error> = [
      viewOf(["asking", "waiting", "waiting"], { asking: true }),
      new Error("the look failed"),
      viewOf(["allowed", "allowed", "allowed"], {
        choice: "chosen",
        answered: 3,
      }),
    ];
    const sent: string[] = [];
    const call = async <T>(command: string): Promise<T> => {
      sent.push(command);
      const next = views.shift();
      if (next instanceof Error) {
        throw next;
      }
      return (next ?? null) as T;
    };
    const access = createFileAccess({ call, wait: async () => undefined });
    await access.allow();
    expect(sent).toEqual(["allow_file_access", "file_access", "file_access"]);
    expect(access.view()?.folders.map((row) => row.state)).toEqual([
      "allowed",
      "allowed",
      "allowed",
    ]);
  });

  it("says why a choice could not be kept once asking ends", async () => {
    const { call } = backend([
      viewOf(["allowed", "spotlight", "spotlight"], {
        choice: "chosen",
        answered: 1,
        problem: "Raiden could not save its settings",
      }),
    ]);
    const access = createFileAccess({ call });
    await access.load();
    expect(access.context()).toBe("Raiden could not save its settings");
    expect(access.primary()?.title).toBe("Allow");
  });

  it("Esc while asking stops after the current prompt and stays on the screen", async () => {
    const { sent, call } = backend([viewOf(["asking", "waiting", "waiting"], { asking: true })]);
    const access = createFileAccess({
      call,
      wait: () => new Promise(() => undefined),
    });
    void access.allow();
    await vi.waitFor(() => expect(access.asking()).toBe(true));
    expect(access.back()).toBe(true);
    expect(access.context()).toBe("Stops after this prompt");
    expect(sent).toContain("stop_file_access");
    expect(sent).not.toContain("decline_file_access");
  });

  it("Esc before asking is Not now, and only the first time", async () => {
    const { sent, call } = backend([viewOf(["spotlight", "spotlight", "spotlight"])]);
    const access = createFileAccess({ call });
    await access.load();
    expect(access.leaving()).toBe("Not now");
    expect(access.back()).toBe(false);
    expect(access.back()).toBe(false);
    expect(sent.filter((command) => command === "decline_file_access")).toHaveLength(1);
  });

  it("counts the offer once each time the window shows", () => {
    const { sent, call } = backend([]);
    const access = createFileAccess({ call });
    access.noteOffer();
    access.noteOffer();
    access.forgetOffer();
    access.noteOffer();
    expect(sent).toEqual(["count_file_offer", "count_file_offer"]);
  });
});
