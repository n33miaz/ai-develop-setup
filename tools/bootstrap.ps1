[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $Version,
    [Parameter(Mandatory)]
    [string] $Target,
    [Parameter(Mandatory)]
    [string] $PublicKey,
    [string] $Source,
    [ValidateSet('check', 'download')]
    [string] $Mode,
    [string] $Config,
    [string] $LauncherSha256
)

# Downloads the three release assets into a new empty folder and extracts the zip beside the
# manifest. Nothing from the package is run, no administrator, PATH or registry change.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Stop-Bootstrap {
    param([string] $Reason)
    throw "bootstrap blocked: $Reason"
}

function Read-InstallerConfig {
    param([string] $Path)

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Stop-Bootstrap "config file not found" }
    $values = @{}
    foreach ($line in Get-Content -LiteralPath $Path -Encoding UTF8) {
        if ($line -match '^\s*(?:([A-Za-z0-9_-]+)|"([A-Za-z0-9_-]+)"|''([A-Za-z0-9_-]+)'')\s*=\s*(.*?)\s*$') {
            $key = if ($Matches[1]) { $Matches[1] } elseif ($Matches[2]) { $Matches[2] } else { $Matches[3] }
            $raw = $Matches[4]
            if ($raw -match '^"((?:[^"\\]|\\.)*)"\s*(#.*)?$') {
                $values[$key] = [regex]::Replace($Matches[1], '\\(u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}|.)', {
                    param($m)
                    $escape = $m.Groups[1].Value
                    switch -CaseSensitive ($escape) {
                        'b' { return "`b" } 't' { return "`t" } 'n' { return "`n" }
                        'f' { return "`f" } 'r' { return "`r" } '"' { return '"' } '\' { return '\' }
                    }
                    if ($escape.Length -gt 1) {
                        $code = [Convert]::ToInt64($escape.Substring(1), 16)
                        if ($code -le 0x10FFFF -and ($code -lt 0xD800 -or $code -gt 0xDFFF)) {
                            return [char]::ConvertFromUtf32([int] $code)
                        }
                    }
                    Stop-Bootstrap "unsupported escape in config: \$escape"
                })
            } elseif ($raw -match "^'([^']*)'\s*(#.*)?$") {
                $values[$key] = $Matches[1]
            } elseif ($raw -match '^\+?(\d+(?:_\d+)*)\s*(#.*)?$') {
                $values[$key] = [int64] ($Matches[1] -replace '_', '')
            } elseif ($raw -match '^0([xob])([0-9A-Fa-f]+(?:_[0-9A-Fa-f]+)*)\s*(#.*)?$') {
                $base = @{ x = 16; o = 8; b = 2 }[$Matches[1]]
                try { $values[$key] = [Convert]::ToInt64(($Matches[2] -replace '_', ''), $base) }
                catch { Stop-Bootstrap "config value is not a valid number: $key" }
            }
        }
    }
    return $values
}

function Get-IntSetting {
    param($Settings, [string] $Name, [int64] $Min, [int64] $Max)

    $value = $Settings[$Name]
    if ($value -isnot [int64] -or $value -lt $Min -or $value -gt $Max) {
        Stop-Bootstrap "$Name must be a number from $Min to $Max"
    }
    return $value
}

function Test-ReparsePoint {
    param([string] $Path)
    $item = Get-Item -LiteralPath $Path -Force
    return [bool] ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)
}

function Assert-NoLinkInPath {
    param([string] $Path)

    $current = $Path
    while ($current) {
        if ((Test-Path -LiteralPath $current) -and (Test-ReparsePoint $current)) {
            Stop-Bootstrap "path goes through a link: $current"
        }
        $parent = [IO.Path]::GetDirectoryName($current)
        if ($parent -eq $current) { break }
        $current = $parent
    }
}

function Get-DriveKind {
    param([string] $Path)

    $root = [IO.Path]::GetPathRoot($Path)
    if (-not $root -or $root.StartsWith('\\') -or $root.StartsWith('//')) { return 'Network' }
    return [string] (New-Object IO.DriveInfo($root)).DriveType
}

