export const SCENE_TIME = "2026-11-25T15:00:00";

export type SentCall = { command: string; args?: Record<string, unknown> };

declare global {
  interface Window {
    sent: SentCall[];
  }
}
