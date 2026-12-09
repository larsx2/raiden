export const APPROVED = "extension-approved";

const REGISTRATION = ["extensions/lib.rs", "capabilities/extensions.json", "src/main.rs"];
const DEPENDENCIES = [
  "extensions/Cargo.toml",
  "extensions/package.json",
  "Cargo.lock",
  "pnpm-lock.yaml",
];
const LIST = /extensions!\(([^)]*)\)/;
const isPlanted = (path) => {
  const parts = path.split("/");
  return (
    parts[0]?.toLowerCase() === "extensions" &&
    parts.slice(1).some((part) => part.startsWith(".") || /\.mdc?$/i.test(part))
  );
};

const folderOf = (path) => /^extensions\/([^/]+)\/./.exec(path ?? "")?.[1];

const pathsOf = (files) =>
  files.flatMap((file) => [file.filename, file.previous_filename].filter(Boolean));

export function newExtensions(files, existing) {
  return [
    ...new Set(
      pathsOf(files)
        .map(folderOf)
        .filter((name) => name && !existing.includes(name)),
    ),
  ].toSorted();
}

const listed = (lib) => {
  const found = LIST.exec(lib ?? "");
  return found
    ? found[1]
        .split(",")
        .map((name) => name.trim())
        .filter(Boolean)
    : null;
};

const permitted = (capability) => {
  try {
    return (JSON.parse(capability).permissions ?? [])
      .filter((permission) => typeof permission === "string" && permission.endsWith(":default"))
      .map((permission) => permission.slice(0, -":default".length));
  } catch {
    return [];
  }
};

export function addedExtensions({ files, existing, lib, capabilities }) {
  const before = [...(listed(lib.base) ?? []), ...permitted(capabilities.base)];
  const registered = [...(listed(lib.head) ?? []), ...permitted(capabilities.head)].filter(
    (name) => !before.includes(name),
  );
  return [...new Set([...newExtensions(files, existing), ...registered])].toSorted();
}

const sameExceptList = (base, head) => base.replace(LIST, "") === head.replace(LIST, "");

const stable = (value) =>
  Array.isArray(value)
    ? `[${value.map(stable).join(",")}]`
    : value && typeof value === "object"
      ? `{${Object.keys(value)
          .toSorted()
          .map((key) => `${JSON.stringify(key)}:${stable(value[key])}`)
          .join(",")}}`
      : JSON.stringify(value);

const canonical = (capability) =>
  stable({
    ...capability,
    permissions: (capability.permissions ?? []).map(stable).toSorted(),
  });

const folderNamed = (body) =>
  /^###\s*Folder\s*\n+\s*`?([a-z][a-z0-9_]*)`?\s*$/m.exec(body ?? "")?.[1];

const approvedAsWritten = (issue) =>
  issue.local === true &&
  issue.labels.includes(APPROVED) &&
  Boolean(issue.approvedAt) &&
  (!issue.editedAt || Date.parse(issue.approvedAt) > Date.parse(issue.editedAt));

export function problems({ files, complete, existing, issues, lib, capabilities }) {
  if (!complete) {
    return [
      "GitHub did not list every changed file, so this check can't see the whole pull request. Split it into smaller ones.",
    ];
  }
  const planted = [
    ...new Set(
      files
        .filter((file) => file.status !== "removed")
        .map((file) => file.filename)
        .filter(isPlanted),
    ),
  ];
  const instructions =
    planted.length > 0
      ? [
          `Hidden files and Markdown don't belong under extensions/: instructions for AI agents belong only at the root of the repository, where review sees them, and docs in CONTRIBUTING.md. Remove: ${planted.join(", ")}.`,
        ]
      : [];
  const added = addedExtensions({ files, existing, lib, capabilities });
  if (added.length === 0) {
    return instructions;
  }
  if (added.length > 1) {
    return [
      ...instructions,
      `Add one extension per pull request. This one adds ${added.join(", ")}.`,
    ];
  }
  const [name] = added;
  const found = [...instructions];

  const outside = pathsOf(files).filter(
    (path) =>
      folderOf(path) !== name && !REGISTRATION.includes(path) && !DEPENDENCIES.includes(path),
  );
  if (outside.length > 0) {
    found.push(
      `A pull request that adds an extension changes only extensions/${name}/ and where it is registered (${REGISTRATION.join(", ")}) and its dependencies. Move these changes to their own pull request: ${[...new Set(outside)].join(", ")}.`,
    );
  }

  const before = listed(lib.base);
  const after = listed(lib.head);
  const wanted = before && [...before, name].toSorted();
  if (
    !after ||
    !wanted ||
    JSON.stringify(after.toSorted()) !== JSON.stringify(wanted) ||
    !sameExceptList(lib.base, lib.head)
  ) {
    found.push(
      `In extensions/lib.rs, add only ${name} to extensions!(...) and change nothing else in the file.`,
    );
  }

  let capabilitiesRead = true;
  let base;
  let head;
  try {
    base = JSON.parse(capabilities.base);
    head = JSON.parse(capabilities.head);
  } catch {
    capabilitiesRead = false;
  }
  if (
    !capabilitiesRead ||
    canonical(head) !==
      canonical({ ...base, permissions: [...(base.permissions ?? []), `${name}:default`] })
  ) {
    found.push(
      `In capabilities/extensions.json, add only "${name}:default" to permissions and change nothing else in the file.`,
    );
  }

  const approved = issues.some(
    (issue) => approvedAsWritten(issue) && folderNamed(issue.body) === name,
  );
  if (!approved) {
    found.push(
      `Link the approved proposal for ${name}: write "Closes #<number>" in the description, for an issue made with the Extension form whose Folder is ${name} and that a maintainer has labeled ${APPROVED} since it was last edited. Then push again, or edit the description, to run this check again.`,
    );
  }
  return found;
}

