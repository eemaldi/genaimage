#!/usr/bin/env bash
# Set an issue's Status on the GenAImage Roadmap project board.
# Usage: board.sh <issue> <Backlog|Ready|In progress|In review|Done>
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <issue> <Backlog|Ready|In progress|In review|Done>" >&2
  exit 64
fi
issue=$1 status=$2
project=PVT_kwHOBNvNRc4Bs1Ot
field=PVTSSF_lAHOBNvNRc4Bs1OtzhrBd18
declare -A option=([Backlog]=38549ea7 [Ready]=12e14b1f ["In progress"]=c69f6f0a ["In review"]=4daad3f3 [Done]=3022d4bf)
if [ -z "${option[$status]:-}" ]; then
  echo "unknown status: $status" >&2
  exit 64
fi

item=$(gh project item-list 2 --owner eemaldi --format json -L 500 \
  --jq ".items[] | select(.content.number == $issue) | .id")
if [ -z "$item" ]; then
  echo "#$issue is not on the board." >&2
  exit 2
fi
gh project item-edit --project-id "$project" --id "$item" --field-id "$field" \
  --single-select-option-id "${option[$status]}" >/dev/null
echo "#$issue -> $status"
