import fixture from "./pulls.fixture.json";
import type { Pull } from "./pulls";

export const fixturePullsAt = (now: number): Pull[] =>
  fixture.pulls.map(({ hoursAgo, ...pull }) => ({
    ...pull,
    checks: pull.checks as Pull["checks"],
    look: pull.look as Pull["look"],
    updatedAt: now - hoursAgo * 3600,
  }));
