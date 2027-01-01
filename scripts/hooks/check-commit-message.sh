#!/bin/sh
# Checks a commit message against Conventional Commits and forbids attribution
# trailers from AI tools.
#
# Usage: check-commit-message.sh <path-to-message>
# Manager-independent. Works as a commit-msg hook under lefthook, husky,
# pre-commit or directly under core.hooksPath.
set -eu

msg_file=${1:?path to the commit message is missing}
msg=$(cat "$msg_file")

# Strip comment lines and the diff appended by `git commit -v`.
body=$(printf '%s\n' "$msg" | sed -e '/^#/d' -e '/^diff --git /,$d')
subject=$(printf '%s\n' "$body" | sed -e '/^[[:space:]]*$/d' -e 1q)

fail() {
    printf '\033[31mCommit rejected:\033[0m %s\n' "$1" >&2
    shift
    for line in "$@"; do printf '  %s\n' "$line" >&2; done
    exit 1
}

if printf '%s\n' "$body" | grep -Eiq '^[[:space:]]*(co-authored-by:.*(claude|anthropic|copilot|openai|chatgpt|codex)|generated (by|with) (claude|copilot|chatgpt|codex))'; then
    fail "Remove automated attribution trailers."
fi

# Merge, fixup and squash commits are not checked. Their form is dictated by
# git and is resolved during the rebase anyway.
case "$subject" in
    "Merge "*|"Revert \""*|"fixup!"*|"squash!"*|"amend!"*) exit 0 ;;
esac

# --- Conventional Commits -------------------------------------------------
types='feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert'
if ! printf '%s' "$subject" |
    grep -Eq "^($types)(\([a-z0-9._/-]+\))?!?: .+"; then
    fail "The subject line does not follow Conventional Commits." \
        "Is:    $subject" \
        "Want:  <type>[(scope)][!]: <description>" \
        "Types: feat fix docs style refactor perf test build ci chore revert" \
        "" \
        "On a squash merge the subject determines the next version." \
        "Breaking change through '!' after the type and 'BREAKING CHANGE:' in the body."
fi

if [ "${#subject}" -gt 100 ]; then
    fail "The subject line is ${#subject} characters long, 100 are allowed."
fi
