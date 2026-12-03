#!/bin/sh
set -eu

script="$(cd "$(dirname "$0")" && pwd)/pr-title.sh"
failures=0

expect() {
  if sh "$script" "$2" > /dev/null; then
    result=pass
  else
    result=fail
  fi
  if [ "$result" = "$1" ]; then
    echo "ok: $1 \"$2\""
  else
    echo "FAILED: expected $1 for \"$2\"" >&2
    failures=$((failures + 1))
  fi
}

seventy_one="fix: $(printf '%66s' '' | tr ' ' a)"

expect pass 'fix(ui): the calculator does everyday sums exactly'
expect pass 'feat(app): Raiden starts at login'
expect pass 'refactor(core): split the search index'
expect pass 'feat(extensions): Pull Requests lists drafts last'
expect pass 'docs: explain the development copy'
expect pass 'chore: release 0.2.0'
expect pass 'feat(core)!: settings move to a new file'
expect pass "$seventy_one"
expect pass 'feat: Space and ⌘Y preview the selected file with Quick Look in a panel'
expect fail 'Search the text inside files'
expect fail 'feature: search the text inside files'
expect fail 'Fix: the calculator does everyday sums'
expect fail 'fix(release): the tag matches the version'
expect fail 'fix(): the calculator does everyday sums'
expect fail 'fix:the calculator does everyday sums'
expect fail 'fix: '
expect fail 'fix:  the calculator does everyday sums'
expect fail ' fix: the calculator does everyday sums'
expect fail ''
expect fail "${seventy_one}a"
expect fail 'feat: search files with Raiden'"'"'s own name index, kept current through FSEvents'
expect fail 'Add a search view
fix: the calculator does everyday sums'

if [ "$failures" -ne 0 ]; then
  echo "$failures pull request title checks failed." >&2
  exit 1
fi
