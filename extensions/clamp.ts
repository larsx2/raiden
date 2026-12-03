export function clamp(row: number, count: number): number {
  return Math.max(0, Math.min(row, count - 1));
}
