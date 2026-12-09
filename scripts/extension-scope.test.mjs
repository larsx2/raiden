import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { APPROVED, newExtensions, problems } from "./extension-scope.mjs";

const LIB = "macro_rules! extensions { }\n\nextensions!(github);\n";
const CAPABILITIES = JSON.stringify({
  identifier: "extensions",
  windows: ["main"],
  permissions: ["github:default"],
});
const PROPOSAL = "### What it does\n\nShows tickets.\n\n### Folder\n\nlinear\n";

const approved = (more = {}) => ({
  body: PROPOSAL,
  local: true,
  labels: [APPROVED],
  approvedAt: "2026-12-02T10:00:00Z",
  editedAt: "2026-12-01T10:00:00Z",
  ...more,
});

const files = (...paths) => paths.map((filename) => ({ filename }));

const adding = (more = {}) => ({
  files: files(
    "extensions/linear/index.tsx",
    "extensions/linear/mod.rs",
    "extensions/lib.rs",
    "capabilities/extensions.json",
    "src/main.rs",
    "Cargo.lock",
  ),
  complete: true,
  existing: ["github"],
  issues: [approved()],
  lib: { base: LIB, head: LIB.replace("(github)", "(github, linear)") },
  capabilities: {
    base: CAPABILITIES,
    head: CAPABILITIES.replace('"github:default"', '"github:default","linear:default"'),
  },
  ...more,
});

