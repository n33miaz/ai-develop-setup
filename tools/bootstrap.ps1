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
        if ($line -match '^\s*([a-z0-9_]+)\s*=\s*(.*?)\s*$') {
            $key = $Matches[1]
            $raw = $Matches[2]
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

function Resolve-TargetFolder {
    param([string] $Path)

    if ($Path -match '[\x00-\x1f<>"|?*]' -or $Path.StartsWith('\\') -or $Path.StartsWith('//')) {
        Stop-Bootstrap 'target path is not a plain local path'
    }
    if (-not [IO.Path]::IsPathRooted($Path) -or $Path -notmatch '^[A-Za-z]:[\\/]') {
        Stop-Bootstrap 'target path must be absolute with a drive letter'
    }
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
    return $full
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

function Assert-ZipDirectoryWithinLimit {
    param([string] $ZipPath, [int64] $MaxEntries)

    $file = [IO.File]::Open($ZipPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $tail = [Math]::Min($file.Length, 65557)
        $buffer = New-Object byte[] $tail
        [void] $file.Seek(-$tail, [IO.SeekOrigin]::End)
        $filled = 0
        while ($filled -lt $tail) {
            $got = $file.Read($buffer, $filled, $tail - $filled)
            if ($got -le 0) { break }
            $filled += $got
        }
    } finally { $file.Dispose() }
    for ($i = $tail - 22; $i -ge 0; $i--) {
        if ($buffer[$i] -eq 0x50 -and $buffer[$i + 1] -eq 0x4B -and $buffer[$i + 2] -eq 5 -and $buffer[$i + 3] -eq 6) {
            $count = [int64] [BitConverter]::ToUInt16($buffer, $i + 10)
            $size = [int64] [BitConverter]::ToUInt32($buffer, $i + 12)
            if ($count -eq 0xFFFF -or $size -eq 0xFFFFFFFFL) { Stop-Bootstrap 'archive has too many entries' }
            if ($count -gt $MaxEntries -or $size -gt ($MaxEntries * 1024)) { Stop-Bootstrap 'archive has too many entries' }
            return
        }
    }
    Stop-Bootstrap 'archive directory not found'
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
        $root = $Destination.TrimEnd('\') + '\'
        $written = [int64] 0
        foreach ($entry in $archive.Entries) {
            $path = [IO.Path]::GetFullPath((Join-Path $Destination ($entry.FullName -replace '/', '\')))
            if (-not $path.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) {
                Stop-Bootstrap "entry leaves the target folder: $($entry.FullName)"
            }
            if ($entry.FullName.EndsWith('/')) {
                New-Item -ItemType Directory -Force -Path $path | Out-Null
                continue
            }
            New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($path)) | Out-Null
            $in = $entry.Open()
            try {
                $out = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
                try {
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
    } finally { $archive.Dispose() }

    $stream = [IO.File]::Open((Join-Path $Destination 'ads-launcher.exe'), [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try { $onDisk = Get-StreamSha256 $stream $MaxBytes } finally { $stream.Dispose() }
    if ($onDisk -ne $LauncherHash) { Stop-Bootstrap 'extracted ads-launcher.exe does not match the trusted sha256' }
}

function Resolve-LocalPath {
    param([string] $Path)

    if (-not $Path -or $Path.Contains('::')) { return $null }
    if ($Path.StartsWith('\\') -or $Path.StartsWith('//')) { return $null }
    $resolved = Resolve-Path -LiteralPath $Path -ErrorAction SilentlyContinue
    if (-not $resolved -or @($resolved).Count -ne 1 -or $resolved.Provider.Name -ne 'FileSystem') { return $null }
    return $resolved.ProviderPath
}

function Get-AssetPlan {
    param([string] $Origin, [string] $Channel, [string] $Name, [string] $Folder)

    $files = @("ads-$Name.zip", "ads-$Name.update.json", "ads-$Name.update.json.sig")
    $remote = $Origin -match '^https://[^/]'
    if (-not $remote) {
        if ($Origin -match '^[A-Za-z][A-Za-z0-9+.-]*://' -or $Origin.StartsWith('\\') -or $Origin.StartsWith('//')) {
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

function Copy-Limited {
    param([IO.Stream] $In, [string] $Path, [int64] $MaxBytes, [string] $Name)

    try { $out = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None) }
    catch [IO.IOException] { Stop-Bootstrap "file already exists in the target folder: $Name" }
    try {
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
    } finally { $out.Dispose() }
    if ($total -le 0) { Stop-Bootstrap "asset has an unexpected size: $Name" }
}

function Save-Asset {
    param($Asset, [string] $Folder, [int64] $MaxBytes)

    Assert-NoLinkInPath $Folder
    if ($Asset.Remote) {
        $response = Open-Remote $Asset.From 'GET'
        try {
            if ($response.ContentLength -gt $MaxBytes) { Stop-Bootstrap "asset has an unexpected size: $($Asset.Name)" }
            $stream = $response.GetResponseStream()
            try { Copy-Limited $stream $Asset.To $MaxBytes $Asset.Name } finally { $stream.Dispose() }
        } finally { $response.Dispose() }
    } else {
        Test-Asset $Asset
        $stream = [IO.File]::Open($Asset.From, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        try { Copy-Limited $stream $Asset.To $MaxBytes $Asset.Name } finally { $stream.Dispose() }
    }
}

if (-not $Config) { $Config = Join-Path $PSScriptRoot '..\defaults\installer.toml' }
$settings = Read-InstallerConfig $Config
if (-not $Source) { $Source = [string] $settings['bootstrap_source'] }
if (-not $Mode) { $Mode = [string] $settings['bootstrap_mode'] }
if ($Mode -notin @('check', 'download')) { Stop-Bootstrap 'bootstrap_mode must be check or download' }
if (-not $Source) { Stop-Bootstrap 'no source configured: set bootstrap_source or pass -Source' }
$channel = [string] $settings['package_channel']
if ($channel -notin @('prerelease', 'stable')) { Stop-Bootstrap 'package_channel must be prerelease or stable' }
if ($Version -notmatch '^[0-9A-Za-z][0-9A-Za-z.+-]{0,63}$') { Stop-Bootstrap 'version has unsafe characters' }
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

$assets = @(Get-AssetPlan $Source $channel $Version $folder)
if ($Mode -eq 'check') {
    $assets | ForEach-Object { Test-Asset $_ }
    Write-Output "check only, nothing was written: target folder and $($assets.Count) assets are usable"
} else {
    $assets | ForEach-Object { Test-Asset $_ }
    if (-not (Test-Path -LiteralPath $folder)) { New-Item -ItemType Directory -Path $folder | Out-Null }
    $assets | ForEach-Object { Save-Asset $_ $folder $maxAsset }
    $extractTo = Join-Path $folder "ads-$Version"
    Expand-Package $assets[0].To $extractTo $maxEntries $maxExtracted $LauncherSha256.ToLowerInvariant()
    Write-Output "prepared: $folder"
    Write-Output "extracted: $extractTo (nothing was run)"
    Write-Output "launcher sha256 matches the trusted value"
}
Write-Output "public key sha256: $keyHash"
