"""Clean-PC readiness probe: time from launch to confirmed daemon readiness.

Runs `ads-launcher --check-ready <seconds>` (the existing readiness check) and times it with a
monotonic clock, from just before the process starts until it exits. Exit code 0 means the daemon
answered an authenticated ping; the probe never reads the launcher's output or any credential.

    clean_pc_ready_timing.py --launcher EXE [--deadline SECONDS] [--grace SECONDS] [--config FILE]

Prints one JSON line `{"status", "exit_code", "elapsed_ms"}` and exits 0 only for status `ready`.
"""

import argparse
import json
import subprocess
import sys
import time

DEFAULT_DEADLINE = 60
DEFAULT_GRACE = 5
POLL_INTERVAL = 0.05
STOP_WAIT = 5


def spawn_hidden(command):
    """Start `command` without a console window and without capturing its output."""
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    return subprocess.Popen(
        command,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        creationflags=flags,
    )


def stop(process, clock, sleep):
    """Ask the process to exit, then force it after `STOP_WAIT` seconds."""
    process.terminate()
    limit = clock() + STOP_WAIT
    while process.poll() is None and clock() < limit:
        sleep(POLL_INTERVAL)
    if process.poll() is None:
        process.kill()


def measure(
    launcher,
    deadline=DEFAULT_DEADLINE,
    grace=DEFAULT_GRACE,
    config=None,
    clock=time.monotonic,
    sleep=time.sleep,
    spawn=spawn_hidden,
):
    """Time one readiness check and return `{"status", "exit_code", "elapsed_ms"}`.

    `status` is `ready` (exit 0), `not_ready` (exit 1: not confirmed within the launcher's own
    deadline), `timeout` (still running `grace` seconds after the deadline; the process is stopped)
    or `error` (could not start, or an exit code the launcher does not document).
    `clock`, `sleep` and `spawn` are injectable so tests need no binary and no real time.
    """
    if isinstance(deadline, bool) or not isinstance(deadline, int) or deadline < 1:
        raise ValueError("deadline must be a positive whole number of seconds")
    if grace < 0:
        raise ValueError("grace must not be negative")
    command = [str(launcher), "--check-ready", str(deadline)]
    if config is not None:
        command += ["--config", str(config)]

    started = clock()
    try:
        process = spawn(command)
    except OSError:
        return {"status": "error", "exit_code": None, "elapsed_ms": elapsed_ms(started, clock())}
    limit = started + deadline + grace
    while True:
        code = process.poll()
        now = clock()
        if code is not None:
            break
        if now >= limit:
            stop(process, clock, sleep)
            return {"status": "timeout", "exit_code": None, "elapsed_ms": elapsed_ms(started, now)}
        sleep(POLL_INTERVAL)
    status = {0: "ready", 1: "not_ready"}.get(code, "error")
    return {"status": status, "exit_code": code, "elapsed_ms": elapsed_ms(started, now)}


def elapsed_ms(start, end):
    return int(round((end - start) * 1000))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--launcher", required=True)
    parser.add_argument("--deadline", type=int, default=DEFAULT_DEADLINE)
    parser.add_argument("--grace", type=float, default=DEFAULT_GRACE)
    parser.add_argument("--config")
    args = parser.parse_args(argv)
    try:
        result = measure(args.launcher, args.deadline, args.grace, args.config)
    except ValueError as error:
        parser.error(str(error))
    print(json.dumps(result, sort_keys=True))
    return 0 if result["status"] == "ready" else 1


if __name__ == "__main__":
    sys.exit(main())
