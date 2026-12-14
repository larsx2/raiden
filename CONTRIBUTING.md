# Contributing

Thanks for helping with Raiden. This file covers how to build it, how changes are made, and what a
good change looks like. Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

## Set up

Raiden builds on macOS only. Install [mise](https://mise.jdx.dev) as the README describes, then:

```sh
mise trust
mise install
mise run setup
```

`mise run setup` installs the dependencies and turns on the repository's git hooks.

## Before you start

- **Every change goes through a pull request**, from everyone, maintainers included. Nobody pushes
  to `main`.
- **Agree on a feature before building it.** Open an issue first and wait until a maintainer says
  it's wanted. A pull request for a feature nobody agreed to may be closed. Fixes can go straight to
  a pull request.
- **Keep at most 3 pull requests open.** See one through before starting the next: a stack of open
  ones goes stale as `main` moves.
- Issues labeled `good first issue` are a good place to start.

## Make a change

- **Keep it small.** One change per pull request: a fix, one step of a feature, a rename. A large
  rename or move goes in its own pull request.
- **Stay current.** Rebase on `main` instead of merging it in:
  `git fetch origin main && git rebase origin/main`.
- **Check it.** `mise run lint` and `mise run test` must pass. The pre-push hook runs both, so a
  push that fails them never leaves your Mac. A push of tags alone skips the hook. `mise run test`
  includes the screens' behavior tests in WebKit.
- **Try it.** `mise run dev` runs a development copy beside the installed Raiden, on ⌥⇧Space.

## Write code

- **No comments.** Clear names, small functions and the pull request's description carry the why.
  Write one only when the code would be dangerous to change without it.
- **Tests come with the change.** A fix comes with a test that fails without it.
- **Nothing secret.** Never put API keys, tokens or personal data in code, tests or fixtures.

## Extensions

Core is what Raiden is with nothing else installed or signed in: search, the calculator, Clipboard
history, Settings, Ask AI, Fix grammar and Open in Terminal. An extension reads or acts on an
outside account or service through a tool the user installs, and does nothing until the user turns
it on. It is a mode, as in Vim: the user picks its row in search and presses Enter, and the screen
and the keys are the extension's until they leave. It builds its own screen, with no UI kit, and
meets core only at the contract in `extensions/frame.ts`.

**The boundary is for order, not safety.** An extension's code is compiled into Raiden and can do
anything core can, so review is the control. Extensions arrive by pull request like any change.
Pull Requests, in `extensions/github/`, is the example to follow.

**Propose it first**, with the Extension issue form, and build it only once a maintainer labels
the issue `extension-approved`. Its pull request says "Closes #<number>" for that issue and adds
that one extension and nothing else. A check refuses it otherwise. Editing the
issue after it is approved needs a new approval: a maintainer removes the label and adds it again.

**One folder holds all of it**, `extensions/<name>/`, which also names its Tauri plugin:

- `index.tsx`: exports `mode`, the `Mode` core hosts. Its `create` takes core's `Frame` and returns
  the `Screen` core drives.
- The screen's logic, views and `style.css`, such as `pulls.ts` and `PullsList.tsx`.
- `mod.rs`: the Rust module and its commands. `plugin.rs` is the Tauri plugin; the rest, such as
  `pulls.rs`, builds without Tauri.
- `scene.ts`: exports `scene`, the search row, fixture and fake commands the scene harness runs it
  with, and `window.ts` for what its scene adds to `window`.
- Its tests and fixtures, such as `pulls.test.ts`, `pulls.spec.ts` and `pulls.fixture.json`.

Core finds its mode and scene in the folder, and names its plugin after the folder. **Outside the
folder**, add each of these beside GitHub's. Tests fail while the first two are missing or the
plugin is never started:

- [ ] `extensions/lib.rs`: its name in `extensions!(...)`, which makes its module and registers its
  commands.
- [ ] `capabilities/extensions.json`: `"<name>:default"` in `permissions`, which only the main
  window gets.
- [ ] `src/main.rs`: `.plugin(raiden_extensions::<name>::init(...))`, handed what it needs from the
  app, and its search row in `apps`, whose `path` is the mode's `id`.
- [ ] `extensions/Cargo.toml` or `extensions/package.json`: any new dependency, with Rust ones only
  the plugin uses behind the `tauri` feature.

An extension can't have settings of its own yet: Pull Requests' `pull_requests` and `pinned_repos`
are core settings, in `core/src/settings.rs` and `src/settings.rs`.

**Rules.** Lint, tests and review hold extensions to these:

- **Nothing from Tauri or `ui/`.** Lint refuses both imports, and a test refuses `__TAURI`. Reach
  core only through the frame's methods. Its `call` reaches only the extension's own plugin, by the
  command's bare name, such as `call("view")`, and `openLink` and `copyText` open a link and copy
  text. This keeps an extension in order; review is still what keeps it safe.
- **No lint-disable comments** under `extensions/`. Change the rule in `.oxlintrc.json`, where
  review sees it.
- **Commands are private and listed once**, in `mod.rs`'s `commands!`, which makes both the handler
  and `COMMANDS`. Call each one as `call("<command>")`, with its name written out: tests fail when
  the screen calls a command that isn't listed, or never calls one that is.
- **Its own attachment kind.** What the mode hands Ask AI carries its `attachmentKind`. Anything
  attached turns web search off for that conversation, so text from an outside account can't lead
  the AI to send it to the web.
- **Text stays text.** Show what a service returns through JSX, which Solid escapes. A test
  refuses `innerHTML` and the like under `extensions/`.
- **No hidden files or Markdown** under `extensions/`, so no extension brings instructions for AI
  agents. Those belong in the root `AGENTS.md`, where review sees them. Both a test and the check on
  pull requests refuse them.
- **Styles live in its `style.css`**, which `index.tsx` imports. `ui/src/style.css` is core's.
- **Tests come with it:** Rust tests that run without Tauri
  (`mise x -- cargo test -p raiden-extensions --features tauri`), unit tests in `*.test.ts` against a fake `Frame`,
  and scene specs in `*.spec.ts` that open `/scene.html?fixture=<fixture>` at `SCENE_TIME` from
  `extensions/harness.ts`.
- **Review what it runs.** Look at every program an extension starts and the arguments it passes,
  as with `gh` and `curl` in `extensions/github/plugin.rs`.

**Check it** with `mise run lint` and `mise run test`, which cover `extensions/`, and try it with
`mise run dev`.

## AI

AI tools are welcome here, and Raiden is built with plenty of help from them. A person still
answers for every change:

- **Understand what you send.** You must be able to explain every line of your pull request, and how
  it fits the rest of Raiden, without asking an AI.
- **Write to people yourself.** Write the pull request description and your replies to reviewers in
  your own words. If you quote an AI, put it in a quote block and say so.
- **Say which tool you used**, such as Claude Code or Codex, in the pull request.
- **No pull requests from agents running on their own.** A person reviews the work before it is
  opened, and answers for it afterward.

## Commit messages

[Conventional commits](https://www.conventionalcommits.org), with the part of Raiden as the scope:

| Scope | Covers |
| --- | --- |
| `app` | The native side in `src/` |
| `ui` | The screens in `ui/` |
| `core` | Search, settings, answers and the rest in `core/` |
| `extensions` | Extensions, one folder each in `extensions/` (see [Extensions](#extensions)) |

The type is `feat`, `fix`, `refactor`, `test`, `docs`, `style`, `ci` or `chore`, and the title
says what changed in under 72 characters. The why goes in the pull request's description:

```
feat(extensions): Tab and Shift Tab switch Pull Requests tabs
fix(core): skip clipboard items marked concealed
docs: explain the development copy
```

Leave out the scope for changes to the whole repository.

## Pull requests

- Pull requests are squashed into one commit when merged, and the pull request's title becomes that
  commit's message, so write the title the same way. A check fails a pull request whose title
  isn't a conventional commit title under 72 characters, and passes again once you edit the title.
- Fill in the template: what changed and why, how you tested it, and the AI tool you used.
- Include a screenshot or a short recording for anything you can see.
- CI runs lint and tests on macOS, and must pass.
- The project's owner, larsx2, approves every pull request from someone else before it merges, as
  [CODEOWNERS](.github/CODEOWNERS) and the rules on `main` require. Every review comment gets
  resolved, and a push after approval needs a new approval. The owner may merge their own pull
  requests once the build passes.

## Releases

Pushing a version tag starts the `release` workflow. One job checks that CI passed on `main` for the
tagged commit, waiting for it if it is still running, and another builds Raiden.app at the same
time. Neither holds any secrets. A third job, which runs no build code and starts only once both
pass, signs the app with the Developer ID certificate, has Apple notarize the app and its disk
image, and publishes `Raiden-arm64.dmg` and its SHA-256 checksum as a GitHub release. It publishes
only a release it made itself, holding exactly the files it built, and only if GitHub locks the
release once it is published. Otherwise it deletes the release and fails, and since a locked
release's version can't be used again, a release caught this way needs a new version number. Turn on
"Enable release immutability" in Settings, General, Releases before the first tag. Collaborators can
still edit a release's notes. A last job, which runs even when an earlier one fails or is cancelled,
deletes any release on the tag that the workflow didn't make and check. Only a force-cancelled run
skips it, and a re-run only reports a release it didn't make, so check who published it. GitHub
can't publish a release only if its files are unchanged, so a file a collaborator swaps into the
draft in the moment before it is published stays up until the workflow deletes it, seconds later.
The notes list the `feat` and `fix` commits since the previous release.

To release:

1. Set `version` in `Cargo.toml` and run `mise x -- cargo check`, so `Cargo.lock` follows.
2. Open a pull request titled `chore: release 0.2.0` and merge it into `main`.
3. Tag the merged commit and push the tag:
   `git fetch origin main && git tag -a v0.2.0 -m "Raiden 0.2.0" origin/main && git push origin v0.2.0`.

A tag must be on `main` and match the version in `Cargo.toml`, or nothing is signed or published. A
tag with a hyphen, such as `v0.2.0-beta.1`, makes a prerelease. Running the workflow by hand on
`main` from the Actions tab builds, signs and notarizes without publishing, and keeps the download
for 7 days.

### Signing set-up

The workflow reads these secrets from the `release` environment, in the repository's Settings under
Environments. Its deployment rules let only the `main` branch and tags matching `v*` use it, and a
tag ruleset on `v*`, under Settings, Rules, lets only admins create, move or delete those tags. A
workflow on any other branch or tag can't read the secrets:

| Secret | Holds |
| --- | --- |
| `DEVELOPER_ID_CERTIFICATE` | The Developer ID Application certificate and its private key, exported from Keychain Access as a `.p12` file, in base64: `base64 -i raiden.p12 \| pbcopy` |
| `DEVELOPER_ID_CERTIFICATE_PASSWORD` | The password chosen when exporting the `.p12` file. Make it long and random: GitHub blanks any job output that contains a secret |
| `NOTARY_KEY` | The contents of an App Store Connect API key (`AuthKey_….p8`), made in App Store Connect under Users and Access, Integrations, with the Developer role |
| `NOTARY_KEY_ID` | That key's ID |
| `NOTARY_ISSUER` | The Issuer ID shown above the key list |

`mise run release` makes the same download on a Mac. It signs with the Developer ID Application
certificate in your keychain, and notarizes with the login saved by
`xcrun notarytool store-credentials raiden`. The download lands in `target/dist/`. Set
`RAIDEN_SIGNING_IDENTITY` to choose among several certificates, and `RAIDEN_NOTARY_PROFILE` to use a
login saved under another name.

## Security

Report security problems privately, as [SECURITY.md](SECURITY.md) explains, never in an issue.
