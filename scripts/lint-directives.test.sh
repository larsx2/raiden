#!/bin/sh
set -eu

script="$(cd "$(dirname "$0")" && pwd)/lint-directives.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0

expect() {
  rm -rf "$work/extensions"
  mkdir -p "$work/extensions/$(dirname "$2")"
  printf '%s\n' "$3" > "$work/extensions/$2"
  if sh "$script" "$work/extensions" > /dev/null; then
    result=pass
  else
    result=fail
  fi
  if [ "$result" = "$1" ]; then
    echo "ok: $1 $2 \"$3\""
  else
    echo "FAILED: expected $1 for $2 \"$3\"" >&2
    failures=$((failures + 1))
  fi
}

expect pass index.ts 'export const MODES = [];'
expect pass github/index.tsx 'const disabled = true;'
expect fail index.ts '// oxlint-disable-next-line no-restricted-imports'
expect fail index.ts '// oxlint-disable-line'
expect fail index.ts '/* oxlint-disable */'
expect fail index.ts '// eslint-disable-next-line no-restricted-imports'
expect fail index.ts 'import "x"; // eslint-disable-line'
expect fail index.ts '/* eslint-disable no-restricted-imports */'
expect fail index.ts '/*
  eslint-disable
*/'
expect fail github/pulls/view.tsx '{/* eslint-disable-next-line */}'
expect fail github/pulls.spec.ts '// oxlint-disable'
expect fail harness.js '// eslint-disable'
expect fail index.ts 'const note = "eslint-disable";'
expect pass node_modules/pkg/index.ts '/* eslint-disable */'
expect pass github/node_modules/pkg/index.js '// oxlint-disable'
expect pass github/pulls.fixture.json '{ "title": "eslint-disable" }'
expect pass lib.rs '// eslint-disable'

if sh "$script" "$work/missing" > /dev/null; then
  echo "FAILED: expected fail for a missing directory" >&2
  failures=$((failures + 1))
else
  echo "ok: fail for a missing directory"
fi

if [ "$failures" -ne 0 ]; then
  echo "$failures lint directive checks failed." >&2
  exit 1
fi
