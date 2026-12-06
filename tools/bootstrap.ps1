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
    [string] $Config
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
            if ($raw -match '^"([^"]*)"') {
                $values[$key] = $Matches[1]
            } elseif ($raw -match '^(\d+)\b') {
                $values[$key] = [int64] $Matches[1]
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
        if ($segment -match '^(?i:con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$') { return "reserved name in entry: $Name" }
    }
    $mode = ($Attributes -shr 16) -band 0xF000
    if ($mode -ne 0 -and $mode -ne 0x8000 -and $mode -ne 0x4000) { return "link or special file in archive: $Name" }
    if ($Attributes -band 0x400) { return "reparse point in archive: $Name" }
    return $null
}

function Expand-Package {
    param([string] $ZipPath, [string] $Destination, [int64] $MaxEntries, [int64] $MaxBytes)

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
}

function Get-AssetPlan {
    param([string] $Origin, [string] $Channel, [string] $Name, [string] $Folder)

    $files = @("ads-$Name.zip", "ads-$Name.update.json", "ads-$Name.update.json.sig")
    $remote = $Origin -match '^https://[^/]'
    if ($Origin -match '^[A-Za-z][A-Za-z0-9+.-]*://' -and -not $remote) { Stop-Bootstrap 'source must be https or a local folder' }
    if (-not $remote) {
        if (-not (Test-Path -LiteralPath $Origin -PathType Container)) { Stop-Bootstrap 'source folder not found' }
        Assert-NoLinkInPath ([IO.Path]::GetFullPath($Origin))
    }
    foreach ($file in $files) {
        $from = if ($remote) { "$($Origin.TrimEnd('/'))/$Channel/$file" } else { Join-Path (Join-Path $Origin $Channel) $file }
        [pscustomobject]@{ Name = $file; From = $from; To = (Join-Path $Folder $file); Remote = $remote }
    }
}

function Test-Asset {
    param($Asset)

    if ($Asset.Remote) {
        try { Invoke-WebRequest -Uri $Asset.From -Method Head -UseBasicParsing -MaximumRedirection 5 | Out-Null }
        catch { Stop-Bootstrap "asset not reachable: $($Asset.Name)" }
    } elseif (-not (Test-Path -LiteralPath $Asset.From -PathType Leaf) -or (Test-ReparsePoint $Asset.From)) {
        Stop-Bootstrap "asset not found or a link: $($Asset.Name)"
    }
}

function Save-Asset {
    param($Asset, [int64] $MaxBytes)

    if ($Asset.Remote) {
        $response = Invoke-WebRequest -Uri $Asset.From -OutFile $Asset.To -UseBasicParsing -MaximumRedirection 5 -PassThru
        $final = $response.BaseResponse.RequestMessage.RequestUri
        if ($final -and $final.Scheme -ne 'https') { Stop-Bootstrap "download left https: $($Asset.Name)" }
    } else {
        Copy-Item -LiteralPath $Asset.From -Destination $Asset.To
    }
    $length = (Get-Item -LiteralPath $Asset.To).Length
    if ($length -le 0 -or $length -gt $MaxBytes) { Stop-Bootstrap "asset has an unexpected size: $($Asset.Name)" }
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

$folder = Resolve-TargetFolder $Target

if (-not (Test-Path -LiteralPath $PublicKey -PathType Leaf)) { Stop-Bootstrap 'public key file not found' }
$keyPath = [IO.Path]::GetFullPath($PublicKey)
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
    if (-not (Test-Path -LiteralPath $folder)) { New-Item -ItemType Directory -Path $folder | Out-Null }
    $assets | ForEach-Object { Save-Asset $_ $maxAsset }
    $extractTo = Join-Path $folder "ads-$Version"
    Expand-Package $assets[0].To $extractTo $maxEntries $maxExtracted
    Write-Output "prepared: $folder"
    Write-Output "extracted: $extractTo (nothing was run)"
}
Write-Output "public key sha256: $keyHash"
