"""Cargo target runner: keep the original deadline per binary or libtest shard."""

import os
from pathlib import Path
import re
import subprocess
import sys


def run(args, *, listing=False):
    result = subprocess.run(
        ["timeout", "--signal=TERM", "--kill-after=5s", "55s", *args],
        stdout=subprocess.PIPE if listing else None,
        text=True,
    )
    if result.returncode:
        print(f"{args} exited with {result.returncode}", file=sys.stderr)
        if listing:
            sys.exit(result.returncode)
    if not listing:
        return result.returncode
    return result.stdout


def tests(args):
    output = run([*args, "--list"], listing=True)
    names = re.findall(r"^(.+): test$", output, re.MULTILINE)
    if not names or not re.search(rf"^{len(names)} tests?, 0 benchmarks?$", output, re.MULTILINE):
        sys.exit(f"Unexpected libtest inventory:\n{output}")
    return names


def main(args):
    target = Path(args[0]).name.split("-")[0]
    if target == "business_access":
        size = 1  # Each lease case repeats the entire isolated access fixture.
    elif target == "postgres" and os.environ.get("TEST_GROUP") == "quality":
        size = 6
    else:
        return run(args)

    names = tests(args)
    # This protocol exercise has its own 45s deadline. Give it a separate slot.
    slow = "durable_protocol_jobs_budgets_fences_and_authorization"
    rest = [name for name in names if name != slow]
    shards = [rest[i:i + size] for i in range(0, len(rest), size)]
    if slow in names:
        shards.append([slow])

    # Check libtest's actual filter semantics before executing any shard.
    commands = [[*args, "--exact", *shard] for shard in shards]
    selected = [name for command in commands for name in tests(command)]
    if sorted(selected) != sorted(names) or len(set(selected)) != len(names):
        sys.exit("Test shards must cover the original inventory exactly once")
    print(f"{target}: {len(names)} tests in {len(commands)} shards", flush=True)
    failure = 0
    for command in commands:
        status = run(command)
        if status and not failure:
            failure = status
    return failure


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
