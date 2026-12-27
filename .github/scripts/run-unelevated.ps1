# Sem acentos: o Windows PowerShell 5.1 le este arquivo como ANSI.
# Roda um script de teste sem elevacao: o runner do GitHub e administrador, e o iniciador do terminal web recusa isso.
# O `runas` abre outro processo e nao devolve saida nem codigo; os dois voltam por arquivo.
param(
    [Parameter(Mandatory)] [string] $Script,
    # Ultima linha que o script escreve: uma saida antecipada sem erro nao passa.
    [Parameter(Mandatory)] [string] $LastLine,
    [int] $TimeoutSeconds = 90
)
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$work = Join-Path $env:RUNNER_TEMP ('unelevated-' + [Guid]::NewGuid())
$scratch = Join-Path $root '.test-tmp'
$target = (Resolve-Path (Join-Path $root $Script)).Path
# O `cmd` troca `%NOME%` pelo valor da variavel, mesmo entre aspas.
foreach ($path in $root, $work, $target) {
    if ($path.Contains('%')) { throw "O caminho $path tem o caractere %, que o cmd interpreta." }
}
foreach ($folder in $work, $scratch) {
    $null = New-Item -ItemType Directory -Force -Path $folder
    # Sem o grupo de administradores, o usuario so escreve onde ele mesmo tem permissao.
    icacls.exe $folder /grant "${env:USERNAME}:(OI)(CI)M" /q
    if ($LASTEXITCODE -ne 0) { throw "icacls falhou em $folder." }
}
$log = Join-Path $work 'output.log'
$code = Join-Path $work 'exit-code'
$command = Join-Path $work 'run.cmd'
# O `cmd` le o arquivo na pagina de codigo do console: a 65001 e UTF-8, e aceita qualquer caractere de um caminho.
[IO.File]::WriteAllLines($command, [string[]] (@(
    '@echo off'
    'chcp 65001 > nul'
    "cd /d `"$root`""
    "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$target`" > `"$log`" 2>&1"
    # O redirecionamento vem antes: em `echo 0> arquivo`, o cmd le o 0 como numero do canal.
    "> `"$code.tmp`" echo %ERRORLEVEL%"
    "move /y `"$code.tmp`" `"$code`" > nul"
)))

# O caminho pode ter espaco. O `runas` recebe `\"` como aspas; o `cmd /s` tira o par de fora e fica com o de dentro.
# O PowerShell 7 escaparia essas barras de novo; o 5.1 ignora a variavel.
$PSNativeCommandArgumentPassing = 'Legacy'
runas.exe /trustlevel:0x20000 "cmd.exe /d /s /c \`"\`"$command\`"\`""
if ($LASTEXITCODE -ne 0) { throw "runas falhou com o codigo $LASTEXITCODE." }
$timer = [Diagnostics.Stopwatch]::StartNew()
while (!(Test-Path -LiteralPath $code) -and $timer.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
    Start-Sleep -Milliseconds 200
}
$lines = @(if (Test-Path -LiteralPath $log) { Get-Content -Encoding UTF8 -LiteralPath $log })
$lines | Write-Output
if (!(Test-Path -LiteralPath $code)) { throw "$Script nao terminou em $TimeoutSeconds s." }
$exit = (Get-Content -LiteralPath $code -Raw).Trim()
if ($exit -ne '0') { throw "$Script terminou com o codigo $exit." }
if (!$lines.Count -or $lines[-1] -ne $LastLine) { throw "$Script terminou antes da ultima linha esperada." }