describe("finding a new extension", () => {
  it("counts a folder that main doesn't have, on either side of a rename", () => {
    assert.deepEqual(
      newExtensions(
        [
          { filename: "extensions/github/pulls.ts" },
          { filename: "extensions/frame.ts" },
          { filename: "extensions/github/x.ts", previous_filename: "extensions/linear/x.ts" },
        ],
        ["github"],
      ),
      ["linear"],
    );
  });

  it("leaves pull requests that add no extension alone", () => {
    assert.deepEqual(
      problems(
        adding({
          files: files("extensions/github/pulls.ts", "ui/src/App.tsx"),
          lib: { base: LIB, head: LIB },
          capabilities: { base: CAPABILITIES, head: CAPABILITIES },
        }),
      ),
      [],
    );
  });

  it("counts a name added to the list or the permissions, with no folder", () => {
    const quiet = { files: files("extensions/linear.rs", "extensions/lib.rs"), issues: [] };
    const byList = problems(adding({ ...quiet, capabilities: { base: CAPABILITIES, head: CAPABILITIES } }));
    assert.match(byList.join("\n"), /extensions\/linear\.rs/);
    assert.match(byList.join("\n"), /Closes #<number>/);
    const byPermission = problems(
      adding({ ...quiet, files: files("capabilities/extensions.json"), lib: { base: LIB, head: LIB } }),
    );
    assert.match(byPermission.join("\n"), /Closes #<number>/);
  });
});

describe("instructions for agents", () => {
  it("are refused anywhere under extensions/, in any pull request", () => {
    for (const path of [
      "extensions/github/CLAUDE.md",
      "extensions/github/pulls/AGENTS.md",
      "extensions/AGENTS.md",
      "extensions/github/.cursor/rules/x.mdc",
      "extensions/github/.claude/settings.json",
      "extensions/github/claude.md",
      "Extensions/github/Agents.MD",
      "extensions/github/.mcp.json",
      "extensions/github/.gemini/settings.json",
      "extensions/github/notes/README.md",
      "extensions/github/rules.mdc",
    ]) {
      const found = problems(
        adding({
          files: files(path),
          lib: { base: LIB, head: LIB },
          capabilities: { base: CAPABILITIES, head: CAPABILITIES },
        }),
      );
      assert.equal(found.length, 1, path);
      assert.match(found[0], /root of the repository/);
    }
  });

  it("may be removed or moved out", () => {
    assert.deepEqual(
      problems(
        adding({
          files: [
            { filename: "extensions/github/AGENTS.md", status: "removed" },
            { filename: "docs/notes.md", previous_filename: "extensions/github/CLAUDE.md" },
          ],
          lib: { base: LIB, head: LIB },
          capabilities: { base: CAPABILITIES, head: CAPABILITIES },
        }),
      ),
      [],
    );
  });

  it("are refused in a pull request that adds an extension, beside its other problems", () => {
    const found = problems(
      adding({ files: files("extensions/linear/CLAUDE.md", "extensions/linear/mod.rs") }),
    );
    assert.match(found[0], /extensions\/linear\/CLAUDE\.md/);
  });

  it("don't count a file that only has such a word in its name", () => {
    assert.deepEqual(
      problems(
        adding({
          files: files("extensions/github/claude.ts", "extensions/github/agents.test.ts"),
          lib: { base: LIB, head: LIB },
          capabilities: { base: CAPABILITIES, head: CAPABILITIES },
        }),
      ),
      [],
    );
  });
});

describe("a pull request that adds an extension", () => {
  it("passes when it stays in its folder and registers itself", () => {
    assert.deepEqual(problems(adding()), []);
  });

  it("fails when GitHub couldn't list every file", () => {
    assert.equal(problems(adding({ complete: false })).length, 1);
  });

  it("adds one extension at a time", () => {
    const found = problems(adding({ files: files("extensions/linear/a.ts", "extensions/jira/a.ts") }));
    assert.match(found[0], /one extension per pull request/);
  });

  it("names every change outside its folder, renames included", () => {
    const found = problems(
      adding({
        files: [
          ...files("extensions/linear/a.ts", "ui/src/App.tsx"),
          { filename: "extensions/linear/b.ts", previous_filename: "extensions/frame.ts" },
        ],
      }),
    );
    assert.match(found[0], /ui\/src\/App\.tsx, extensions\/frame\.ts\.$/);
  });

  it("adds only its own name to the list in extensions/lib.rs", () => {
    for (const head of [
      LIB,
      LIB.replace("(github)", "(github, linear, jira)"),
      LIB.replace("(github)", "(linear)"),
      `${LIB.replace("(github)", "(github, linear)")}pub mod extra;\n`,
    ]) {
      const found = problems(adding({ lib: { base: LIB, head } }));
      assert.equal(found.length, 1, head);
      assert.match(found[0], /extensions\/lib\.rs|one extension per pull request/);
    }
  });

  it("adds only its own permission, for the main window alone", () => {
    for (const head of [
      CAPABILITIES,
      CAPABILITIES.replace('"github:default"', '"github:default","linear:default","core:default"'),
      CAPABILITIES.replace('["main"]', '["main","hud"]').replace(
        '"github:default"',
        '"github:default","linear:default"',
      ),
      "not json",
    ]) {
      const found = problems(adding({ capabilities: { base: CAPABILITIES, head } }));
      assert.equal(found.length, 1, head);
      assert.match(found[0], /capabilities\/extensions\.json|one extension per pull request/);
    }
  });

  it("reads the capability as JSON, whatever the order of its keys", () => {
    const head = JSON.stringify({
      permissions: ["linear:default", "github:default"],
      windows: ["main"],
      identifier: "extensions",
    });
    assert.deepEqual(problems(adding({ capabilities: { base: CAPABILITIES, head } })), []);
  });

  it("takes an approval never edited since, as from a form never edited", () => {
    assert.deepEqual(problems(adding({ issues: [approved({ editedAt: null })] })), []);
  });

  it("needs an approved proposal from this repository, for this folder, unchanged since", () => {
    for (const issues of [
      [],
      [approved({ labels: ["enhancement"] })],
      [approved({ body: PROPOSAL.replace("linear", "jira") })],
      [approved({ local: false })],
      [approved({ editedAt: "2026-12-03T10:00:00Z" })],
      [approved({ approvedAt: undefined })],
    ]) {
      const found = problems(adding({ issues }));
      assert.equal(found.length, 1, JSON.stringify(issues));
      assert.match(found[0], /Closes #<number>/);
    }
  });
});
