import type { Scene } from "../scenes";
import { mode } from ".";
import fixture from "./sessions.fixture.json";
import type { SessionsView, State } from "./sessions";

const params = new URLSearchParams(location.search);
const state = (params.get("tern") ?? "open") as State;
const screens: Record<string, string[]> = fixture.screens;

const sessionsView = (): SessionsView => ({
  state,
  groups:
    state === "open" && params.get("tabs") !== "none"
      ? (fixture.groups as SessionsView["groups"])
      : [],
});

const sessionsCall = async (command: string, args?: Record<string, unknown>) => {
  switch (command) {
    case "plugin:tern|view":
      if (params.get("readfails") === "1") {
        throw "Raiden could not reach Tern.";
      }
      return sessionsView();
    case "plugin:tern|screen":
      return screens[String(args?.["id"])] ?? [];
    case "plugin:tern|focus":
    case "plugin:tern|open_tab":
    case "plugin:tern|reveal":
    case "plugin:tern|launch":
      return null;
  }
};

export const scene: Scene = {
  fixture: "tern",
  row: { name: "Sessions", path: mode.id, under: "Tern" },
  commands: "plugin:tern|",
  start: (query) => ({ query, menu: params.get("actions") === "1" }),
  call: sessionsCall,
};
