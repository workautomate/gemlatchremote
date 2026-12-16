#requires -Version 5.1
<#
.SYNOPSIS
    Register or remove a Windows Scheduled Task for the GemLatch Broker watchdog.

.DESCRIPTION
    Runs `scripts\watch-gemlatch.ps1` hidden at user logon with Windows Task Scheduler
    pitfalls disabled (ExecutionTimeLimit = PT0S so tasks are not killed after 3 days,
    and battery restrictions disabled).
#>
[CmdletBinding()]
param(
    [string]$TaskName = 'GemLatchBrokerWatchdog',
    [string]$ConfigFile = '',
    [string]$BindAddr = '127.0.0.1:3007',
    [string]$AllowCidrs = '',
    [int]$CdpPort = 9222,
    [string]$ProfileDir = (Join-Path $env:LOCALAPPDATA 'gemlatch-chrome-profile'),
    [string]$ProfileName = '',
    [string]$GemlatchBin = '',
    [string]$NotifyWebhook = '',
    [string]$NovncUrl = '',
    [string]$CloudflaredTunnelName = '',
    [string]$CloudflaredTokenFile = '',
    [int]$MaxConcurrency = 1,
    [int]$DefaultTtlSec = 600,
    [string]$LogDir = '',
    [string]$BrokerLogLevel = 'info',
    [switch]$Uninstall
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($Uninstall) {
    $existing = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($null -eq $existing) {
        Write-Host "Scheduled task '$TaskName' does not exist." -ForegroundColor Yellow
        exit 0
    }
    Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Host "Removed scheduled task '$TaskName'." -ForegroundColor Green
    exit 0
}

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$watchScript = (Resolve-Path -LiteralPath (Join-Path $scriptDir 'watch-gemlatch.ps1')).ProviderPath

$psArgs = @(
    '-NoProfile',
    '-NonInteractive',
    '-ExecutionPolicy', 'Bypass',
    '-WindowStyle', 'Hidden',
    '-File', ('"{0}"' -f $watchScript),
    '-BindAddr', ('"{0}"' -f $BindAddr),
    '-CdpPort', $CdpPort.ToString(),
    '-ProfileDir', ('"{0}"' -f $ProfileDir)
)
if (-not [string]::IsNullOrWhiteSpace($ProfileName)) {
    $psArgs += @('-ProfileName', ('"{0}"' -f $ProfileName))
}
if (-not [string]::IsNullOrWhiteSpace($ConfigFile)) {
    $psArgs += @('-ConfigFile', ('"{0}"' -f $ConfigFile))
}
if (-not [string]::IsNullOrWhiteSpace($AllowCidrs)) {
    $psArgs += @('-AllowCidrs', ('"{0}"' -f $AllowCidrs))
}
if (-not [string]::IsNullOrWhiteSpace($GemlatchBin)) {
    $psArgs += @('-GemlatchBin', ('"{0}"' -f $GemlatchBin))
}
if (-not [string]::IsNullOrWhiteSpace($NotifyWebhook)) {
    $psArgs += @('-NotifyWebhook', ('"{0}"' -f $NotifyWebhook))
}
if (-not [string]::IsNullOrWhiteSpace($NovncUrl)) {
    $psArgs += @('-NovncUrl', ('"{0}"' -f $NovncUrl))
}
if (-not [string]::IsNullOrWhiteSpace($CloudflaredTunnelName)) {
    $psArgs += @('-CloudflaredTunnelName', ('"{0}"' -f $CloudflaredTunnelName))
}
if (-not [string]::IsNullOrWhiteSpace($CloudflaredTokenFile)) {
    $psArgs += @('-CloudflaredTokenFile', ('"{0}"' -f $CloudflaredTokenFile))
}
if ($MaxConcurrency -gt 1) {
    $psArgs += @('-MaxConcurrency', $MaxConcurrency.ToString())
}
if ($DefaultTtlSec -ne 600) {
    $psArgs += @('-DefaultTtlSec', $DefaultTtlSec.ToString())
}
if (-not [string]::IsNullOrWhiteSpace($LogDir)) {
    $psArgs += @('-LogDir', ('"{0}"' -f $LogDir))
}
if (-not [string]::IsNullOrWhiteSpace($BrokerLogLevel)) {
    $psArgs += @('-BrokerLogLevel', ('"{0}"' -f $BrokerLogLevel))
}

$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument ($psArgs -join ' ')
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -StartWhenAvailable `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -RestartCount 3 `
    -RestartInterval (New-TimeSpan -Minutes 1)

Register-ScheduledTask `
    -TaskName $TaskName `
    -Action $action `
    -Trigger $trigger `
    -Settings $settings `
    -Description 'Self-healing watchdog for GemLatch Chrome CDP + Remote Broker (+ optional cloudflared).' `
    -Force | Out-Null

Write-Host "Registered scheduled task '$TaskName' (runs at logon for $env:USERNAME)." -ForegroundColor Green
Write-Host "Start immediately: Start-ScheduledTask -TaskName '$TaskName'" -ForegroundColor Cyan
Write-Host "Uninstall later:   .\scripts\install-windows-task.ps1 -TaskName '$TaskName' -Uninstall" -ForegroundColor Cyan
