import type { Scene } from "../scenes";
import { mode } from ".";
import fixture from "./sessions.fixture.json";
import type { Group, State, Terminal, TerminalView } from "./sessions";

const params = new URLSearchParams(location.search);
const state = (params.get("tern") ?? "open") as State;
const screens: Record<string, string[]> = fixture.screens;
const shown = (params.get("terminals") ?? "tern,rex,herdr").split(",") as Terminal[];

const terminalView = (terminal: Terminal): TerminalView => {
  if (terminal === "herdr") {
    return { terminal, state: "closed", groups: [], problem: null };
  }
  if (terminal === "rex") {
    return { terminal, state: "open", groups: fixture.rex as Group[], problem: null };
  }
  return {
    terminal,
    state,
    groups: state === "open" && params.get("tabs") !== "none" ? (fixture.groups as Group[]) : [],
    problem: null,
  };
};

const sessionsCall = async (command: string, args?: Record<string, unknown>) => {
  switch (command) {
    case "plugin:tern|view":
      if (params.get("readfails") === "1") {
        throw "Raiden could not reach Tern.";
      }
      return shown
        .filter((terminal) => !args?.["only"] || args["only"] === terminal)
        .map(terminalView);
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
  row: { name: "Sessions", path: mode.id, under: "Terminals" },
  commands: "plugin:tern|",
  start: (query) => ({ query, menu: params.get("actions") === "1" }),
  call: sessionsCall,
};
