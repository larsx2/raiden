import { describe, expect, it } from "vitest";
import { MODES } from ".";
import type { Mode } from "./frame";
import { SCENES } from "./scenes";

const modes = import.meta.glob<Mode>("./*/index.tsx", { eager: true, import: "mode" });

describe("the list of extensions", () => {
  it("has one mode per folder, whose plugin is named after it", () => {
    expect(Object.keys(modes).length).toBe(MODES.length);
    for (const [path, mode] of Object.entries(modes)) {
      expect(mode?.plugin, path).toBe(path.split("/")[1]);
    }
  });

  it("gives every mode its own id", () => {
    expect(new Set(MODES.map((mode) => mode.id)).size).toBe(MODES.length);
  });

  it("has one scene per mode, which answers that mode's commands", () => {
    expect(SCENES.map((scene) => [scene.row.path, scene.commands]).toSorted()).toEqual(
      MODES.map((mode) => [mode.id, `plugin:${mode.plugin}|`]).toSorted(),
    );
  });
});
