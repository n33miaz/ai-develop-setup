"""Exercise the bundled WebView against the local daemon on Windows CI."""

import json
from pathlib import Path
from queue import Empty, Queue
from threading import Thread
from subprocess import DEVNULL, PIPE, Popen, TimeoutExpired, run
from time import monotonic, sleep


def stop(process):
    if process.poll() is None:
        process.terminate()
    try:
        process.wait(timeout=10)
    except TimeoutExpired:
        process.kill()
        process.wait(timeout=10)


def wait_for_host_banner(stdout, timeout=10):
    banner = Queue(1)
    Thread(target=lambda: banner.put(stdout.readline()), daemon=True).start()
    try:
        line = banner.get(timeout=timeout)
    except Empty:
        raise SystemExit("terminal host startup timed out") from None
    if not line.startswith(b"ads-ptyhost "):
        raise SystemExit("terminal host did not start")


def process_filter(pid, image):
    return ["/FI", f"PID eq {pid}", "/FI", f"IMAGENAME eq {image}"]


def window_running(pid):
    listing = run(
        ["tasklist", "/NH", "/FO", "CSV", *process_filter(pid, "ads-shell.exe")],
        stdout=PIPE,
        check=True,
    )
    return b"ads-shell.exe" in listing.stdout


def read_state(path, launcher_pid):
    """The state published by this launcher, or None while there is none to read."""
    try:
        state = json.loads(path.read_bytes())
    except (OSError, ValueError):
        return None
    return state if state["launcher_pid"] == launcher_pid else None


def wait_for_window(launcher, state_path, timeout=60, settle=3, poll=0.2):
    """Return the window's pid once the same window has stayed open for `settle` seconds."""
    deadline = monotonic() + timeout
    current, since = None, monotonic()
    while monotonic() < deadline:
        if launcher.poll() is not None:
            raise SystemExit("the launcher exited before opening the window")
        state = read_state(state_path, launcher.pid)
        pid = state and state["shell"] and state["shell"]["pid"]
        if pid != current:
            current, since = pid, monotonic()
        elif pid and monotonic() - since >= settle and window_running(pid):
            return pid
        sleep(poll)
    raise SystemExit("the launcher did not keep a window open")


def wait_for_window_exit(pid, timeout=15, poll=0.2):
    deadline = monotonic() + timeout
    while window_running(pid):
        if monotonic() >= deadline:
            raise SystemExit("the window stayed open after its launcher was gone")
        sleep(poll)


def check_window_closes_without_launcher(target):
    run(["cargo", "build", "--locked", "-j", "2", "-p", "ads-launcher"], check=True)
    state_path = target / "launcher-control" / "state.json"
    launcher = Popen([target / "ads-launcher.exe"], stdin=DEVNULL)
    try:
        window = wait_for_window(launcher, state_path)
        launcher.kill()
        launcher.wait(timeout=10)
        wait_for_window_exit(window)
    finally:
        stop(launcher)
        # A launcher stopped by force leaves its other processes running.
        state = read_state(state_path, launcher.pid) or {}
        for name in ("shell", "daemon", "ptyhost"):
            pid = (state.get(name) or {}).get("pid")
            if pid:
                run(["taskkill", "/F", *process_filter(pid, f"ads-{name}.exe")], stdout=DEVNULL)


def main():
    target = Path("target/debug").resolve()
    host = Popen([target / "ads-ptyhost.exe"], stdout=PIPE)
    try:
        wait_for_host_banner(host.stdout)
        daemon = Popen([target / "ads-daemon.exe", "--desktop"], stdout=PIPE)
        try:
            with daemon.stdout:
                shell = Popen(
                    [target / "ads-shell.exe", "960", "640", "--smoke-test"],
                    stdin=daemon.stdout,
                    stdout=DEVNULL,
                )
            try:
                if shell.wait(timeout=60) != 0:
                    raise SystemExit("desktop window failed to relay the harness.list reply")
                if daemon.poll() is not None or host.poll() is not None:
                    raise SystemExit("a background process exited with the window")
            except TimeoutExpired as exc:
                raise SystemExit(
                    f"desktop window timed out after {exc.timeout} seconds "
                    "waiting for the harness.list reply"
                ) from None
            finally:
                stop(shell)
        finally:
            stop(daemon)
    finally:
        stop(host)
        host.stdout.close()
    check_window_closes_without_launcher(target)


if __name__ == "__main__":
    main()