const text = async (github, owner, repo, path, ref) => {
  try {
    const { data } = await github.rest.repos.getContent({ owner, repo, path, ref });
    return Buffer.from(data.content, "base64").toString("utf8");
  } catch (error) {
    if (error.status === 404) {
      return "";
    }
    throw error;
  }
};

export async function run({ github, context, core }) {
  const { owner, repo } = context.repo;
  const pull = context.payload.pull_request;
  const files = await github.paginate(github.rest.pulls.listFiles, {
    owner,
    repo,
    pull_number: pull.number,
    per_page: 100,
  });
  const { data: compared } = await github.rest.repos.compareCommitsWithBasehead({
    owner,
    repo,
    basehead: `${pull.base.sha}...${pull.head.sha}`,
    per_page: 1,
  });
  const started = compared.merge_base_commit.sha;
  const { data: folders } = await github.rest.repos.getContent({
    owner,
    repo,
    path: "extensions",
    ref: started,
  });
  const existing = folders.filter((entry) => entry.type === "dir").map((entry) => entry.name);
  const complete = files.length === pull.changed_files;
  const read = (path) =>
    Promise.all([
      text(github, owner, repo, path, started),
      text(github, owner, repo, path, pull.head.sha),
    ]).then(([base, head]) => ({ base, head }));
  const lib = await read("extensions/lib.rs");
  const capabilities = await read("capabilities/extensions.json");
  if (
    complete &&
    addedExtensions({ files, existing, lib, capabilities }).length === 0 &&
    problems({ files, complete, existing, issues: [], lib, capabilities }).length === 0
  ) {
    core.info("This pull request adds no extension.");
    return;
  }
  const linked = await github.graphql(
    `query($owner: String!, $repo: String!, $number: Int!) {
      repository(owner: $owner, name: $repo) {
        pullRequest(number: $number) {
          closingIssuesReferences(first: 10) {
            nodes {
              body
              lastEditedAt
              repository { nameWithOwner }
              labels(first: 20) { nodes { name } }
              timelineItems(itemTypes: [LABELED_EVENT], last: 50) {
                nodes { ... on LabeledEvent { createdAt label { name } } }
              }
            }
          }
        }
      }
    }`,
    { owner, repo, number: pull.number },
  );
  const issues = linked.repository.pullRequest.closingIssuesReferences.nodes.map((issue) => ({
    body: issue.body,
    local: issue.repository.nameWithOwner === `${owner}/${repo}`,
    labels: issue.labels.nodes.map((label) => label.name),
    editedAt: issue.lastEditedAt,
    approvedAt: issue.timelineItems.nodes
      .filter((event) => event.label?.name === APPROVED)
      .map((event) => event.createdAt)
      .at(-1),
  }));
  const found = problems({ files, complete, existing, issues, lib, capabilities });
  for (const problem of found) {
    core.error(problem);
  }
  if (found.length > 0) {
    core.setFailed("This pull request breaks the rules for extensions in CONTRIBUTING.md.");
    return;
  }
  for (const path of ["src/main.rs", ...DEPENDENCIES]) {
    if (files.some((file) => file.filename === path)) {
      core.notice(`Review ${path} by hand: this check doesn't read what the extension changed there.`);
    }
  }
  core.info("The new extension stays in its folder and is registered as expected.");
}
