"""Read-only Windows conditions of inbox items: registry values and optional features.

Neither probe asks for elevation. Behaviour: `docs/inbox.md`.
"""

import os
import re
import subprocess
import sys

from inbox_github import CheckError

HIVES = {
    "HKLM": "HKEY_LOCAL_MACHINE",
    "HKCU": "HKEY_CURRENT_USER",
    "HKCR": "HKEY_CLASSES_ROOT",
    "HKU": "HKEY_USERS",
    "HKCC": "HKEY_CURRENT_CONFIG",
}
VIEWS = ("64", "32")
FEATURE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,99}")
# The only variables the query gets; an inherited PSModulePath would load PowerShell 7 modules.
QUERY_ENV = ("SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP")
# Constant source: the name arrives on standard input. DISM would need elevation, CIM does not.
FEATURE_SCRIPT = """
$ErrorActionPreference = 'Stop'
try {
    $name = [Console]::In.ReadToEnd().Trim()
    $found = @(Get-CimInstance -ClassName Win32_OptionalFeature -Filter "Name='$name'")
    if ($found.Count -eq 0) { 'missing' } else { [string]$found[0].InstallState }
} catch {
    [Console]::Error.Write($_.Exception.Message)
    exit 1
}
"""


def supported():
    return sys.platform == "win32"


def _unknown(reason):
    return CheckError("state unknown: %s" % reason)


def _split(key):
    """Hive and subkey of `HIVE\\SUBKEY`, with the hive in its short form."""
    if isinstance(key, str) and "\0" not in key:
        head, _, subkey = key.partition("\\")
        head = head.rstrip(":").upper()
        for short, long in HIVES.items():
            if head in (short, long) and all(subkey.split("\\")):
                return short, subkey
    raise CheckError("the registry key must be HIVE\\SUBKEY, with a hive of: %s" % ", ".join(HIVES))


def registry(key, name, data=None):
    """The stored form of a registry condition; without `data` the value only has to exist."""
    hive, subkey = _split(key)
    if "\0" in name:
        raise CheckError("the registry value name is not valid")
    check = {"registry": "%s\\%s" % (hive, subkey), "value": name}
    if data is not None:
        check["data"] = data
    return check


def feature(name):
    """The stored form of an optional feature condition."""
    if not isinstance(name, str) or not FEATURE.fullmatch(name):
        raise CheckError("the feature name takes letters, digits, dots, dashes and underscores")
    return {"feature": name}


def stored(check):
    """Whether `check` has the shape of a Windows condition; the values are validated before use."""
    if "feature" in check:
        return isinstance(check["feature"], str)
    return (
        isinstance(check.get("registry"), str)
        and isinstance(check.get("value"), str)
        and isinstance(check.get("data", ""), str)
    )


def _matches(value, kind, expected, winreg):
    if kind in (winreg.REG_SZ, winreg.REG_EXPAND_SZ):
        return value == expected
    if kind in (winreg.REG_DWORD, winreg.REG_QWORD):
        try:
            number = int(expected, 16) if expected.lower().startswith("0x") else int(expected)
        except ValueError:
            return False
        return value == number
    raise _unknown("the registry value has a type that cannot be compared")


def registry_passes(check, settings):
    hive, subkey = _split(check["registry"])
    if not supported():
        raise _unknown("the registry is only available on Windows")
    import winreg

    view = winreg.KEY_WOW64_32KEY if settings["registry_view"] == "32" else winreg.KEY_WOW64_64KEY
    try:
        with winreg.OpenKey(getattr(winreg, HIVES[hive]), subkey, 0, winreg.KEY_QUERY_VALUE | view) as handle:
            value, kind = winreg.QueryValueEx(handle, check["value"])
    except FileNotFoundError:
        return False
    except (OSError, ValueError) as error:
        raise _unknown("the registry value cannot be read: %s" % error) from None
    return "data" not in check or _matches(value, kind, check["data"], winreg)


def feature_passes(check, settings):
    name = feature(check["feature"])["feature"]
    if not supported():
        raise _unknown("optional features are only available on Windows")
    root = os.environ.get("SYSTEMROOT", "C:\\Windows")
    program = os.path.join(root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
    timeout = settings["feature_timeout_seconds"]
    try:
        result = subprocess.run(
            [program, "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", FEATURE_SCRIPT],
            input=name.encode("ascii"),
            capture_output=True,
            timeout=timeout,
            env={key: os.environ[key] for key in QUERY_ENV if key in os.environ},
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000),
        )
    except subprocess.TimeoutExpired:
        raise _unknown("the feature query took more than %d s" % timeout) from None
    except OSError as error:
        raise _unknown("the feature query did not start: %s" % error) from None
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip()
        raise _unknown("the feature query failed with code %d: %s" % (result.returncode, detail))
    # InstallState of Win32_OptionalFeature: 1 enabled, 2 disabled, 3 absent, 4 unknown.
    states = {b"1": True, b"2": False, b"3": False}
    answer = result.stdout.strip()
    if answer not in states:
        raise _unknown("Windows does not report the state of the feature %s" % name)
    return states[answer]
