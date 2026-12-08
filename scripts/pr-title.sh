#!/bin/sh
set -eu

title="${1?usage: pr-title.sh <title>}"
types='feat|fix|refactor|test|docs|style|ci|chore'
scopes='app|ui|core|extensions'

if [ "$(printf '%s' "$title" | wc -l)" -ne 0 ] ||
  ! printf '%s\n' "$title" | grep -Eq "^($types)(\(($scopes)\))?!?: [^ ]"; then
  echo "::error::The title is not a conventional commit title, such as \"fix(ui): the calculator does everyday sums exactly\". CONTRIBUTING.md lists the types and scopes."
  exit 1
fi
length="$(printf '%s' "$title" | LC_ALL=C tr -d '\200-\277' | wc -c | tr -d ' ')"
if [ "$length" -ge 72 ]; then
  echo "::error::The title is $length characters long. Keep it under 72."
  exit 1
fi
echo "The title is a conventional commit title under 72 characters."
