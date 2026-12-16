#requires -Version 5.1
[CmdletBinding()]
param(
    [string]$ConfigFile = '',
    [string]$BindAddr = '127.0.0.1:3007',
    [string]$AllowCidrs = '',
    [int]$CdpPort = 9222,
    [string]$TokenFile = '',
    [string]$StateDir = '',
    [int]$MaxConcurrency = 1,
    [int]$DefaultTtlSec = 600,
    [string]$SelectorsFile = '',
    [string]$NotifyWebhook = '',
    [string]$NovncUrl = '',
    [string]$GemlatchBin = '',
    [string]$LogLevel = 'info',
    [string]$LogFile = '',
    [int]$LogMaxMB = 10,
    [switch]$AutoStartChrome,
    [string]$ProfileDir = (Join-Path $env:LOCALAPPDATA 'gemlatch-chrome-profile'),
    [string]$ProfileName = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $scriptDir '..')).ProviderPath

if ([string]::IsNullOrWhiteSpace($TokenFile)) {
    $TokenFile = Join-Path $repoRoot '.runtime\broker.token'
}
if ([string]::IsNullOrWhiteSpace($StateDir)) {
    $StateDir = Join-Path $repoRoot '.runtime\broker'
}

if ([string]::IsNullOrWhiteSpace($GemlatchBin)) {
    $cmd = Get-Command gemlatch.exe -ErrorAction SilentlyContinue
    if ($null -ne $cmd) {
        $GemlatchBin = $cmd.Source
    } elseif (Test-Path -LiteralPath (Join-Path $repoRoot 'gemlatch.exe') -PathType Leaf) {
        $GemlatchBin = Join-Path $repoRoot 'gemlatch.exe'
    } elseif (Test-Path -LiteralPath (Join-Path $repoRoot 'target\release\gemlatch.exe') -PathType Leaf) {
        $GemlatchBin = Join-Path $repoRoot 'target\release\gemlatch.exe'
    } else {
        throw 'start-broker.ps1: gemlatch.exe not found. Put gemlatch.exe on PATH, in repo root, or pass -GemlatchBin.'
    }
}

$cdpReady = $false
try {
    $ver = Invoke-RestMethod -Uri "http://127.0.0.1:$CdpPort/json/version" -TimeoutSec 2 -Proxy $null
    if ($null -ne $ver) { $cdpReady = $true }
} catch { }

if (-not $cdpReady) {
    if ($AutoStartChrome) {
        Write-Host "Chrome CDP on 127.0.0.1:$CdpPort is not reachable; launching via start-chrome.ps1..." -ForegroundColor Yellow
        $chromeParams = @{ CdpPort = $CdpPort; ProfileDir = $ProfileDir }
        if (-not [string]::IsNullOrWhiteSpace($ProfileName)) { $chromeParams['ProfileName'] = $ProfileName }
        & (Join-Path $scriptDir 'start-chrome.ps1') @chromeParams
    } else {
        Write-Warning "Chrome CDP on 127.0.0.1:$CdpPort is not reachable yet. Start Chrome via .\scripts\start-chrome.ps1 or pass -AutoStartChrome."
    }
}

$brokerArgs = @('broker')
if (-not [string]::IsNullOrWhiteSpace($ConfigFile)) {
    $brokerArgs += @('--config', $ConfigFile)
} else {
    $brokerArgs += @(
        '--bind', $BindAddr,
        '--cdp-port', $CdpPort.ToString(),
        '--token-file', $TokenFile,
        '--state-dir', $StateDir,
        '--max-concurrency', $MaxConcurrency.ToString(),
        '--default-ttl-sec', $DefaultTtlSec.ToString()
    )
}

if (-not [string]::IsNullOrWhiteSpace($AllowCidrs)) {
    $brokerArgs += @('--allow-cidrs', $AllowCidrs)
}
if (-not [string]::IsNullOrWhiteSpace($SelectorsFile)) {
    $brokerArgs += @('--selectors', $SelectorsFile)
}
if (-not [string]::IsNullOrWhiteSpace($NotifyWebhook)) {
    $brokerArgs += @('--notify-webhook', $NotifyWebhook)
}
if (-not [string]::IsNullOrWhiteSpace($NovncUrl)) {
    $brokerArgs += @('--novnc-url', $NovncUrl)
}
if (-not [string]::IsNullOrWhiteSpace($LogLevel)) {
    $brokerArgs += @('--log-level', $LogLevel)
}
if (-not [string]::IsNullOrWhiteSpace($LogFile)) {
    $brokerArgs += @('--log-file', $LogFile, '--log-max-mb', $LogMaxMB.ToString())
}

Write-Host ("Starting gemlatch broker on {0} (cdp=127.0.0.1:{1}, token={2})..." -f $BindAddr, $CdpPort, $TokenFile) -ForegroundColor Cyan
& $GemlatchBin @brokerArgs
exit $LASTEXITCODE
