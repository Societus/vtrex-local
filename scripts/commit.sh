#!/usr/bin/env bash
# commit.sh - headless-safe commit helper.
#
# Why it exists: the dev boxes carry commit.gpgsign=true in the global
# config, and headless pinentry fails with
#   "fatal: failed to write commit object"
# This wrapper commits unsigned by default (repo convention: workers
# never sign; the operator signs manually when he wants). It enforces
# the message rules, never pushes, and works from any repo directory.
#
# Hard rules:
#   - subject required, <= 72 chars
#   - any "Co-Authored-By" trailer is rejected (repo rule: never)
#   - this script never pushes; publishing stays a human decision
# Soft check:
#   - warns when the subject is not conventional-commit format
#     type(scope)!: description, which every commit here uses
#
# Usage:
#   commit.sh "Subject" ["Body"]                     commit what is staged
#   commit.sh -a PATH... -- "Subject" ["Body"]       git add PATH... then commit
#
# Options:
#   -a, --add PATH...  stage the given paths first; requires "--" before
#                      subject/body so the path list is unambiguous
#   -A, --amend        amend the previous commit (same message rules)
#       --sign         do not override commit.gpgsign (use global config)
#   -h, --help         this help
#
# Examples:
#   commit.sh "docs: clarify the verify gate"
#   commit.sh -a README.md docs/vtrex-docs.md -- "docs: reword quick start"
#   commit.sh -a src/config.rs -A -- "fix(config): cross-platform path check"

set -euo pipefail

prog=$(basename "$0")

die() { printf '%s: %s\n' "$prog" "$1" >&2; exit "${2:-1}"; }

usage() {
  sed -n '2,33p' "$0" | sed 's/^# \{0,1\}//' | sed "s/commit\.sh/$prog/g"
  exit "${1:-0}"
}

add_paths=()
positional=()
amend=0
sign=0
ADDING=0
DASHDASH_SEEN=0

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) usage 0 ;;
    -a|--add)
      ADDING=1
      shift
      while [ $# -gt 0 ] && [ "$1" != "--" ] && [ "${1#-}" = "$1" ]; do
        add_paths+=("$1")
        shift
      done
      continue
      ;;
    -A|--amend) amend=1; shift ;;
    --sign)    sign=1;  shift ;;
    --)
      DASHDASH_SEEN=1
      shift
      while [ $# -gt 0 ]; do positional+=("$1"); shift; done
      continue
      ;;
    -*) die "unknown option '$1' (see --help)" 2 ;;
    *)  positional+=("$1"); shift ;;
  esac
done

if [ "$ADDING" -eq 1 ]; then
  [ "$DASHDASH_SEEN" -eq 1 ] || die "-a requires '--' to separate paths from subject/body" 2
  [ "${#add_paths[@]}" -ge 1 ] || die "-a was given no paths" 2
fi

[ "${#positional[@]}" -ge 1 ] || { usage 2 >&2 || true; die "subject required" 2; }

subject=${positional[0]}
body=${positional[1]:-}

[ -n "$subject" ] || die "empty subject" 2
[ "${#subject}" -le 72 ] || die "subject too long: ${#subject} > 72 chars" 2
# Line-anchored: a real trailer is a line starting with the token.
# Prose mentions of the rule (like this header) are not trailers.
if printf '%s\n%s' "$subject" "$body" | grep -qiE '^[[:space:]]*co-authored-by[[:space:]]*:'; then
  die "Co-Authored-By trailer lines are never allowed in this repo" 2
fi
if printf '%s' "$subject" | grep -q '…'; then
  die "subject contains an ellipsis: looks like pasted example text; write the real message" 2
fi
if ! printf '%s' "$subject" | grep -qE '^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert|spec)(\([A-Za-z0-9._,-]+\))?!?: .+'; then
  printf '%s: warning: subject is not conventional-commit format (type(scope)!: description)\n' "$prog" >&2
fi

git rev-parse --is-inside-work-tree >/dev/null 2>&1 || die "not inside a git work tree" 2

if [ "${#add_paths[@]}" -gt 0 ]; then
  git add -- "${add_paths[@]}"
fi

if [ "$amend" -eq 0 ]; then
  if git diff --cached --quiet; then
    die "nothing staged: use -a PATHS -- 'subject' or git add first" 1
  fi
fi

margs=(-m "$subject")
[ -n "$body" ] && margs+=(-m "$body")
amend_args=()
[ "$amend" -eq 1 ] && amend_args+=(--amend)

if [ "$sign" -eq 1 ]; then
  git commit ${amend_args[@]+"${amend_args[@]}"} "${margs[@]}"
else
  git -c commit.gpgsign=false commit ${amend_args[@]+"${amend_args[@]}"} "${margs[@]}"
fi

echo "committed: $(git log --oneline -1)"
ahead=$(git rev-list --count '@{u}..HEAD' 2>/dev/null || echo '?')
echo "ahead of upstream by $ahead (pushing is a human decision; this script never pushes)"