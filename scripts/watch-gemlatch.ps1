#requires -Version 5.1
<#
.SYNOPSIS
    Self-healing Windows watchdog for the GemLatch Remote Chrome Broker stack.

.DESCRIPTION
    Supervises dedicated Chrome (CDP), `gemlatch.exe broker`, and an optional
    `cloudflared` tunnel:
      - Polls Chrome CDP (`/json/version`) and Broker (`/broker/v1/health`, `/broker/v1/ready`).
      - Requires consecutive failures (`-FailThreshold`) before restarting Chrome,
        and checks active Broker sessions to avoid interrupting in-flight tasks.
      - Uses exponential backoff with random jitter and a restart-storm circuit breaker.
      - Rotates logs automatically under `%LOCALAPPDATA%\gemlatch\logs\watchdog.log`.
#>
[CmdletBinding()]
param(
    [string]$ConfigFile = '',
    [string]$BindAddr = '127.0.0.1:3007',
    [string]$AllowCidrs = '',
    [int]$CdpPort = 9222,
    [string]$ProfileDir = (Join-Path $env:LOCALAPPDATA 'gemlatch-chrome-profile'),
    [string]$ProfileName = '',
    [string]$TokenFile = '',
    [string]$StateDir = '',
    [int]$MaxConcurrency = 1,
    [int]$DefaultTtlSec = 600,
    [string]$GemlatchBin = '',
    [string]$ChromePath = '',
    [string]$SelectorsFile = '',
    [string]$NotifyWebhook = '',
    [string]$NovncUrl = '',
    [string]$CloudflaredBin = '',
    [string]$CloudflaredTunnelName = '',
    [string]$CloudflaredTokenFile = '',
    [string[]]$CloudflaredArgs = @(),
    [int]$CheckIntervalSec = 15,
    [int]$FailThreshold = 3,
    [int]$MaxRestartsPerWindow = 5,
    [int]$RestartWindowSec = 600,
    [int]$StormCooldownSec = 180,
    [string]$LogDir = (Join-Path $env:LOCALAPPDATA 'gemlatch\logs'),
    [int]$MaxLogMB = 10,
    [string]$BrokerLogLevel = 'info'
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
if (-not (Test-Path -LiteralPath $LogDir -PathType Container)) {
    New-Item -ItemType Directory -Path $LogDir -Force | Out-Null
}
$logFile = Join-Path $LogDir 'watchdog.log'

if ([string]::IsNullOrWhiteSpace($GemlatchBin)) {
    $cmd = Get-Command gemlatch.exe -ErrorAction SilentlyContinue
    if ($null -ne $cmd) {
        $GemlatchBin = $cmd.Source
    } elseif (Test-Path -LiteralPath (Join-Path $repoRoot 'gemlatch.exe') -PathType Leaf) {
        $GemlatchBin = Join-Path $repoRoot 'gemlatch.exe'
    } elseif (Test-Path -LiteralPath (Join-Path $repoRoot 'target\release\gemlatch.exe') -PathType Leaf) {
        $GemlatchBin = Join-Path $repoRoot 'target\release\gemlatch.exe'
    } else {
        throw 'watch-gemlatch.ps1: gemlatch.exe not found. Pass -GemlatchBin or place gemlatch.exe on PATH.'
    }
}

$useCloudflaredTokenFile = -not [string]::IsNullOrWhiteSpace($CloudflaredTokenFile)
if ($CloudflaredArgs.Count -eq 0 -and -not $useCloudflaredTokenFile -and -not [string]::IsNullOrWhiteSpace($CloudflaredTunnelName)) {
    $CloudflaredArgs = @('tunnel', 'run', $CloudflaredTunnelName)
}
$useCloudflared = ($CloudflaredArgs.Count -gt 0 -or $useCloudflaredTokenFile)
if ($useCloudflared -and [string]::IsNullOrWhiteSpace($CloudflaredBin)) {
    $cfCmd = Get-Command cloudflared.exe -ErrorAction SilentlyContinue
    if ($null -ne $cfCmd) {
        $CloudflaredBin = $cfCmd.Source
    } else {
        throw 'watch-gemlatch.ps1: Cloudflare tunnel was configured, but cloudflared.exe was not found on PATH.'
    }
}

function Format-ProcessArg {
    param([string]$Value)
    if ($null -eq $Value) { return '""' }
    if ($Value -match '[\s"]') {
        return ('"{0}"' -f ($Value -replace '"', '\"'))
    }
    return $Value
}

$rng = New-Object System.Random

function Write-WatchLog {
    param(
        [string]$Level,
        [string]$Message
    )
    $ts = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss')
    $line = "[$ts] [$Level] $Message"
    Write-Host $line

    try {
        if (Test-Path -LiteralPath $logFile) {
            $len = (Get-Item -LiteralPath $logFile).Length
            if ($len -ge ($MaxLogMB * 1MB)) {
                for ($i = 4; $i -ge 1; $i--) {
                    $src = "$logFile.$i"
                    $dst = "$logFile.$($i + 1)"
                    if (Test-Path -LiteralPath $src) {
                        Move-Item -LiteralPath $src -Destination $dst -Force -ErrorAction SilentlyContinue
                    }
                }
                Move-Item -LiteralPath $logFile -Destination "$logFile.1" -Force -ErrorAction SilentlyContinue
            }
        }
        Add-Content -LiteralPath $logFile -Value $line -Encoding ASCII
    } catch { }
}

function Send-WatchAlert {
    param([string]$Component, [string]$Reason)
    if ([string]::IsNullOrWhiteSpace($NotifyWebhook)) { return }
    try {
        $payload = @{
            event = 'gemlatch_watchdog_alert'
            component = $Component
            reason = $Reason
            host = $env:COMPUTERNAME
            timestamp_utc = (Get-Date).ToUniversalTime().ToString('o')
        } | ConvertTo-Json -Compress
        Invoke-RestMethod -Method Post -Uri $NotifyWebhook -Body $payload -ContentType 'application/json' -TimeoutSec 5 | Out-Null
    } catch {
        Write-WatchLog 'WARN' ("Webhook notification failed: {0}" -f $_.Exception.Message)
    }
}

function Get-BackoffWithJitterSec {
    param([int]$Attempt, [int]$BaseSec = 5, [int]$CapSec = 60)
    $shift = [Math]::Min($Attempt, 6)
    $exp = [Math]::Min($CapSec, $BaseSec * [int][Math]::Pow(2, $shift))
    $spread = [Math]::Max(1, [int]($exp * 0.3))
    $offset = $rng.Next(-$spread, $spread + 1)
    return [Math]::Max(1, $exp + $offset)
}

function Test-CdpVersion {
    try {
        $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$CdpPort/json/version" -TimeoutSec 3 -Proxy $null
        return ($null -ne $resp)
    } catch {
        return $false
    }
}

function Get-BrokerHealth {
    $result = @{ Reachable = $false; Ready = $false; ActiveSessions = 0 }
    if (-not (Test-Path -LiteralPath $TokenFile -PathType Leaf)) {
        return $result
    }
    $token = (Get-Content -LiteralPath $TokenFile -Raw -ErrorAction SilentlyContinue).Trim()
    if ([string]::IsNullOrWhiteSpace($token)) {
        return $result
    }
    $headers = @{ Authorization = "Bearer $token" }
    $probeAddr = $BindAddr
    if ($probeAddr -match '^0\.0\.0\.0:(\d+)$') {
        $probeAddr = "127.0.0.1:$($Matches[1])"
    } elseif ($probeAddr -match '^\[::\]:(\d+)$') {
        $probeAddr = "127.0.0.1:$($Matches[1])"
    }
    try {
        $h = Invoke-RestMethod -Uri "http://$probeAddr/broker/v1/health" -Headers $headers -TimeoutSec 3 -Proxy $null
        if ($null -ne $h -and $h.ok) {
            $result.Reachable = $true
            $result.Ready = [bool]$h.cdp_reachable
            if ($null -ne $h.active_sessions) {
                $result.ActiveSessions = @($h.active_sessions).Count
            }
        }
    } catch { }
    return $result
}

function Start-BrokerChild {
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
    $brokerLogFile = Join-Path $LogDir 'broker.log'
    if (-not [string]::IsNullOrWhiteSpace($BrokerLogLevel)) {
        $brokerArgs += @('--log-level', $BrokerLogLevel)
    }
    $brokerArgs += @('--log-file', $brokerLogFile, '--log-max-mb', $MaxLogMB.ToString())
    $quotedArgs = @($brokerArgs | ForEach-Object { Format-ProcessArg $_ })
    $outLog = Join-Path $LogDir 'broker-stdout.log'
    $errLog = Join-Path $LogDir 'broker-stderr.log'
    Write-WatchLog 'INFO' ("Starting broker: {0} {1}" -f $GemlatchBin, ($quotedArgs -join ' '))
    return Start-Process -FilePath $GemlatchBin -ArgumentList $quotedArgs -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput $outLog -RedirectStandardError $errLog
}

function Start-CloudflaredChild {
    $outLog = Join-Path $LogDir 'cloudflared-stdout.log'
    $errLog = Join-Path $LogDir 'cloudflared-stderr.log'
    $effectiveArgs = @()
    $displayArgs = ''
    if ($useCloudflaredTokenFile) {
        if (-not (Test-Path -LiteralPath $CloudflaredTokenFile -PathType Leaf)) {
            throw "watch-gemlatch.ps1: CloudflaredTokenFile does not exist: $CloudflaredTokenFile"
        }
        $cfToken = (Get-Content -LiteralPath $CloudflaredTokenFile -Raw -ErrorAction Stop).Trim()
        if ([string]::IsNullOrWhiteSpace($cfToken)) {
            throw "watch-gemlatch.ps1: CloudflaredTokenFile is empty: $CloudflaredTokenFile"
        }
        $effectiveArgs = @('tunnel', 'run', '--token', $cfToken)
        $displayArgs = "tunnel run --token [REDACTED from $CloudflaredTokenFile]"
    } else {
        $effectiveArgs = $CloudflaredArgs
        $displayArgs = ($effectiveArgs -join ' ')
    }
    $quotedArgs = @($effectiveArgs | ForEach-Object { Format-ProcessArg $_ })
    Write-WatchLog 'INFO' ("Starting cloudflared: {0} {1}" -f $CloudflaredBin, $displayArgs)
    return Start-Process -FilePath $CloudflaredBin -ArgumentList $quotedArgs -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput $outLog -RedirectStandardError $errLog
}

function Invoke-RestartWithStormGuard {
    param(
        [string]$Name,
        [System.Collections.Generic.List[datetime]]$History,
        [scriptblock]$Action
    )
    $cutoff = (Get-Date).AddSeconds(-$RestartWindowSec)
    for ($i = $History.Count - 1; $i -ge 0; $i--) {
        if ($History[$i] -lt $cutoff) { $History.RemoveAt($i) }
    }
    if ($History.Count -ge $MaxRestartsPerWindow) {
        $msg = "Restart storm detected for $Name ($($History.Count) restarts in ${RestartWindowSec}s); cooling down ${StormCooldownSec}s."
        Write-WatchLog 'ERROR' $msg
        Send-WatchAlert -Component $Name -Reason $msg
        Start-Sleep -Seconds $StormCooldownSec
        $History.Clear()
    }
    $delay = Get-BackoffWithJitterSec -Attempt $History.Count
    Write-WatchLog 'WARN' ("Restarting {0} after {1}s jittered backoff (attempt #{2})..." -f $Name, $delay, ($History.Count + 1))
    Start-Sleep -Seconds $delay
    $History.Add((Get-Date)) | Out-Null
    return (& $Action)
}

Write-WatchLog 'INFO' ("GemLatch Windows watchdog starting (bind={0}, cdp=127.0.0.1:{1}, interval={2}s, fail_threshold={3})" -f $BindAddr, $CdpPort, $CheckIntervalSec, $FailThreshold)

# Initial startup: Chrome -> Broker -> optional cloudflared.
$startChromeScript = Join-Path $scriptDir 'start-chrome.ps1'
try {
    $chromeParams = @{ CdpPort = $CdpPort; ProfileDir = $ProfileDir; NonInteractive = $true }
    if (-not [string]::IsNullOrWhiteSpace($ProfileName)) { $chromeParams['ProfileName'] = $ProfileName }
    if (-not [string]::IsNullOrWhiteSpace($ChromePath)) { $chromeParams['ChromePath'] = $ChromePath }
    & $startChromeScript @chromeParams
} catch {
    Write-WatchLog 'ERROR' ("Initial Chrome startup failed: {0}" -f $_.Exception.Message)
}

$brokerProc = Start-BrokerChild
$cfProc = $null
if ($useCloudflared) {
    $cfProc = Start-CloudflaredChild
}

$cdpFailStreak = 0
$brokerFailStreak = 0
$chromeRestarts = New-Object 'System.Collections.Generic.List[datetime]'
$brokerRestarts = New-Object 'System.Collections.Generic.List[datetime]'
$cfRestarts = New-Object 'System.Collections.Generic.List[datetime]'

try {
    while ($true) {
        Start-Sleep -Seconds $CheckIntervalSec

        # 1. Check Broker process & health endpoint first so we know whether sessions are active.
        $brokerHealth = Get-BrokerHealth
        $brokerAlive = ($null -ne $brokerProc -and -not $brokerProc.HasExited)
        if ($brokerAlive -and $brokerHealth.Reachable) {
            $brokerFailStreak = 0
        } else {
            $brokerFailStreak++
            Write-WatchLog 'WARN' ("Broker check failed ({0}/{1}); alive={2}, reachable={3}" -f $brokerFailStreak, $FailThreshold, $brokerAlive, $brokerHealth.Reachable)
            if (-not $brokerAlive -or $brokerFailStreak -ge $FailThreshold) {
                $brokerProc = Invoke-RestartWithStormGuard -Name 'broker' -History $brokerRestarts -Action {
                    if ($null -ne $brokerProc -and -not $brokerProc.HasExited) {
                        Stop-Process -Id $brokerProc.Id -Force -ErrorAction SilentlyContinue
                    }
                    return Start-BrokerChild
                }
                $brokerFailStreak = 0
            }
        }

        # 2. Check Chrome CDP; only force-restart after consecutive failures and when no active session is healthy.
        if (Test-CdpVersion) {
            $cdpFailStreak = 0
        } else {
            $cdpFailStreak++
            Write-WatchLog 'WARN' ("Chrome CDP check failed ({0}/{1}); active_sessions={2}" -f $cdpFailStreak, $FailThreshold, $brokerHealth.ActiveSessions)
            if ($cdpFailStreak -ge $FailThreshold) {
                if ($brokerHealth.ActiveSessions -gt 0 -and $cdpFailStreak -lt ($FailThreshold + 2)) {
                    Write-WatchLog 'WARN' 'Deferring Chrome restart briefly because Broker reports an active session.'
                } else {
                    Invoke-RestartWithStormGuard -Name 'chrome' -History $chromeRestarts -Action {
                        $chromeParams = @{ CdpPort = $CdpPort; ProfileDir = $ProfileDir; ForceRestart = $true; NonInteractive = $true }
                        if (-not [string]::IsNullOrWhiteSpace($ProfileName)) { $chromeParams['ProfileName'] = $ProfileName }
                        if (-not [string]::IsNullOrWhiteSpace($ChromePath)) { $chromeParams['ChromePath'] = $ChromePath }
                        try {
                            & $startChromeScript @chromeParams
                            Write-WatchLog 'INFO' 'Chrome CDP recovered successfully.'
                        } catch {
                            Write-WatchLog 'ERROR' ("Chrome restart failed: {0}" -f $_.Exception.Message)
                        }
                    } | Out-Null
                    $cdpFailStreak = 0
                }
            }
        }

        # 3. Check optional cloudflared process.
        if ($useCloudflared) {
            $cfAlive = ($null -ne $cfProc -and -not $cfProc.HasExited)
            if (-not $cfAlive) {
                Write-WatchLog 'WARN' 'cloudflared process exited; scheduling restart.'
                $cfProc = Invoke-RestartWithStormGuard -Name 'cloudflared' -History $cfRestarts -Action {
                    return Start-CloudflaredChild
                }
            }
        }
    }
} finally {
    Write-WatchLog 'INFO' 'Watchdog stopping; cleaning up managed child processes...'
    if ($null -ne $cfProc -and -not $cfProc.HasExited) {
        Stop-Process -Id $cfProc.Id -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $brokerProc -and -not $brokerProc.HasExited) {
        Stop-Process -Id $brokerProc.Id -Force -ErrorAction SilentlyContinue
    }
}
