import { describe, expect, it } from "vitest";
import { MODES } from ".";
import { SCENES } from "./scenes";

const folders = [
  ...new Set(Object.keys(import.meta.glob("./*/**")).map((path) => path.split("/")[1])),
].toSorted();

describe("the list of extensions", () => {
  it("has one mode per folder, which calls the plugin named after it", () => {
    expect(MODES.map((mode) => mode.plugin).toSorted()).toEqual(folders);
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
