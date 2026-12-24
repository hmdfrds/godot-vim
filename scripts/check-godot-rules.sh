#!/usr/bin/env bash
#
# Check that the Godot functions godot-vim's typing rules follow are the
# ones they were checked against:
#
#   ./scripts/check-godot-rules.sh --godot-src DIR TAG          check TAG
#   ./scripts/check-godot-rules.sh --godot-src DIR --store TAG  store TAG
#
# DIR is a clone of godotengine/godot (GODOT_SRC works in place of
# --godot-src). Each function listed in scripts/godot-rules.txt is hashed
# at TAG: its body from the signature line to the first line holding only
# "}", md5, 12 hex digits. A tag with stored hashes must match them; a tag
# without them is compared with the newest stored tag before it. Pre-release
# tags are not in godotengine/godot, so the file maps them to their commit.
#
# Exit 0: every hash as stored; 1: a function changed (the output names it
# and the steps to run before --store); 2: the check could not run.
set -euo pipefail
REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
DATA="$REPO/scripts/godot-rules.txt"
CASES="$REPO/scripts/godot-suite/cases.jsonl"

SRC=${GODOT_SRC:-}; STORE=0; TAG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --godot-src) SRC="$2"; shift ;;
    --store) STORE=1 ;;
    -h|--help) sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "unknown argument: $1" >&2; exit 2 ;;
    *) [ -z "$TAG" ] || { echo "one TAG only" >&2; exit 2; }; TAG="$1" ;;
  esac
  shift
done
die() { echo "check-godot-rules: $*" >&2; exit 2; }
[ -n "$TAG" ] || die "no TAG (see --help)"
[ -n "$SRC" ] || die "no Godot clone: pass --godot-src DIR or set GODOT_SRC"
git -C "$SRC" rev-parse --git-dir >/dev/null 2>&1 || die "$SRC is not a git clone"

ref=$(awk -v t="$TAG" '$1 == "ref" && $2 == t { print $3 }' "$DATA")
[ -n "$ref" ] || ref="$TAG"
git -C "$SRC" rev-parse -q --verify "$ref^{commit}" >/dev/null \
  || die "$SRC has no $ref: git -C $SRC fetch origin tag $TAG (or the commit of a pre-release)"

# body FILE FUNCTION: the function's text at $ref, empty when absent.
body() {
  git -C "$SRC" show "$ref:$1" 2>/dev/null | awk -v fn="$2" '
    BEGIN { n = split(fn, part, "::"); ctor = n == 2 && part[1] == part[2] }
    done { next }
    !on && index($0, fn "(") && $0 ~ /^[A-Za-z_]/ {
      head = substr($0, 1, index($0, fn "(") - 1)
      # A constructor has no return type before its name.
      if (head ~ /^[A-Za-z0-9_:<>*&, ]*[ *&]$/ || (ctor && head == "")) on = 1
    }
    on { print }
    on && $0 == "}" { done = 1 }'
}

declare -A now
names=()
while read -r kind path fn; do
  [ "$kind" = fn ] || continue
  text=""
  for p in ${path//|/ }; do
    text=$(body "$p" "$fn")
    [ -z "$text" ] || break
  done
  [ -n "$text" ] || die "$fn not found at $TAG in ${path//|/ or }"
  now[$fn]=$(printf '%s\n' "$text" | md5sum | cut -c1-12)
  names+=("$fn")
done < "$DATA"
[ ${#names[@]} -gt 0 ] || die "no fn lines in $DATA"

if [ "$STORE" = 1 ]; then
  tmp=$(mktemp "$DATA.XXXXXX")
  awk -v t="$TAG" '!($1 == "hash" && $2 == t)' "$DATA" > "$tmp"
  for fn in "${names[@]}"; do echo "hash $TAG $fn ${now[$fn]}"; done >> "$tmp"
  mv "$tmp" "$DATA"
  echo "stored ${#names[@]} hashes for $TAG"
  exit 0
fi

base="$TAG"
if ! awk -v t="$TAG" '$1 == "hash" && $2 == t { f = 1 } END { exit !f }' "$DATA"; then
  stored=$(awk '$1 == "hash" { print $2 }' "$DATA" | sort -uV)
  [ -n "$stored" ] || die "no stored hashes in $DATA"
  base=$(printf '%s\n%s\n' "$stored" "$TAG" | sort -V | awk -v t="$TAG" '$0 == t { print prev; exit } { prev = $0 }')
  [ -n "$base" ] || base=$(printf '%s\n' "$stored" | tail -n1)
  echo "$TAG has no stored hashes: comparing with $base"
fi

changed=()
for fn in "${names[@]}"; do
  want=$(awk -v t="$base" -v f="$fn" '$1 == "hash" && $2 == t && $3 == f { print $4 }' "$DATA")
  if [ "$want" != "${now[$fn]}" ]; then
    changed+=("$fn")
    echo "CHANGED: $fn at $TAG (${now[$fn]}, stored for $base: ${want:-none})"
  fi
done

if [ ${#changed[@]} -eq 0 ]; then
  echo "OK: ${#names[@]} functions at $TAG as stored for $base."
  [ "$base" = "$TAG" ] || echo "Store them with: $0 --godot-src $SRC --store $TAG"
  exit 0
fi
rows=$(grep -o '"id": "rp-[^"]*"' "$CASES" | cut -d'"' -f4 | paste -sd, - || true)
cat <<EOF

${#changed[@]} rule function(s) changed at $TAG. Before storing its hashes, on
a Godot $TAG binary BIN:
  1. read each change and port it to src/bridge/godot_rules.rs or the
     mock's typing model (src/testing/mock_text_edit/godot_types.rs);
     for InputMap::get_builtins, put a new text key in the list of
     godots_text_keys_are_noted_in_insert (src/controller/route.rs) and
     give it a macro row, and put a new action that acts in a script in
     COMMAND_ACTIONS or TYPING_ACTIONS (src/controller/bindings.rs);
  2. re-record the corpus: scripts/godot-suite.sh --godot BIN --corpus,
     then run cargo test (the corpus replay must stay green);
  3. run the rp- rows: scripts/godot-suite.sh --godot BIN --only $rows
  4. store: $0 --godot-src $SRC --store $TAG
EOF
exit 1
