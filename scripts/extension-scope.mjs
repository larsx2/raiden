export const APPROVED = "extension-approved";

const REGISTRATION = ["extensions/lib.rs", "capabilities/extensions.json", "src/main.rs"];
const DEPENDENCIES = [
  "extensions/Cargo.toml",
  "extensions/package.json",
  "Cargo.lock",
  "pnpm-lock.yaml",
];
const LIST = /extensions!\(([^)]*)\)/;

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

const sameExceptList = (base, head) => base.replace(LIST, "") === head.replace(LIST, "");

const canonical = (capability) =>
  JSON.stringify({ ...capability, permissions: [...(capability.permissions ?? [])].toSorted() });

const folderNamed = (body) => /^###\s*Folder\s*\n+\s*`?([\w-]+)`?\s*$/m.exec(body ?? "")?.[1];

export function problems({ files, complete, existing, issues, lib, capabilities }) {
  if (!complete) {
    return [
      "GitHub did not list every changed file, so this check can't see the whole pull request. Split it into smaller ones.",
    ];
  }
  const added = newExtensions(files, existing);
  if (added.length === 0) {
    return [];
  }
  if (added.length > 1) {
    return [`Add one extension per pull request. This one adds ${added.join(", ")}.`];
  }
  const [name] = added;
  const found = [];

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
    (issue) =>
      issue.labels.includes(APPROVED) && folderNamed(issue.body) === name && issue.local === true,
  );
  if (!approved) {
    found.push(
      `Link the approved proposal for ${name}: write "Closes #<number>" in the description, for an issue made with the Extension form whose Folder is ${name} and that a maintainer has labeled ${APPROVED}. Then run this check again.`,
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
  const { data: folders } = await github.rest.repos.getContent({
    owner,
    repo,
    path: "extensions",
    ref: pull.base.sha,
  });
  const existing = folders.filter((entry) => entry.type === "dir").map((entry) => entry.name);
  const complete = files.length === pull.changed_files;
  if (complete && newExtensions(files, existing).length === 0) {
    core.info("This pull request adds no extension.");
    return;
  }
  const linked = await github.graphql(
    `query($owner: String!, $repo: String!, $number: Int!) {
      repository(owner: $owner, name: $repo) {
        pullRequest(number: $number) {
          closingIssuesReferences(first: 10) {
            nodes { body repository { nameWithOwner } labels(first: 20) { nodes { name } } }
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
  }));
  const read = (path) =>
    Promise.all([
      text(github, owner, repo, path, pull.base.sha),
      text(github, owner, repo, path, pull.head.sha),
    ]).then(([base, head]) => ({ base, head }));
  const found = problems({
    files,
    complete,
    existing,
    issues,
    lib: await read("extensions/lib.rs"),
    capabilities: await read("capabilities/extensions.json"),
  });
  for (const problem of found) {
    core.error(problem);
  }
  if (found.length > 0) {
    core.setFailed("This pull request adds an extension outside its scope.");
    return;
  }
  if (files.some((file) => file.filename === "src/main.rs")) {
    core.notice("Review src/main.rs by hand: this check can't tell what the extension added there.");
  }
  core.info("The new extension stays in its folder and is registered as expected.");
}
