#!/usr/bin/env python3
"""Sets aside tests that fail the same way on untouched upstream, for this update only.

    python3 rebrand/upstream_fails.py BUILD_LOG    # in CI, after the update's tests failed

Runs just the failed tests on the upstream commit being merged, with `verify` from
rebrand/upstream.json. A test is skipped only if it fails there with the same panic message.
The new SKIP_ARGS goes to $GITHUB_ENV; nothing is written into the repository, so the next
update checks again. No AI involved. Standard library only.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

LIMIT = 40  # more than this is a broken setup, not a few bad upstream tests
FAILED = re.compile(r"^test ([A-Za-z0-9_:]+) (?:- should panic )?\.\.\. FAILED", re.M)


def failures(log):
    """{test name: its panic message} for every failed test in a cargo test log."""
    found = {name: "" for name in FAILED.findall(log)}
    for block in re.split(r"^---- ", log, flags=re.M)[1:]:
        name = block.split(" ", 1)[0]
        m = re.search(r"^thread '[^\n]*panicked at [^\n]*\n([^\n]*)", block, re.M)
        if name in found and m:
            found[name] = re.sub(r"(/[\w.@-]+)+/", "", m.group(1)).strip()  # folders differ by machine
    return found


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout.strip()


def main(log_path):
    ours = failures(Path(log_path).read_text(encoding="utf-8", errors="replace"))
    if not ours or len(ours) > LIMIT:
        print(f"{len(ours)} failed tests; not comparing with upstream.")
        return 0
    verify = json.loads(Path("rebrand/upstream.json").read_text(encoding="utf-8"))["verify"]
    merge = git("log", "--merges", "--first-parent", "-1", "--format=%H")
    where = os.path.join(tempfile.mkdtemp(), "upstream")
    git("worktree", "add", "-q", "--detach", where, f"{merge}^2")
    env = dict(os.environ, SKIP_ARGS="--exact " + " ".join(ours),
               CARGO_TARGET_DIR=os.path.join(where, "target"))  # own dir: shared one bakes this path into test binaries
    run = subprocess.run(["bash", "-o", "pipefail", "-c", verify], cwd=where, env=env,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    theirs = failures(run.stdout)
    git("worktree", "remove", "--force", where)
    same = sorted(n for n, msg in ours.items() if msg and theirs.get(n) == msg)
    print(f"{len(ours)} failed here; {len(same)} fail the same way on untouched upstream.")
    if not same:
        return 0
    text = "Skipped for this update, because they fail the same way on untouched upstream:\n" + \
        "".join(f"- `{n}`\n" for n in same)
    print(text)
    skips = " ".join([os.environ.get("SKIP_ARGS", "")] + [f"--skip {n}" for n in same]).strip()
    for var, line in (("GITHUB_ENV", f"SKIP_ARGS={skips}\n"), ("GITHUB_OUTPUT", "found=true\n"),
                      ("GITHUB_STEP_SUMMARY", text)):
        if os.environ.get(var):
            with open(os.environ[var], "a", encoding="utf-8") as f:
                f.write(line)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
