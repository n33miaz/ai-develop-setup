"""Start time of the role check: how long one call of a built `ads-role-hook` takes.

Each run starts the program, sends one tool call that every role is denied and waits for it to
exit, one run at a time. The program only reads the command; nothing runs it. It runs in an empty
temporary folder and without an event log, so nothing is kept.

    role_hook_timing.py --hook EXE [--runs N] [--warmup N] [--role ROLE] [--timeout SECONDS]

Prints one JSON line with the times in milliseconds. Exits 1 when a run does not answer with the
denial: a check that fails also exits 0, in silence, so only the answer shows that it ran.
"""

import argparse
import json
import math
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

DEFAULT_RUNS = 200
DEFAULT_WARMUP = 5
DEFAULT_ROLE = "worker"
DEFAULT_TIMEOUT = 10
ROLES = ("coordinator", "worker", "audit", "one_off")


def payload(folder):
    """A shell call that every role is denied; the hook only reads it, nothing runs the command."""
    call = {
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "gh pr merge"},
        "cwd": str(folder),
    }
    return json.dumps(call).encode()


def denied(stdout):
    """Whether `stdout` is the answer of the hook that denies the call."""
    try:
        return json.loads(stdout)["hookSpecificOutput"]["permissionDecision"] == "deny"
    except (ValueError, KeyError, TypeError):
        return False


def summarize(samples):
    """Count, minimum, median, 95th percentile (nearest rank), maximum and mean of `samples`."""
    if not samples:
        raise ValueError("no samples")
    ordered = sorted(samples)
    rank = math.ceil(len(ordered) * 95 / 100)
    values = {
        "min_ms": ordered[0],
        "median_ms": statistics.median(ordered),
        "p95_ms": ordered[rank - 1],
        "max_ms": ordered[-1],
        "mean_ms": statistics.fmean(ordered),
    }
    return {"runs": len(ordered)} | {name: round(value, 2) for name, value in values.items()}


def measure(hook, runs, warmup, role, timeout, clock=time.perf_counter, run=subprocess.run):
    """Times of `runs` calls in milliseconds, after `warmup` calls that are not counted."""
    hook = Path(hook).resolve()
    samples = []
    with tempfile.TemporaryDirectory(prefix="ads-role-hook-timing-") as folder:
        call = payload(folder)
        for index in range(warmup + runs):
            started = clock()
            result = run(
                [str(hook), "--role", role],
                input=call,
                capture_output=True,
                cwd=folder,
                timeout=timeout,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            elapsed = (clock() - started) * 1000
            if result.returncode != 0 or result.stderr or not denied(result.stdout):
                raise RuntimeError(f"run {index + 1} did not answer with the denial")
            if index >= warmup:
                samples.append(elapsed)
    return samples


def whole_number(minimum):
    def parse(text):
        value = int(text)
        if value < minimum:
            raise argparse.ArgumentTypeError(f"must be at least {minimum}")
        return value

    return parse


def main(argv=None):
    parser = argparse.ArgumentParser(description="Time repeated runs of a built role hook.")
    parser.add_argument("--hook", required=True, help="path of the built ads-role-hook program")
    parser.add_argument("--runs", type=whole_number(1), default=DEFAULT_RUNS)
    parser.add_argument("--warmup", type=whole_number(0), default=DEFAULT_WARMUP)
    parser.add_argument("--role", choices=ROLES, default=DEFAULT_ROLE)
    parser.add_argument("--timeout", type=whole_number(1), default=DEFAULT_TIMEOUT)
    args = parser.parse_args(argv)
    try:
        samples = measure(args.hook, args.runs, args.warmup, args.role, args.timeout)
    except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        reason = str(error) if type(error) is RuntimeError else type(error).__name__
        print(f"role_hook_timing: {reason}", file=sys.stderr)
        return 1
    print(json.dumps(summarize(samples)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
