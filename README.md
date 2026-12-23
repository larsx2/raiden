<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/raiden-logo-dark.svg">
    <img src="assets/raiden-logo-light.svg" alt="Raiden" width="220">
  </picture>
</p>

<p align="center">
  A keyboard-first, extensible macOS launcher for developers. Its AI runs on your existing
  subscriptions.
</p>

<p align="center">
  <a href="assets/screenshots/search-dark.jpg"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/search-dark.jpg">
    <img src="assets/screenshots/search-light.jpg" alt="Raiden searching for “notes”: the Notes app, two files, a folder and Ask AI" width="100%">
  </picture></a>
</p>

---

Press a hotkey, type a few letters, press Enter. Raiden opens apps and files, keeps what you copied,
lists your pull requests, opens folders in your terminal, and answers your questions, all without
leaving the keyboard.

> **Status: alpha.** Raiden works day to day, but expect rough edges, and features and settings may
> still change. It runs only on macOS.

## Contents

- [What it does](#what-it-does)
- [Requirements](#requirements)
- [Install](#install)
- [First run](#first-run)
- [Keys](#keys)
- [AI answers](#ai-answers)
- [Settings](#settings)
- [Privacy and security](#privacy-and-security)
- [Update and uninstall](#update-and-uninstall)
- [Develop](#develop)
- [Contributing](#contributing)
- [License](#license)

## What it does

- **Search.** Apps, settings, Raiden's own commands and, from 3 letters on, files in your home
  folder. Raiden keeps its own index of file names, so a new file shows within a second, and asks
  Spotlight about folders it can't read. Results learn from what you pick.
- **Ask AI.** Press <kbd>Tab</kbd> to turn what you typed into a question. Raiden answers as a chat,
  with colored code blocks and follow-ups. Nothing from your screen goes with your question. Paste
  the answer straight back into the app you came from.
- **Clipboard history.** <kbd>⌃⌥V</kbd> shows the last 7 days of text, links, files and images you
  copied. Password managers' items and anything that looks like a key or token are never kept.
- **Fix grammar.** Corrects the selected text in place, in any app where you can edit it, using
  Claude Code.
- **Pull Requests.** Your open pull requests across your repositories and organizations, with
  checks, conflicts and size, read through your own `gh`.
- **Open in Terminal.** <kbd>⌘⇧T</kbd> opens a folder in Ghostty, iTerm2, Kitty, Alacritty, Warp,
  Rex, Tern or Terminal.
- **Vim keys**, if you want them: <kbd>j</kbd>/<kbd>k</kbd>, <kbd>gg</kbd>/<kbd>G</kbd>,
  <kbd>⌃D</kbd>/<kbd>⌃U</kbd>, <kbd>gt</kbd>/<kbd>gT</kbd>.
- **Two sizes.** <kbd>⌘⇧E</kbd> switches between compact and expanded, and Raiden remembers it.

<p align="center">
  <a href="assets/screenshots/ask-dark.jpg"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/ask-dark.jpg">
    <img src="assets/screenshots/ask-light.jpg" alt="An AI answer with a code block, ready to paste into Zed" width="100%">
  </picture></a>
</p>

<p align="center">
  <a href="assets/screenshots/clipboard-dark.jpg"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/clipboard-dark.jpg">
    <img src="assets/screenshots/clipboard-light.jpg" alt="Clipboard history with text, a link, an image and a file" width="100%">
  </picture></a>
</p>

<p align="center">
  <a href="assets/screenshots/pulls-dark.jpg"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/pulls-dark.jpg">
    <img src="assets/screenshots/pulls-light.jpg" alt="Open pull requests with their checks" width="100%">
  </picture></a>
</p>

<p align="center">
  <a href="assets/screenshots/settings-dark.jpg"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/settings-dark.jpg">
    <img src="assets/screenshots/settings-light.jpg" alt="Settings: hotkeys, open at login, terminal, Vim keys and where answers come from" width="100%">
  </picture></a>
</p>

## Requirements

- macOS. Raiden is built and tested on macOS 15 (Sequoia) on Apple silicon. The download is for
  Apple silicon only.

To build from source you also need:

- Xcode Command Line Tools: `xcode-select --install`
- [Homebrew](https://brew.sh), to install mise.
- [mise](https://mise.jdx.dev), which installs the exact Rust, Node and pnpm versions Raiden builds
  with. Install it and hook it into your shell once:

  ```sh
  brew install mise
  echo 'eval "$(mise activate zsh)"' >> ~/.zshrc
  exec zsh
  ```

Optional, for the features that use them:

- [Claude Code](https://docs.anthropic.com/en/docs/claude-code) or
  [Codex](https://github.com/openai/codex), signed in, for Ask AI. Fix grammar uses Claude Code.
- [GitHub CLI](https://cli.github.com), signed in with `gh auth login`, for Pull Requests.

## Install

### Download

Download `Raiden-arm64.dmg` from the
[latest release](https://github.com/larsx2/raiden/releases/latest), open it, drag Raiden to
Applications, eject the disk image, and open Raiden from Applications. It is signed with a Developer
ID and notarized by Apple, so it opens like any other app.

### Build from source

```sh
git clone https://github.com/larsx2/raiden.git
cd raiden
mise trust
mise install
mise run install
```

`mise run install` builds `Raiden.app`, copies it to `~/Applications`, links the `raiden` command into
`~/.local/bin`, and starts it. The first build takes a few minutes; later ones are much faster. If
`~/.local/bin` isn't on your `PATH` yet, add it so the `raiden` command works:
`echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc`.

The app is signed with a certificate made on your Mac, called "Raiden Local" and kept in its own
keychain (`~/Library/Keychains/raiden-signing.keychain-db`). It never leaves your Mac, needs no
Apple developer account, and lets macOS remember Raiden's permissions from one build to the next.

To build the app without installing it, run `mise run bundle`. It ends up in
`target/release/bundle/macos/Raiden.app`.

## First run

1. Press <kbd>⌥Space</kbd>. Raiden opens over whatever you were doing.
2. When macOS asks, allow Raiden in **System Settings → Privacy & Security → Accessibility**. Raiden
   needs it to paste answers into the front app and to fix grammar in the text you selected.
3. Raiden starts itself when you log in, and restarts if it crashes. Turn that off with **Open at
   login** in Raiden's Settings whenever you like.

To open Raiden with <kbd>⌘Space</kbd>, first turn off Spotlight's shortcut in **System Settings →
Keyboard → Keyboard Shortcuts → Spotlight**, then set `hotkey = "⌘Space"` (see
[Settings](#settings)).

## Keys

| Key | Does |
| --- | --- |
| <kbd>⌥Space</kbd> | Open or close Raiden (change it in Settings) |
| <kbd>↵</kbd> | Open the selected result |
| <kbd>⌘↵</kbd> | Show the selected file in Finder |
| <kbd>Tab</kbd> | Ask AI about what you typed |
| <kbd>⌘K</kbd> | Every action for the selected item |
| <kbd>⌘,</kbd> | Settings |
| <kbd>⌃⌥V</kbd> | Clipboard history |
| <kbd>⌘⇧T</kbd> | Open the selected folder, or a file's folder, in your terminal |
| <kbd>⌘⇧F</kbd> | Let Raiden search Desktop, Documents, Downloads and iCloud Drive |
| <kbd>⌘⇧E</kbd> | Expand or shrink the window |
| <kbd>↑</kbd> <kbd>↓</kbd>, <kbd>⌃N</kbd> <kbd>⌃P</kbd>, <kbd>⌃J</kbd> <kbd>⌃K</kbd> | Move through the list |
| <kbd>Esc</kbd> | Clear what you typed, go back, then close |

Inside Pull Requests, <kbd>Tab</kbd> and <kbd>⇧Tab</kbd> switch between All, Failing, Ready and
Drafts. Lists stop at their first and last row rather than wrapping around.

## AI answers

Raiden uses the Claude and ChatGPT subscriptions you already pay for. No API keys, no extra bill.

- **Claude** answers through Claude Code, and **ChatGPT** through Codex, each as already signed in
  on your Mac. Choose one in Settings, or with `ai = "claude"` or `ai = "chatgpt"`.
- Raiden talks to them through their open-source ACP adapters
  ([claude-agent-acp](https://www.npmjs.com/package/@agentclientprotocol/claude-agent-acp) and
  [codex-acp](https://www.npmjs.com/package/@agentclientprotocol/codex-acp)), installed on first
  use from the pinned lockfiles in `adapters/`.
- `effort = "low"` (the default), `"medium"` or `"high"` trades speed for depth.

## Settings

Settings live in `~/.config/raiden/raiden.toml`. Raiden creates the file with every setting
commented out at its default, and applies a saved change within a second. The Settings command
(<kbd>⌘,</kbd>) changes the common ones from inside Raiden and keeps your comments.

```toml
hotkey = "⌥Space"
clipboard_hotkey = "⌃⌥V"
ai = "claude"
effort = "low"
terminal = "ghostty"
vim = false
pinned_repos = ["owner/repo"]
```

| Setting | What it does |
| --- | --- |
| `hotkey` | The keys that open Raiden, such as `"⌃⌥Space"` or `"Control+Option+Space"` |
| `clipboard_hotkey` | The keys that open Clipboard history |
| `ai` | `"claude"` or `"chatgpt"` |
| `effort` | `"low"`, `"medium"` or `"high"` |
| `terminal` | `"ghostty"`, `"iterm"`, `"kitty"`, `"alacritty"`, `"warp"`, `"rex"`, `"tern"` or `"terminal"`. Left out, Raiden uses the first one installed |
| `vim` | `true` turns on Vim keys |
| `pinned_repos` | Repositories offered as quick filters in Pull Requests |
| `pull_requests` | Whether Pull Requests may read your pull requests through `gh`; Continue sets it |

A setting Raiden can't use is noted in `~/Library/Logs/raiden/settings.log`, and Raiden keeps what
it had.

## Privacy and security

- **Your AI sign-ins stay with their tools.** Raiden never reads, copies or stores Claude Code's or
  Codex's credentials, and starts them without `ANTHROPIC_API_KEY` or `OPENAI_API_KEY`.
- **Secrets are hidden before anything is sent.** API keys, tokens and passwords found in your
  question or its context are replaced before it reaches the AI, and before it is saved.
- **Your GitHub token stays with `gh`.** Pull Requests only reads, refuses any request that could
  change something, and lists nothing until you press Continue.
- **No images from the internet.** Raiden's screens load nothing remote. Your GitHub avatar is
  fetched once a week with `curl` and kept on your Mac.
- **File names only, and only where you allow.** Raiden indexes file names, never what's inside.
  It doesn't open Desktop, Documents, Downloads or iCloud Drive until you allow them with
  <kbd>⌘⇧F</kbd>, so macOS never asks on its own.
- **Your data stays local.** Clipboard history, the file index, answers and caches live in
  `~/Library/Application Support/raiden`, readable only by you.

## Update and uninstall

A downloaded copy in Applications checks GitHub for a new stable release about every six hours.
Raiden remembers the result between launches, checks after waking if overdue and retries after
30 minutes if it couldn't connect. When an update is available, **Upgrade Raiden** appears first
in Suggestions. Press
<kbd>Enter</kbd> to read the release notes, then <kbd>Enter</kbd> again to **Upgrade and Restart**
or <kbd>Esc</kbd> to wait. Raiden checks the download and the developer's signature before
replacing the app.

You can also search for **Upgrade Raiden** and choose **Check Again**. If your copy doesn't have
that command, download the [latest release](https://github.com/larsx2/raiden/releases/latest),
quit Raiden with `pkill -x Raiden`, replace it in Applications and open it again.

To update a Raiden you built, pull and install again:

```sh
git pull
mise install
mise run install
```

To uninstall a downloaded Raiden, stop it, remove the file that starts it at login, and remove the
app:

```sh
launchctl bootout "gui/$(id -u)/com.larsx2.raiden.agent" 2>/dev/null; pkill -x Raiden
rm -f ~/Library/LaunchAgents/com.larsx2.raiden.agent.plist
rm -rf /Applications/Raiden.app
```

To uninstall a Raiden you built, run `mise run uninstall`. It quits Raiden, removes the file that
starts it at login, and removes the app and the `raiden` command.

Either way, your settings and history stay. To remove them too:

```sh
rm -rf ~/.config/raiden ~/Library/Application\ Support/raiden ~/Library/Logs/raiden
```

If you built Raiden, also remove its development copy's data and its signing keychain:

```sh
rm -rf ~/.raiden-dev
security delete-keychain ~/Library/Keychains/raiden-signing.keychain-db
```

## Develop

```sh
mise run dev     # run Raiden from source with live reload of the screens
mise run test    # unit tests, and the screens' behavior in WebKit
mise run lint    # lint, format check and type check
mise run fmt     # format everything
mise run release # a signed, notarized download (see CONTRIBUTING.md)
```

`mise run dev` runs a separate development copy that opens with <kbd>⌥⇧Space</kbd> (Clipboard history
on <kbd>⌃⌥⇧V</kbd>) and keeps its settings and data in `~/.raiden-dev`, so it can run beside the
installed Raiden.

Raiden is a [Tauri 2](https://tauri.app) app: the native side is Rust in `src/`, the screens are
[Solid](https://www.solidjs.com) in `ui/`, and `core/` holds most of what isn't drawing (search,
settings, answers), with no macOS code, so it tests anywhere. Search runs as WebAssembly built from
`core/`. Optional features such as Pull Requests live in `extensions/`, one folder each.

`raiden probe speed` reports how fast the installed Raiden opens, responds to keys and scrolls, and
how much memory it uses at rest, against its limits. `raiden probe files` does the same for file
search: how fast it answers, how soon a new file shows, how much it uses at rest, and whether the
index matches the disk.

## Contributing

Bugs, ideas and questions are welcome in [Issues](https://github.com/larsx2/raiden/issues), and
pull requests too: [CONTRIBUTING.md](CONTRIBUTING.md) explains how changes are made. Everyone
taking part follows the [code of conduct](CODE_OF_CONDUCT.md), and security problems are reported
privately, as [SECURITY.md](SECURITY.md) explains.

## License

[MIT](LICENSE). The Kitty, Alacritty and Warp icons in `ui/src/terminal-icons/` belong to their
projects and are shown only to name those terminals.
