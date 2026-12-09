import type { Mode } from "./frame";

export type Hosted = Mode & { plugin: string };

export const MODES: Hosted[] = Object.entries(
  import.meta.glob<Mode>("./*/index.tsx", { eager: true, import: "mode" }),
).map(([path, mode]) => ({ ...mode, plugin: path.split("/")[1] ?? "" }));
