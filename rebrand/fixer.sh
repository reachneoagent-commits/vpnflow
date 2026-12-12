#!/usr/bin/env bash
# Runs the AI chosen for this update: FIXER=nvidia (default) or FIXER=claude.
# usage: fixer.sh "<what to fix>" <max turns for Claude>
set -e
PROMPT="$(cat rebrand/resolve.md)
$1"
if [ "$FIXER" = "claude" ]; then
  if [ -z "$CLAUDE_CODE_OAUTH_TOKEN" ]; then echo "::error::No Claude token is set."; exit 1; fi
  command -v claude >/dev/null || npm install -g @anthropic-ai/claude-code
  claude -p "$PROMPT" --max-turns "${2:-200}" --allowedTools \
    "Read,Edit,Write,Glob,Grep,Bash(git status:*),Bash(git diff:*),Bash(git log:*),Bash(git show:*),Bash(git add:*),Bash(git rm:*),Bash(git mv:*),Bash(git checkout:*),Bash(python3 rebrand/apply.py:*)"
else
  printf '%s' "$PROMPT" | python3 rebrand/nim_fix.py
fi
