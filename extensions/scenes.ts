import type { Start } from "./frame";

export type Scene = {
  fixture: string;
  row: { name: string; path: string; under?: string; accessory?: string };
  commands: string;
  start: (query: string) => Start;
  call: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
};

export const SCENES: Scene[] = Object.values(
  import.meta.glob<Scene>("./*/scene.ts", { eager: true, import: "scene" }),
);
