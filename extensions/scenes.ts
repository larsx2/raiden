import { scene as github } from "./github/scene";
import type { Start } from "./frame";

export type Scene = {
  fixture: string;
  row: { name: string; path: string; under?: string; accessory?: string };
  commands: string;
  start: (query: string) => Start;
  call: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
};

export const SCENES: Scene[] = [github];