function Test-LocalDrive {
    param([string] $Path)

    # A PSDrive letter or a mapped share reports NoRootDirectory or Network; only OS-local volumes pass.
    return (Get-DriveKind $Path) -in @('Fixed', 'Removable', 'CDRom', 'Ram')
}

function Resolve-TargetFolder {
    param([string] $Path)

    # A colon after the drive letter names a stream or a PSDrive, not a folder.
    if ($Path -match '[\x00-\x1f<>"|?*]' -or $Path -match '^[\\/]{2}' -or $Path -match '^.{2,}:') {
        Stop-Bootstrap 'target path is not a plain local path'
    }
    if (-not [IO.Path]::IsPathRooted($Path) -or $Path -notmatch '^[A-Za-z]:[\\/]') {
        Stop-Bootstrap 'target path must be absolute with a drive letter'
    }
    # A mapped drive letter is a share under another name.
    if (-not (Test-LocalDrive $Path)) { Stop-Bootstrap 'target path is not a plain local path' }
    foreach ($segment in $Path -split '[\\/]') {
        if ($segment -eq '..' -or $segment -eq '.') { Stop-Bootstrap 'target path must not contain . or .. segments' }
    }
    $full = [IO.Path]::GetFullPath($Path).TrimEnd('\', '/')
    if ([IO.Path]::GetPathRoot($full + '\') -eq ($full + '\')) { Stop-Bootstrap 'target must not be a drive root' }
    Assert-NoLinkInPath $full
    if (Test-Path -LiteralPath $full) {
        if (-not (Test-Path -LiteralPath $full -PathType Container)) { Stop-Bootstrap 'target exists and is not a folder' }
        if (@(Get-ChildItem -LiteralPath $full -Force).Count -gt 0) { Stop-Bootstrap 'target folder is not empty' }
    } else {
        $parent = [IO.Path]::GetDirectoryName($full)
        if (-not (Test-Path -LiteralPath $parent -PathType Container)) { Stop-Bootstrap 'parent of the target folder does not exist' }
    }
    return Get-CanonicalFolder $full
}

function Get-ZipEntryProblem {
    param([string] $Name, [int] $Attributes)

    if (-not $Name) { return 'empty entry name' }
    if ($Name -match '[\x00-\x1f\\:<>"|?*]' -or $Name.StartsWith('/')) { return "unsafe entry name: $Name" }
    foreach ($segment in $Name.TrimEnd('/') -split '/') {
        if (-not $segment -or $segment -eq '.' -or $segment -eq '..' -or $segment -match '[. ]$') {
            return "unsafe entry name: $Name"
        }
        $stem = ($segment -split '\.')[0].TrimEnd(' ')
        if ($stem -match '^(?i:con|prn|aux|nul|(com|lpt)[0-9\u00B9\u00B2\u00B3])$') { return "reserved name in entry: $Name" }
    }
    $mode = ($Attributes -shr 16) -band 0xF000
    if ($mode -ne 0 -and $mode -ne 0x8000 -and $mode -ne 0x4000) { return "link or special file in archive: $Name" }
    if ($Attributes -band 0x400) { return "reparse point in archive: $Name" }
    return $null
}

function Initialize-HandleApi {
    if ('AdsBootstrapNative' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;
public static class AdsBootstrapNative {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetFinalPathNameByHandleW(IntPtr handle, StringBuilder path, uint length, uint flags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    public static string FinalPath(IntPtr handle) {
        var builder = new StringBuilder(1024);
        uint length = GetFinalPathNameByHandleW(handle, builder, (uint) builder.Capacity, 0);
        if (length == 0 || length >= builder.Capacity) { throw new InvalidOperationException("cannot read the final path"); }
        return builder.ToString();
    }
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetFileInformationByHandle(IntPtr handle, int infoClass, ref int info, int size);
    public static SafeFileHandle CreateNew(string path, uint share) {
        // Write and delete access, so a refused file can be removed through this very handle.
        SafeFileHandle handle = CreateFileW(path, 0x40010000, share, IntPtr.Zero, 1, 0x80, IntPtr.Zero);
        if (handle.IsInvalid) {
            int error = Marshal.GetLastWin32Error();
            if (error == 80 || error == 183 || error == 32) { throw new System.IO.IOException("file exists or is in use"); }
            throw new System.ComponentModel.Win32Exception(error);
        }
        return handle;
    }
    public static void MarkDelete(IntPtr handle) {
        // Removes the file this handle points at, whatever its path resolves to later.
        int flag = 1;
        if (!SetFileInformationByHandle(handle, 4, ref flag, 4)) { throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error()); }
    }
    public static SafeFileHandle OpenDirectory(string path) {
        // Read sharing only: nobody can rename, delete or reparse this folder, or any folder above it, while it is held.
        SafeFileHandle handle = CreateFileW(path, 0x80000000, 1, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero);
        if (handle.IsInvalid) { throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error()); }
        return handle;
    }
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetFileInformationByHandle(IntPtr handle, [Out] uint[] info);
    public static bool IsDirectory(IntPtr handle) {
        // BY_HANDLE_FILE_INFORMATION is 13 DWORDs; the first holds the attributes.
        var info = new uint[13];
        if (!GetFileInformationByHandle(handle, info)) { throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error()); }
        return (info[0] & 0x10) != 0;
    }
 }
'@
}

function Get-HandlePath {
    param([IntPtr] $Handle)

    Initialize-HandleApi
    $path = [AdsBootstrapNative]::FinalPath($Handle)
    if ($path.StartsWith('\\?\UNC\')) { return '\\' + $path.Substring(8) }
    if ($path.StartsWith('\\?\')) { return $path.Substring(4) }
    return $path
}

function Get-CanonicalFolder {
    param([string] $Path)

    # Windows PowerShell 5.1 keeps 8.3 short names; the handle path is the long form Lock-Folder compares with.
    $existing = if (Test-Path -LiteralPath $Path) { $Path } else { [IO.Path]::GetDirectoryName($Path) }
    Initialize-HandleApi
    $handle = [AdsBootstrapNative]::OpenDirectory($existing)
    try { $canonical = Get-HandlePath $handle.DangerousGetHandle() } finally { $handle.Dispose() }
    if ($canonical.StartsWith('\\')) { Stop-Bootstrap 'target path is not a plain local path' }
    if ($existing -eq $Path) { return $canonical.TrimEnd('\') }
    return (Join-Path $canonical.TrimEnd('\') ([IO.Path]::GetFileName($Path)))
}

function Assert-HandleInside {
    param($Handle, [string] $Root)

    $actual = Get-HandlePath $Handle.DangerousGetHandle()
    if (-not $actual.StartsWith($Root.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
        Stop-Bootstrap "write leaves the target folder: $actual"
    }
}

function Open-NewFile {
    param([string] $Path, [uint32] $Share)

    Initialize-HandleApi
    $handle = [AdsBootstrapNative]::CreateNew($Path, $Share)
    return New-Object IO.FileStream($handle, [IO.FileAccess]::Write, 4096)
}

function Remove-WrittenFile {
    param($Stream)

    # Removal goes through the open handle, never through the path, which may point elsewhere by now.
    try { [AdsBootstrapNative]::MarkDelete($Stream.SafeFileHandle.DangerousGetHandle()) } catch { }
    $Stream.Dispose()
}

function Lock-Folder {
    param([string] $Path)

    Initialize-HandleApi
    $handle = [AdsBootstrapNative]::OpenDirectory($Path)
    try {
        # The directory flag also opens plain files, so check what was actually opened.
        if (-not [AdsBootstrapNative]::IsDirectory($handle.DangerousGetHandle())) { Stop-Bootstrap "path is not a folder: $Path" }
        $actual = Get-HandlePath $handle.DangerousGetHandle()
        if ($actual -ne $Path.TrimEnd('\')) { Stop-Bootstrap "folder changed while it was checked: $Path" }
        Assert-NoLinkInPath $Path
    } catch { $handle.Dispose(); throw }
    return $handle
}

function Open-TargetFolder {
    param([string] $Path)

    # Checked again once held: the folder may have been filled or replaced since Resolve-TargetFolder.
    if (-not (Test-Path -LiteralPath $Path)) { New-Item -ItemType Directory -Path $Path | Out-Null }
    $handle = Lock-Folder $Path
    try {
        if (@(Get-ChildItem -LiteralPath $Path -Force).Count -gt 0) { Stop-Bootstrap 'target folder is not empty' }
    } catch { $handle.Dispose(); throw }
    return $handle
}

function Get-StreamSha256 {
    param([IO.Stream] $Stream, [int64] $MaxBytes)

    $hasher = [Security.Cryptography.SHA256]::Create()
    try {
        $buffer = New-Object byte[] 81920
        $total = [int64] 0
        while (($read = $Stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $total += $read
            if ($total -gt $MaxBytes) { Stop-Bootstrap 'launcher is larger than declared' }
            [void] $hasher.TransformBlock($buffer, 0, $read, $null, 0)
        }
        [void] $hasher.TransformFinalBlock($buffer, 0, 0)
        return ([BitConverter]::ToString($hasher.Hash) -replace '-', '').ToLowerInvariant()
    } finally { $hasher.Dispose() }
}

function Read-ExactBytes {
    param([IO.Stream] $Stream, [int64] $Offset, [int] $Count)

    if ($Offset -lt 0 -or $Offset + $Count -gt $Stream.Length) { return $null }
    [void] $Stream.Seek($Offset, [IO.SeekOrigin]::Begin)
    $bytes = New-Object byte[] $Count
    $filled = 0
    while ($filled -lt $Count) {
        $got = $Stream.Read($bytes, $filled, $Count - $filled)
        if ($got -le 0) { return $null }
        $filled += $got
    }
    return , $bytes
}

function Assert-ZipDirectoryWithinLimit {
    param([string] $ZipPath, [int64] $MaxEntries)

    $file = [IO.File]::Open($ZipPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $tail = [Math]::Min($file.Length, 65557)
        $buffer = Read-ExactBytes $file ($file.Length - $tail) ([int] $tail)
        if (-not $buffer) { Stop-Bootstrap 'archive directory not found' }
        $found = -1
        for ($i = $tail - 22; $i -ge 0; $i--) {
            if ($buffer[$i] -eq 0x50 -and $buffer[$i + 1] -eq 0x4B -and $buffer[$i + 2] -eq 5 -and $buffer[$i + 3] -eq 6) { $found = $i; break }
        }
        if ($found -lt 0) { Stop-Bootstrap 'archive directory not found' }
        $eocdOffset = $file.Length - $tail + $found
        $disk = [int64] [BitConverter]::ToUInt16($buffer, $found + 4)
        $directoryDisk = [int64] [BitConverter]::ToUInt16($buffer, $found + 6)
        $diskEntries = [int64] [BitConverter]::ToUInt16($buffer, $found + 8)
        $count = [int64] [BitConverter]::ToUInt16($buffer, $found + 10)
        $size = [int64] [BitConverter]::ToUInt32($buffer, $found + 12)
        $start = [int64] [BitConverter]::ToUInt32($buffer, $found + 16)
        # Readers disagree on which marker switches to the ZIP64 record, so both directories are checked.
        $starts = @($start)
        if ($disk -eq 0xFFFF -or $directoryDisk -eq 0xFFFF -or $diskEntries -eq 0xFFFF -or $count -eq 0xFFFF -or $size -eq 0xFFFFFFFFL -or $start -eq 0xFFFFFFFFL) {
            $locator = Read-ExactBytes $file ($eocdOffset - 20) 20
            if (-not $locator -or [BitConverter]::ToUInt32($locator, 0) -ne 0x07064B50) { Stop-Bootstrap 'archive directory not found' }
            $recordOffset = [int64] [Math]::Min([BitConverter]::ToUInt64($locator, 8), [uint64] [int64]::MaxValue)
            $record = Read-ExactBytes $file $recordOffset 56
            if (-not $record -or [BitConverter]::ToUInt32($record, 0) -ne 0x06064B50) { Stop-Bootstrap 'archive directory not found' }
            $wide = foreach ($at in 24, 32, 40, 48) { [int64] [Math]::Min([BitConverter]::ToUInt64($record, $at), [uint64] [int64]::MaxValue) }
            # A 32-bit field still counts when it is not its sentinel, since some readers keep using it.
            if ($count -eq 0xFFFF) { $count = 0 }
            if ($diskEntries -eq 0xFFFF) { $diskEntries = 0 }
            if ($size -eq 0xFFFFFFFFL) { $size = 0 }
            $count = [Math]::Max($count, [Math]::Max($wide[0], $wide[1]))
            $size = [Math]::Max($size, $wide[2])
            $starts = @($wide[3]) + @($starts | Where-Object { $_ -ne 0xFFFFFFFFL -and $_ -ne $wide[3] })
        }
        if ($count -gt $MaxEntries -or $diskEntries -gt $MaxEntries -or $size -gt ($MaxEntries * 1024)) { Stop-Bootstrap 'archive has too many entries' }
        # Count the records themselves: the reader may keep every record it meets before it
        # compares the declared total, so the limit is applied while walking them.
        foreach ($offset in $starts) {
            $seen = [int64] 0
            while ($true) {
                $header = Read-ExactBytes $file $offset 46
                if (-not $header -or [BitConverter]::ToUInt32($header, 0) -ne 0x02014B50) { break }
                $seen++
                if ($seen -gt $MaxEntries) { Stop-Bootstrap 'archive has too many entries' }
                $offset += 46 + [BitConverter]::ToUInt16($header, 28) + [BitConverter]::ToUInt16($header, 30) + [BitConverter]::ToUInt16($header, 32)
            }
        }
    } finally { $file.Dispose() }
}

function New-ExtractFolder {
    param([string] $Root, [string] $Relative, [hashtable] $Locks)

    # One segment at a time, each held open until extraction ends, so no folder can be swapped for a link.
    $current = $Root.TrimEnd('\')
    $key = ''
    foreach ($segment in $Relative -split '\\') {
        if (-not $segment) { continue }
        $current = $current + '\' + $segment
        $key = ($key + '\' + $segment).ToLowerInvariant()
        if ($Locks.ContainsKey($key)) { continue }
        if (Test-Path -LiteralPath $current) {
            if (Test-ReparsePoint $current) { Stop-Bootstrap "path goes through a link: $current" }
        } else {
            [void] [IO.Directory]::CreateDirectory($current)
        }
        $Locks[$key] = Lock-Folder $current
    }
}

function Expand-Package {
    param([string] $ZipPath, [string] $Destination, [int64] $MaxEntries, [int64] $MaxBytes, [string] $LauncherHash)

    Assert-ZipDirectoryWithinLimit $ZipPath $MaxEntries
    $archive = [IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        if ($archive.Entries.Count -gt $MaxEntries) { Stop-Bootstrap 'archive has too many entries' }
        $seen = @{}
        $total = [int64] 0
        foreach ($entry in $archive.Entries) {
            $problem = Get-ZipEntryProblem $entry.FullName $entry.ExternalAttributes
            if ($problem) { Stop-Bootstrap $problem }
            $key = $entry.FullName.TrimEnd('/').ToLowerInvariant()
            if ($seen.ContainsKey($key)) { Stop-Bootstrap "duplicate entry: $($entry.FullName)" }
            $seen[$key] = $true
            $total += $entry.Length
            if ($total -gt $MaxBytes) { Stop-Bootstrap 'archive is larger than the extraction limit' }
        }

        $launcher = @($archive.Entries | Where-Object { $_.FullName -ceq 'ads-launcher.exe' })
        if ($launcher.Count -ne 1) { Stop-Bootstrap 'package has no ads-launcher.exe at its root' }
        $stream = $launcher[0].Open()
        try { $packed = Get-StreamSha256 $stream $launcher[0].Length } finally { $stream.Dispose() }
        if ($packed -ne $LauncherHash) { Stop-Bootstrap 'ads-launcher.exe does not match the trusted sha256' }

        New-Item -ItemType Directory -Path $Destination | Out-Null
        $rootLock = Lock-Folder $Destination
        $folderLocks = @{}
        $root = $Destination.TrimEnd('\') + '\'
        $written = [int64] 0
        foreach ($entry in $archive.Entries) {
            $path = [IO.Path]::GetFullPath((Join-Path $Destination ($entry.FullName -replace '/', '\')))
            if (-not $path.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) {
                Stop-Bootstrap "entry leaves the target folder: $($entry.FullName)"
            }
            if ($entry.FullName.EndsWith('/')) {
                New-ExtractFolder $Destination $path.Substring($root.Length) $folderLocks
                continue
            }
            New-ExtractFolder $Destination ([IO.Path]::GetDirectoryName($path) + '\').Substring($root.Length) $folderLocks
            $in = $entry.Open()
            try {
                $out = Open-NewFile $path 1
                try {
                    try { Assert-HandleInside $out.SafeFileHandle $Destination }
                    catch { Remove-WrittenFile $out; throw }
                    $buffer = New-Object byte[] 81920
                    $count = [int64] 0
                    while (($read = $in.Read($buffer, 0, $buffer.Length)) -gt 0) {
                        $count += $read
                        $written += $read
                        if ($count -gt $entry.Length -or $written -gt $MaxBytes) { Stop-Bootstrap "entry is larger than declared: $($entry.FullName)" }
                        $out.Write($buffer, 0, $read)
                    }
                } finally { $out.Dispose() }
            } finally { $in.Dispose() }
        }

        # Verified while the folder is still held, through a handle that is checked to sit inside it.
        $stream = [IO.File]::Open((Join-Path $Destination 'ads-launcher.exe'), [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        try {
            Assert-HandleInside $stream.SafeFileHandle $Destination
            $onDisk = Get-StreamSha256 $stream $MaxBytes
        } finally { $stream.Dispose() }
        if ($onDisk -ne $LauncherHash) { Stop-Bootstrap 'extracted ads-launcher.exe does not match the trusted sha256' }
    } finally {
        $archive.Dispose()
        if ($folderLocks) { foreach ($lock in $folderLocks.Values) { $lock.Dispose() } }
        if ($rootLock) { $rootLock.Dispose() }
    }
}

function Test-PackageVersion {
    param([string] $Value)

    # Same rule as tools/package/build_package.py, so only names the packager can produce are fetched.
    $id = '(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
    $pattern = '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-' + $id + '(\.' + $id + ')*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?\z'
    return [bool] ($Value.Length -le 64 -and $Value -cmatch $pattern)
}

function Resolve-LocalPath {
    param([string] $Path)

    if (-not $Path -or $Path.Contains('::')) { return $null }
    if ($Path -match '^[\\/]{2}') { return $null }
    # Named drives and ~ resolve elsewhere than the location checked below; a later colon is a stream.
    if ($Path -match '^~($|[\\/])' -or $Path -match '^.{2,}:' -or ($Path.Contains(':') -and $Path -notmatch '^[A-Za-z]:')) { return $null }
    # A path without a drive letter resolves against the current location, which may itself be a share.
    $base = if ($Path -match '^[A-Za-z]:') { $Path } else { [string] (Get-Location).ProviderPath }
    if ($base.StartsWith('\\') -or -not (Test-LocalDrive $base)) { return $null }
    $resolved = Resolve-Path -LiteralPath $Path -ErrorAction SilentlyContinue
    if (-not $resolved -or @($resolved).Count -ne 1 -or $resolved.Provider.Name -ne 'FileSystem') { return $null }
    if (([string] $resolved.ProviderPath).StartsWith('\\') -or -not (Test-LocalDrive $resolved.ProviderPath)) { return $null }
    return $resolved.ProviderPath
}

function Get-AssetPlan {
    param([string] $Origin, [string] $Channel, [string] $Name, [string] $Folder, [string] $SignatureSuffix)

    $files = @("ads-$Name.zip", "ads-$Name.update.json", "ads-$Name.update.json$SignatureSuffix")
    $remote = $Origin -match '^https://[^/]'
    if (-not $remote) {
        if ($Origin -match '^[A-Za-z][A-Za-z0-9+.-]*://' -or $Origin -match '^[\\/]{2}') {
            Stop-Bootstrap 'source must be https or a local folder'
        }
        $originFull = Resolve-LocalPath $Origin
        if (-not $originFull -or -not (Test-Path -LiteralPath $originFull -PathType Container)) { Stop-Bootstrap 'source folder not found' }
        if ($originFull.StartsWith('\\')) { Stop-Bootstrap 'source must be https or a local folder' }
        Assert-NoLinkInPath $originFull
    }
    foreach ($file in $files) {
        $from = if ($remote) { "$($Origin.TrimEnd('/'))/$Channel/$file" } else { Join-Path (Join-Path $originFull $Channel) $file }
        [pscustomobject]@{ Name = $file; From = $from; To = (Join-Path $Folder $file); Remote = $remote }
    }
}

function Resolve-Redirect {
    param([Uri] $Current, [string] $Location)

    $next = $null
    if (-not [Uri]::TryCreate($Current, $Location, [ref] $next)) { Stop-Bootstrap 'invalid redirect target' }
    if ($next.Scheme -ne 'https') { Stop-Bootstrap "redirect leaves https: $($Current.Host)" }
    return $next
}

function Open-Remote {
    param([string] $Uri, [string] $Method)

    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $current = [Uri] $Uri
    for ($hop = 0; $hop -le 5; $hop++) {
        $request = [Net.HttpWebRequest]::Create($current)
        $request.Method = $Method
        $request.AllowAutoRedirect = $false
        $request.Timeout = 60000
        try { $response = $request.GetResponse() }
        catch [Net.WebException] {
            $response = $_.Exception.Response
            if (-not $response) { throw }
        }
        $code = [int] $response.StatusCode
        if ($code -in 301, 302, 303, 307, 308) {
            $location = $response.Headers['Location']
            $response.Dispose()
            if (-not $location) { Stop-Bootstrap 'redirect without a location' }
            $current = Resolve-Redirect $current $location
            continue
        }
        if ($code -lt 200 -or $code -gt 299) {
            $response.Dispose()
            Stop-Bootstrap "server answered $code"
        }
        return $response
    }
    Stop-Bootstrap 'too many redirects'
}

function Test-Asset {
    param($Asset)

    if ($Asset.Remote) {
        try { (Open-Remote $Asset.From 'HEAD').Dispose() }
        catch { Stop-Bootstrap "asset not reachable: $($Asset.Name) ($($_.Exception.Message))" }
    } else {
        if (-not (Test-Path -LiteralPath $Asset.From -PathType Leaf)) { Stop-Bootstrap "asset not found or a link: $($Asset.Name)" }
        Assert-NoLinkInPath $Asset.From
    }
}

function Confirm-DownloadAssets {
    param($Assets)

    foreach ($asset in $Assets) { if (-not $asset.Remote) { Test-Asset $asset } }
}

function Copy-Limited {
    param([IO.Stream] $In, [string] $Path, [int64] $MaxBytes, [string] $Name, [string] $Root)

    try { $out = Open-NewFile $Path 0 }
    catch [IO.IOException] { Stop-Bootstrap "file already exists in the target folder: $Name" }
    try {
        try { Assert-HandleInside $out.SafeFileHandle $Root }
        catch { Remove-WrittenFile $out; throw }
        $buffer = New-Object byte[] 81920
        $total = [int64] 0
        while ($true) {
            $want = [int] [Math]::Min([int64] $buffer.Length, $MaxBytes - $total + 1)
            $read = $In.Read($buffer, 0, $want)
            if ($read -le 0) { break }
            if ($total + $read -gt $MaxBytes) { Stop-Bootstrap "asset has an unexpected size: $Name" }
            $out.Write($buffer, 0, $read)
            $total += $read
        }
        if ($total -le 0) { Stop-Bootstrap "asset has an unexpected size: $Name" }
    } finally { $out.Dispose() }
}

function Save-Asset {
    param($Asset, [string] $Folder, [int64] $MaxBytes)

    Assert-NoLinkInPath $Folder
    if ($Asset.Remote) {
        $response = Open-Remote $Asset.From 'GET'
        try {
            if ($response.ContentLength -gt $MaxBytes) { Stop-Bootstrap "asset has an unexpected size: $($Asset.Name)" }
            $stream = $response.GetResponseStream()
            try { Copy-Limited $stream $Asset.To $MaxBytes $Asset.Name $Folder } finally { $stream.Dispose() }
        } finally { $response.Dispose() }
    } else {
        Test-Asset $Asset
        $stream = [IO.File]::Open($Asset.From, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        try { Copy-Limited $stream $Asset.To $MaxBytes $Asset.Name $Folder } finally { $stream.Dispose() }
    }
}

if (-not $Config) { $Config = Join-Path $PSScriptRoot '..\defaults\installer.toml' }
$configPath = Resolve-LocalPath $Config
if (-not $configPath -or -not (Test-Path -LiteralPath $configPath -PathType Leaf)) { Stop-Bootstrap 'config file not found' }
Assert-NoLinkInPath $configPath
$settings = Read-InstallerConfig $configPath
if (-not $Source) { $Source = [string] $settings['bootstrap_source'] }
if (-not $Mode) { $Mode = [string] $settings['bootstrap_mode'] }
if ($Mode -notin @('check', 'download')) { Stop-Bootstrap 'bootstrap_mode must be check or download' }
if (-not $Source) { Stop-Bootstrap 'no source configured: set bootstrap_source or pass -Source' }
$channel = [string] $settings['package_channel']
if ($channel -notin @('prerelease', 'stable')) { Stop-Bootstrap 'package_channel must be prerelease or stable' }
if ($Version -notmatch '^[0-9A-Za-z][0-9A-Za-z.+-]{0,63}$') { Stop-Bootstrap 'version has unsafe characters' }
if (-not (Test-PackageVersion $Version)) { Stop-Bootstrap 'version must be a semantic version such as 0.1.0-dev.1' }
$suffix = [string] $settings['manifest_signature_suffix']
if ($suffix -notmatch '^\.[A-Za-z0-9_-][A-Za-z0-9._-]*$' -or $suffix.EndsWith('.') -or $suffix.Contains('..')) {
    Stop-Bootstrap 'manifest_signature_suffix must be a file extension such as .sig'
}
$maxAsset = Get-IntSetting $settings 'bootstrap_max_asset_bytes' 1 4294967296
$maxEntries = Get-IntSetting $settings 'bootstrap_max_entries' 1 100000
$maxExtracted = Get-IntSetting $settings 'bootstrap_max_extracted_bytes' 1 8589934592
if ($Mode -eq 'download' -and -not $LauncherSha256) {
    Stop-Bootstrap 'launcher sha256 missing: pass -LauncherSha256 with the value from the independent channel'
}
if ($LauncherSha256 -and $LauncherSha256 -notmatch '^[0-9A-Fa-f]{64}$') { Stop-Bootstrap 'launcher sha256 must be 64 hex characters' }

$folder = Resolve-TargetFolder $Target

$keyPath = Resolve-LocalPath $PublicKey
if (-not $keyPath -or -not (Test-Path -LiteralPath $keyPath -PathType Leaf)) { Stop-Bootstrap 'public key file not found' }
if ($keyPath.StartsWith('\\')) { Stop-Bootstrap 'public key must be a local file' }
Assert-NoLinkInPath $keyPath
if ($keyPath.StartsWith($folder + '\', [StringComparison]::OrdinalIgnoreCase)) { Stop-Bootstrap 'public key must come from outside the target folder' }
if ((Get-Item -LiteralPath $keyPath).Length -gt 1024) { Stop-Bootstrap 'public key file is too large' }
$sha = [Security.Cryptography.SHA256]::Create()
try { $keyHash = ([BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($keyPath))) -replace '-', '').ToLowerInvariant() } finally { $sha.Dispose() }

$assets = @(Get-AssetPlan $Source $channel $Version $folder $suffix)
if ($Mode -eq 'check') {
    $assets | ForEach-Object { Test-Asset $_ }
    Write-Output "check only, nothing was written: target folder and $($assets.Count) assets are usable"
} else {
    Confirm-DownloadAssets $assets
    $folderLock = Open-TargetFolder $folder
    try {
        $assets | ForEach-Object { Save-Asset $_ $folder $maxAsset }
        $extractTo = Join-Path $folder "ads-$Version"
        Expand-Package $assets[0].To $extractTo $maxEntries $maxExtracted $LauncherSha256.ToLowerInvariant()
    } finally { $folderLock.Dispose() }
    Write-Output "prepared: $folder"
    Write-Output "extracted: $extractTo (nothing was run)"
    Write-Output "launcher sha256 matches the trusted value"
}
Write-Output "public key sha256: $keyHash"
