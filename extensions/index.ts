import type { Mode } from "./frame";

export const MODES: Mode[] = Object.values(
  import.meta.glob<Mode>("./*/index.tsx", { eager: true, import: "mode" }),
);
