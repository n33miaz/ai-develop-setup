# Static checks of one script, run inside Windows PowerShell 5.1 by tools/check_script.py.
# Prints a JSON array of findings: code, line, message. ASCII only on purpose.
param([Parameter(Mandatory = $true)][string]$File)

[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
if ($env:ADS_CHECK_PATH) { $env:PATH = $env:ADS_CHECK_PATH }
$avoid = @()
if ($env:ADS_CHECK_AVOID) { $avoid = $env:ADS_CHECK_AVOID -split ';' | Where-Object { $_ } }

$pathParams = @()
if ($env:ADS_CHECK_PATH_PARAMS) { $pathParams = $env:ADS_CHECK_PATH_PARAMS -split ';' | Where-Object { $_ } }

$Ast = [System.Management.Automation.Language.Parser]
$found = New-Object System.Collections.ArrayList
function Add-Finding($code, $line, $message) {
    [void]$found.Add([ordered]@{ code = $code; line = [int]$line; message = [string]$message })
}

$tokens = $null
$errors = $null
$tree = $Ast::ParseFile($File, [ref]$tokens, [ref]$errors)
foreach ($e in $errors) { Add-Finding 'parse-error' $e.Extent.StartLineNumber $e.Message }

if ($tree) {
    if ($tree.ScriptRequirements -and $tree.ScriptRequirements.IsElevationRequired) {
        Add-Finding 'requires-admin' 1 '#Requires -RunAsAdministrator makes the script fail in a normal console.'
    }
    $own = @($tree.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $true) | ForEach-Object { $_.Name })
    $relative = '^\.{1,2}[\\/]'
    # A drive or scheme, a root, the home folder or a provider path ignores the console folder.
    $anchored = '^([\w.-]+:|[\\/~])|::'
    $moved = $false

    foreach ($s in $tree.FindAll({ param($n) $n -is [System.Management.Automation.Language.StringConstantExpressionAst] }, $true)) {
        if ($s.Value -match $relative) {
            Add-Finding 'relative-path' $s.Extent.StartLineNumber "Relative path '$($s.Value)': it follows the console folder (System32 when elevated); use `$PSScriptRoot."
        }
    }

    foreach ($c in $tree.FindAll({ param($n) $n -is [System.Management.Automation.Language.CommandAst] }, $true)) {
        $name = $c.GetCommandName()
        if (-not $name -or $name -match $relative -or $own -contains $name) { continue }
        $line = $c.Extent.StartLineNumber
        if ($avoid -contains $name) {
            Add-Finding 'avoid-command' $line "$name is not allowed here (a pasted secret can arrive truncated)."
        }
        $info = Get-Command $name -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $info) {
            Add-Finding 'command-not-found' $line "$name does not resolve in Windows PowerShell 5.1 with the registry PATH."
            continue
        }
        # 5.1 leaves ResolvedCommand empty until the module of the target is loaded.
        if ($info.CommandType -eq 'Alias') {
            $target = @($info.ResolvedCommand, (Get-Command $info.Definition -ErrorAction SilentlyContinue)) | Where-Object { $_ } | Select-Object -First 1
            if ($target) { $info = $target }
        }
        if ($info.CommandType -notin 'Cmdlet', 'Function', 'ExternalScript') { continue }
        if ($info.Name -in 'Set-Location', 'Push-Location' -and $c.Extent.Text -match '\$\{?PSScriptRoot') { $moved = $true }
        $params = $info.Parameters
        if (-not $params -or $info.CommandType -eq 'ExternalScript') { continue }

        $items = $c.CommandElements
        for ($i = 1; $i -lt $items.Count; $i++) {
            $item = $items[$i]
            if ($item -isnot [System.Management.Automation.Language.CommandParameterAst]) { continue }
            $given = $item.ParameterName
            $match = $null
            foreach ($key in $params.Keys) {
                $names = @($key) + @($params[$key].Aliases)
                if ($names -contains $given) { $match = $params[$key]; break }
            }
            if (-not $match) {
                $prefix = @($params.Keys | Where-Object { $_ -like "$given*" })
                if ($prefix.Count -eq 1) { $match = $params[$prefix[0]] }
            }
            if (-not $match) {
                Add-Finding 'parameter-missing' $line "$name has no parameter -$given in Windows PowerShell 5.1."
                continue
            }
            $value = $item.Argument
            if (-not $value -and ($i + 1) -lt $items.Count -and $items[$i + 1] -is [System.Management.Automation.Language.StringConstantExpressionAst]) {
                $value = $items[$i + 1]
            }
            if ($value -isnot [System.Management.Automation.Language.StringConstantExpressionAst]) { continue }
            $allowed = $null
            $type = $match.ParameterType
            if ($type.IsEnum) { $allowed = [enum]::GetNames($type) }
            $set = $match.Attributes | Where-Object { $_ -is [System.Management.Automation.ValidateSetAttribute] } | Select-Object -First 1
            if ($set) { $allowed = @($set.ValidValues) }
            if ($allowed -and ($allowed -notcontains $value.Value)) {
                Add-Finding 'parameter-value-invalid' $line "-$given $($value.Value) is not accepted by $name in Windows PowerShell 5.1."
            }
        }

        # Join-Path and Split-Path only handle text.
        if ($moved -or -not $pathParams -or $info.Name -in 'Join-Path', 'Split-Path') { continue }
        $bound = [System.Management.Automation.Language.StaticParameterBinder]::BindCommand($c, $true).BoundParameters
        foreach ($key in @($bound.Keys)) {
            if ($pathParams -notcontains $key) { continue }
            $given = $bound[$key].Value
            $values = if ($given -is [System.Management.Automation.Language.ArrayLiteralAst]) { $given.Elements } else { $given }
            foreach ($v in $values) {
                if ($v -isnot [System.Management.Automation.Language.StringConstantExpressionAst]) { continue }
                $text = $v.Value
                # `.\x` and `..\x` are already reported above, wherever they appear.
                if (-not $text -or $text -match $anchored -or $text -match $relative) { continue }
                # A bare program name is looked up on PATH.
                if ($info.Name -eq 'Start-Process' -and $text -notmatch '[\\/]') { continue }
                Add-Finding 'relative-path' $v.Extent.StartLineNumber "Relative path '$text' given to -${key}: it follows the console folder (System32 when elevated); use `$PSScriptRoot."
            }
        }
    }
}

ConvertTo-Json -InputObject @($found) -Compress -Depth 4
