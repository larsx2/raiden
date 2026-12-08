#!/bin/sh
set -eu

dir="${1:-extensions}"
if [ ! -d "$dir" ]; then
  echo "::error::$dir is not a directory."
  exit 1
fi
found="$(find "$dir" -name node_modules -prune -o -type f \
  \( -name '*.ts' -o -name '*.tsx' -o -name '*.js' -o -name '*.jsx' \
  -o -name '*.mts' -o -name '*.cts' -o -name '*.mjs' -o -name '*.cjs' \) \
  -exec grep -nE '(eslint|oxlint)-disable' /dev/null {} + || true)"
if [ -n "$found" ]; then
  printf '%s\n' "$found"
  echo "::error::Code under $dir may not turn lint rules off. Change the rule in .oxlintrc.json instead, where review sees it."
  exit 1
fi
echo "No lint rule is turned off under $dir."
