"""Opt-in Windows scheduled task for the inbox: register or remove it, only on confirmation.

Nothing here runs unless the owner calls `inbox.py schedule`. Behaviour: `docs/inbox.md`.
"""

import datetime
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from xml.sax.saxutils import escape

# Marks a task as ours: an existing task without it is never replaced or removed.
SCRIPT_NAME = "inbox.py"

TASK = """<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Runs the owner inbox checks and the daily notification.</Description>
  </RegistrationInfo>
  <Triggers>
    <TimeTrigger>
      <Repetition>
        <Interval>PT{interval}M</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
      <StartBoundary>2000-01-01T00:00:00</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT{limit}M</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"""


class ScheduleError(Exception):
    pass


def supported():
    return sys.platform == "win32"


def run_schtasks(args):
    """Run `schtasks.exe` without a window; returns exit code, output and error text."""
    program = os.path.join(os.environ.get("SYSTEMROOT", "C:\\Windows"), "System32", "schtasks.exe")
    try:
        result = subprocess.run(
            [program, *args],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=60,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000),
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ScheduleError("the Task Scheduler command did not run: %s" % error) from None
    encoding = "oem" if supported() else "utf-8"
    return (result.returncode, *(data.decode(encoding, errors="replace") for data in (result.stdout, result.stderr)))


def windowless_python():
    program = Path(sys.executable).with_name("pythonw.exe")
    if not program.is_file():
        raise ScheduleError("pythonw.exe was not found next to %s; the run would open a window" % sys.executable)
    return str(program)


def task_xml(settings, arguments):
    domain, name = os.environ.get("USERDOMAIN"), os.environ.get("USERNAME")
    if not domain or not name:
        raise ScheduleError("USERDOMAIN and USERNAME are needed to name the account of the task")
    return TASK.format(
        interval=settings["interval_minutes"],
        limit=settings["time_limit_minutes"],
        user=escape("%s\\%s" % (domain, name)),
        command=escape(windowless_python()),
        arguments=escape(subprocess.list2cmdline(arguments)),
    )


def _existing(name):
    """The definition of the task called `name`, or None and the reason it could not be read."""
    code, output, error = run_schtasks(["/Query", "/TN", name, "/XML"])
    if code != 0:
        return None, " ".join(error.split())
    if SCRIPT_NAME not in output:
        raise ScheduleError("the task %r was not created by this command; change schedule.task_name" % name)
    return output, ""


def _backup(definition, folder):
    folder.mkdir(parents=True, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S-%f")
    path = folder / ("scheduled-task-%s.xml" % stamp)
    path.write_bytes(definition.encode("utf-16"))
    print("previous definition saved to %s" % path)


def _change(args):
    code, output, error = run_schtasks(args)
    if code != 0:
        raise ScheduleError("the Task Scheduler refused (code %d): %s" % (code, " ".join((error or output).split())))


def register(settings, arguments, backup_folder, confirmed):
    name = settings["task_name"]
    definition = task_xml(settings, arguments)
    previous, _ = _existing(name)
    replace = ["/F"] if previous is not None else []
    print("task %r: %s" % (name, "exists and would be replaced" if replace else "would be created"))
    print("runs every %d minutes, without a window, only while you are logged on" % settings["interval_minutes"])
    print("command: schtasks.exe /Create /TN %s /XML <file with the definition below> %s"
          % (subprocess.list2cmdline([name]), " ".join(replace)))
    print(definition)
    if not confirmed:
        print("nothing was changed; run again with --yes to apply")
        return
    if previous is not None:
        _backup(previous, backup_folder)
    with tempfile.TemporaryDirectory() as folder:
        source = Path(folder) / "task.xml"
        source.write_bytes(definition.encode("utf-16"))
        _change(["/Create", "/TN", name, "/XML", str(source), *replace])
    if _existing(name)[0] is None:
        raise ScheduleError("the task %r is not there after being created" % name)
    print("registered %r" % name)


def remove(settings, backup_folder, confirmed):
    name = settings["task_name"]
    previous, reason = _existing(name)
    if previous is None:
        print("nothing to remove: no task %r could be read (%s)" % (name, reason))
        return
    print("command: schtasks.exe /Delete /TN %s /F" % subprocess.list2cmdline([name]))
    print(previous)
    if not confirmed:
        print("nothing was changed; run again with --yes to apply")
        return
    _backup(previous, backup_folder)
    _change(["/Delete", "/TN", name, "/F"])
    if _existing(name)[0] is not None:
        raise ScheduleError("the task %r is still there after being removed" % name)
    print("removed %r" % name)
