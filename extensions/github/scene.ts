import type { Scene } from "../scenes";
import { github } from ".";
import pullsFixture from "./pulls.fixture.json";
import type { Problem, ProblemKind, Pull, PullsView, Tab } from "./pulls";

const params = new URLSearchParams(location.search);

const pullsNow = Date.now() / 1000;
let pullsSaved = params.get("fetched") !== "none";
const fetchedAt =
  pullsNow - (pullsSaved ? Number(params.get("fetched") ?? pullsFixture.fetchedSecondsAgo) : 0);
const waitingRefreshes: Array<() => void> = [];
window.finishRefresh = () => {
  for (const resolve of waitingRefreshes.splice(0)) {
    resolve();
  }
};
const PROBLEMS: Record<ProblemKind, Problem> = {
  missing: {
    kind: "missing",
    text: "Raiden could not find gh, GitHub's command-line tool. Install it with brew install gh, then run gh auth login.",
  },
  signedOut: {
    kind: "signedOut",
    text: "gh is not signed in to GitHub. Run gh auth login in Terminal.",
  },
  offline: { kind: "offline", text: "Raiden could not reach GitHub." },
  limited: {
    kind: "limited",
    text: "GitHub's limit on requests is used up for now.",
    retryAt: pullsNow + 300,
  },
  failed: { kind: "failed", text: "gh could not list your pull requests." },
};
let pullsProblem: Problem | null = PROBLEMS[params.get("problem") as ProblemKind] ?? null;
let ghSignedIn = false;
window.signInToGh = () => {
  ghSignedIn = true;
};
let readFails = params.get("readfails") === "1";
const lostRepo = params.get("lost");
let pullsAllowed = params.get("allowed") !== "0";
let pinnedRepos = [...pullsFixture.pinned, ...(lostRepo ? [lostRepo] : [])];
const fixturePulls: Pull[] = pullsFixture.pulls.map(({ hoursAgo, ...pull }) => ({
  ...pull,
  checks: pull.checks as Pull["checks"],
  look: pull.look as Pull["look"],
  updatedAt: pullsNow - hoursAgo * 3600,
}));
const pullsView = (): PullsView => {
  const problem = pullsProblem;
  const signedOut = problem?.kind === "missing" || problem?.kind === "signedOut";
  return {
    allowed: pullsAllowed,
    login: signedOut || params.get("nologin") === "1" ? null : pullsFixture.login,
    pulls: pullsSaved ? fixturePulls : [],
    fetchedAt: pullsSaved ? fetchedAt : null,
    reviewRequested: pullsFixture.reviewRequested,
    owners: pullsFixture.owners,
    pinned: [...pinnedRepos],
    lost: lostRepo ? [lostRepo] : [],
    refreshing: false,
    problem,
  };
};
const PULLS_LABELS: Record<Tab, string> = {
  all: "Open pull requests",
  failing: "Failing pull requests",
  ready: "Pull requests ready to merge",
  drafts: "Draft pull requests",
};
const pullsContext = (tab: Tab, only: string | null, typed: string, urls: string[] | null) => {
  const inside = fixturePulls.filter(
    (pull) =>
      (!urls || urls.includes(pull.url)) &&
      (tab === "all" ||
        (tab === "failing" && pull.failing) ||
        (tab === "ready" && pull.ready) ||
        (tab === "drafts" && pull.draft)) &&
      (!only || `${pull.owner}/${pull.repo}` === only || pull.owner === only),
  );
  const shown = only
    ? (fixturePulls.find((pull) => `${pull.owner}/${pull.repo}` === only)?.shown ?? only)
    : "";
  return {
    label: `${PULLS_LABELS[tab]}${shown ? ` in ${shown}` : ""}${typed ? ` matching “${typed}”` : ""}`,
    text: inside
      .map(
        (pull) =>
          `${pull.owner}/${pull.repo} #${pull.number} ${pull.title} (${pull.draft ? "draft" : "open"}, checks ${pull.checks}${pull.conflicts ? ", conflicts" : ""})`,
      )
      .join("\n"),
  };
};
const pullsCall = async (command: string, args?: Record<string, unknown>) => {
  switch (command) {
    case "plugin:github|view":
      if (readFails) {
        readFails = false;
        throw "Raiden could not read the saved pull requests.";
      }
      return pullsView();
    case "plugin:github|refresh":
      if (!pullsAllowed) {
        return { ...pullsView(), problem: { kind: "failed", text: "Not allowed yet." } };
      }
      if (params.get("refreshwaits") === "1") {
        await new Promise<void>((resolve) => {
          waitingRefreshes.push(resolve);
        });
      }
      if (params.get("refreshfails") === "1") {
        return pullsView();
      }
      if (pullsProblem?.kind === "missing" || pullsProblem?.kind === "signedOut") {
        if (!ghSignedIn) {
          return pullsView();
        }
        pullsProblem = null;
      }
      pullsSaved = true;
      return pullsView();
    case "plugin:github|allow":
      pullsAllowed = true;
      return pullsView();
    case "plugin:github|avatar":
      return params.get("avatar") === "none" ? null : pullsFixture.avatar;
    case "plugin:github|pin": {
      const repo = String(args?.["repo"]);
      pinnedRepos = pinnedRepos.filter((pinned) => pinned !== repo);
      if (args?.["pin"] === true) {
        pinnedRepos.push(repo);
      }
      return [...pinnedRepos];
    }
    case "plugin:github|context":
      return pullsContext(
        (args?.["tab"] ?? "all") as Tab,
        (args?.["only"] ?? null) as string | null,
        String(args?.["query"] ?? ""),
        Array.isArray(args?.["urls"]) ? (args["urls"] as string[]) : null,
      );
  }
};

export const scene: Scene = {
  fixture: "pulls",
  row: {
    name: "Pull Requests",
    path: github.id,
    under: "GitHub",
    accessory: "1 needs your review",
  },
  commands: "plugin:github|",
  start: (query) => ({
    tab: params.get("tab") ?? "all",
    only: params.get("only"),
    query,
    menu: params.get("actions") === "1",
  }),
  call: pullsCall,
};
