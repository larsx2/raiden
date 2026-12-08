import { describe, expect, it } from "vitest";
import { clamp } from "./clamp";

describe("stopping at the ends", () => {
  it("stays on the first or last row instead of going round", () => {
    expect(clamp(5, 5)).toBe(4);
    expect(clamp(-1, 5)).toBe(0);
    expect(clamp(2, 5)).toBe(2);
  });
});
