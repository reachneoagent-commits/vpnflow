#!/usr/bin/env bash
# Runs the AI chosen for this update: FIXER=nvidia (default) or FIXER=claude.
# usage: fixer.sh "<what to fix>" <max turns for Claude>
set -e
PROMPT="$(cat rebrand/resolve.md)
$1"
CONFLICTS="$(git diff --name-only --diff-filter=U)"
if [ -n "$CONFLICTS" ]; then
  PROMPT="$PROMPT

Only these files have conflicts. Open each one, resolve it, and go to the next:
$CONFLICTS
Every other staged change merged cleanly: do not review it. Look at another file only when a conflict or a build error needs it."
fi
if [ "$FIXER" = "claude" ]; then
  if [ -z "$CLAUDE_CODE_OAUTH_TOKEN" ]; then echo "::error::No Claude token is set."; exit 1; fi
  command -v claude >/dev/null || npm install -g @anthropic-ai/claude-code
  claude -p "$PROMPT" --max-turns "${2:-200}" --allowedTools \
    "Read,Edit,Write,Glob,Grep,Bash(git status:*),Bash(git diff:*),Bash(git log:*),Bash(git show:*),Bash(git add:*),Bash(git rm:*),Bash(git mv:*),Bash(git checkout:*),Bash(python3 rebrand/apply.py:*)"
else
  printf '%s' "$PROMPT" | python3 rebrand/nim_fix.py
fi
