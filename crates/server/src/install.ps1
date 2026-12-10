# Usage: .\install.ps1 [-Server <url>] [-Token <token>] [-Probe] [-NoSchedule]
param(
    [string]$Server = __PUBLIC_URL__,
    [string]$Token,
    [switch]$Probe,
    [switch]$NoSchedule
)

$ErrorActionPreference = 'Stop'
$Server = $Server.TrimEnd('/')
if (-not $PSBoundParameters.ContainsKey('Token')) {
    $secureToken = Read-Host 'Ingest token' -AsSecureString
    $Token = ([pscredential]::new('token', $secureToken)).GetNetworkCredential().Password
}
$Token = $Token.Trim()
if (!$Token) { throw 'Ingest token must not be empty. Pass -Token <ingest_token>.' }
$binDir = Join-Path $env:LOCALAPPDATA 'agy-fam\bin'
$agent = Join-Path $binDir 'agy-agent.exe'
New-Item -ItemType Directory -Path $binDir -Force | Out-Null
$download = Join-Path $binDir ('.agy-agent-' + [guid]::NewGuid().ToString() + '.tmp')
try {
    Invoke-WebRequest -UseBasicParsing -Uri "$Server/dl/agy-agent-windows-x86_64.exe" -OutFile $download
    Move-Item -LiteralPath $download -Destination $agent -Force
} finally {
    Remove-Item -LiteralPath $download -Force -ErrorAction SilentlyContinue
}

$initArgs = @('init', '--server', $Server, '--token', $Token)
if (-not $NoSchedule) { $initArgs += '--schedule' }
if ($Probe) { $initArgs += '--probe' }
& $agent @initArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

& $agent sync
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
