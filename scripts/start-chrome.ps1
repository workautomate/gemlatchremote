#requires -Version 5.1
[CmdletBinding()]
param(
    [int]$CdpPort = 9222,
    [string]$ProfileDir = (Join-Path $env:LOCALAPPDATA 'gemlatch-chrome-profile'),
    [string]$Url = 'https://gemini.google.com/app',
    [string]$ChromePath = '',
    [switch]$ForceRestart,
    [switch]$NoCleanupZombies,
    [switch]$WaitForLogin,
    [int]$LoginTimeoutSec = 300,
    [int]$ReadyTimeoutSec = 15
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$cdpVersionUrl = "http://127.0.0.1:$CdpPort/json/version"
$cdpListUrl = "http://127.0.0.1:$CdpPort/json/list"

function Test-CdpReady {
    try {
        $resp = Invoke-RestMethod -Uri $cdpVersionUrl -TimeoutSec 2 -Proxy $null
        return ($null -ne $resp)
    } catch {
        return $false
    }
}

function Stop-DedicatedChromeProcesses {
    param([string]$TargetProfileDir)

    $normalized = $TargetProfileDir.TrimEnd('\', '/')
    $procs = @()
    try {
        $procs = Get-CimInstance Win32_Process -Filter "Name = 'chrome.exe'" -ErrorAction SilentlyContinue |
            Where-Object {
                $_.CommandLine -and
                $_.CommandLine.IndexOf($normalized, [System.StringComparison]::OrdinalIgnoreCase) -ge 0
            }
    } catch {
        $procs = @()
    }

    if ($procs.Count -gt 0) {
        Write-Host ("Cleaning up {0} dedicated Chrome process(es) for profile '{1}'..." -f $procs.Count, $normalized) -ForegroundColor Yellow
        foreach ($p in $procs) {
            try {
                Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
            } catch { }
        }
        Start-Sleep -Milliseconds 600
    }

    foreach ($lockName in @('SingletonLock', 'SingletonCookie', 'SingletonSocket', 'Lockfile')) {
        $lockPath = Join-Path $TargetProfileDir $lockName
        if (Test-Path -LiteralPath $lockPath) {
            Remove-Item -LiteralPath $lockPath -Force -ErrorAction SilentlyContinue
        }
    }
}

function Wait-GeminiLogin {
    param([int]$TimeoutSec)

    Write-Host ("Waiting up to {0}s for Gemini Web login in Chrome (checking every 1s)..." -f $TimeoutSec) -ForegroundColor Cyan
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSec) {
        try {
            $targets = Invoke-RestMethod -Uri $cdpListUrl -TimeoutSec 2 -Proxy $null
            foreach ($t in @($targets)) {
                if ($t.type -eq 'page' -and $t.url) {
                    $u = [string]$t.url
                    if ($u -like 'https://gemini.google.com/app*' -and $u -notlike '*accounts.google.com*') {
                        Write-Host ("Gemini Web session detected: {0}" -f $u) -ForegroundColor Green
                        return
                    }
                }
            }
        } catch { }
        Start-Sleep -Seconds 1
    }
    throw "Timed out after $TimeoutSec seconds waiting for Gemini Web login. Sign in manually and retry."
}

if (-not $ForceRestart -and (Test-CdpReady)) {
    Write-Host "CDP Chrome is already running on 127.0.0.1:$CdpPort." -ForegroundColor Green
    if ($WaitForLogin) {
        Wait-GeminiLogin -TimeoutSec $LoginTimeoutSec
    }
    exit 0
}

$resolvedChrome = $null
if (-not [string]::IsNullOrWhiteSpace($ChromePath)) {
    if (-not (Test-Path -LiteralPath $ChromePath -PathType Leaf)) {
        throw "Specified -ChromePath does not exist: $ChromePath"
    }
    $resolvedChrome = (Resolve-Path -LiteralPath $ChromePath -ErrorAction Stop).ProviderPath
} else {
    $candidates = @(
        (Join-Path $env:ProgramFiles 'Google\Chrome\Application\chrome.exe'),
        (Join-Path ${env:ProgramFiles(x86)} 'Google\Chrome\Application\chrome.exe'),
        (Join-Path $env:LOCALAPPDATA 'Google\Chrome\Application\chrome.exe')
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            $resolvedChrome = $candidate
            break
        }
    }
}

if ([string]::IsNullOrWhiteSpace($resolvedChrome)) {
    throw ("chrome.exe was not found in standard paths (ProgramFiles, ProgramFiles(x86), LOCALAPPDATA).`n" +
        'Pass -ChromePath "<full-path-to-chrome.exe>" and retry.')
}

if (-not (Test-Path -LiteralPath $ProfileDir -PathType Container)) {
    New-Item -ItemType Directory -Path $ProfileDir -Force | Out-Null
}
$resolvedProfile = (Resolve-Path -LiteralPath $ProfileDir -ErrorAction Stop).ProviderPath

if ($ForceRestart -or (-not $NoCleanupZombies)) {
    Stop-DedicatedChromeProcesses -TargetProfileDir $resolvedProfile
}

# Include background anti-throttling flags so minimized/occluded Windows tabs stay responsive to CDP.
$chromeArgs = @(
    '--remote-debugging-address=127.0.0.1',
    "--remote-debugging-port=$CdpPort",
    ('--user-data-dir="{0}"' -f $resolvedProfile),
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-timer-throttling',
    '--disable-renderer-backgrounding',
    '--disable-backgrounding-occluded-windows',
    '--disable-features=CalculateNativeWinOcclusion',
    ('"{0}"' -f $Url)
)

Write-Host "Starting dedicated Chrome with CDP on 127.0.0.1:$CdpPort..." -ForegroundColor Cyan
Start-Process -FilePath $resolvedChrome -ArgumentList $chromeArgs | Out-Null

$timer = [Diagnostics.Stopwatch]::StartNew()
$ready = $false
while ($timer.Elapsed.TotalSeconds -lt $ReadyTimeoutSec) {
    if (Test-CdpReady) {
        $ready = $true
        break
    }
    Start-Sleep -Milliseconds 250
}

if (-not $ready) {
    throw "Chrome CDP did not become ready on 127.0.0.1:$CdpPort within $ReadyTimeoutSec seconds."
}

Write-Host "CDP Chrome ready on 127.0.0.1:$CdpPort (profile: $resolvedProfile)." -ForegroundColor Green
if ($WaitForLogin) {
    Wait-GeminiLogin -TimeoutSec $LoginTimeoutSec
} else {
    Write-Host 'Next steps:' -ForegroundColor Cyan
    Write-Host '  1. Sign in to your Google account in that Chrome window and set UI language to English (US).'
    Write-Host "  2. Start the broker: .\scripts\start-broker.ps1 -CdpPort $CdpPort"
    Write-Host "  3. Or run the self-healing watchdog: .\scripts\watch-gemlatch.ps1 -CdpPort $CdpPort"
}
