#requires -Version 5.1
[CmdletBinding()]
param(
    [int]$CdpPort = 9222,
    [string]$ProfileDir = (Join-Path $env:LOCALAPPDATA 'gemlatch-chrome-profile'),
    [string]$ProfileName = '',
    [switch]$PickProfile,
    [switch]$ListProfiles,
    [switch]$NonInteractive,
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

function Get-ChromeProfiles {
    param([string]$UserDataDir)

    $result = [PSCustomObject]@{
        Exists   = $false
        LastUsed = ''
        Profiles = @()
    }
    if (-not (Test-Path -LiteralPath $UserDataDir -PathType Container)) {
        return $result
    }
    $result.Exists = $true

    $excluded = @(
        'System Profile', 'Guest Profile', 'Snapshots', 'Crashpad',
        'ShaderCache', 'GrShaderCache', 'GraphiteDawnCache', 'Extensions',
        'WidevineCdm', 'hyphen-data', 'Safe Browsing'
    )
    $byDir = @{}
    $lastUsed = ''

    $localStatePath = Join-Path $UserDataDir 'Local State'
    if (Test-Path -LiteralPath $localStatePath -PathType Leaf) {
        try {
            $raw = Get-Content -LiteralPath $localStatePath -Raw -Encoding UTF8
            $json = $raw | ConvertFrom-Json
            $profProp = $json.PSObject.Properties['profile']
            if ($null -ne $profProp -and $null -ne $profProp.Value) {
                $prof = $profProp.Value
                $luProp = $prof.PSObject.Properties['last_used']
                if ($null -ne $luProp -and -not [string]::IsNullOrWhiteSpace([string]$luProp.Value)) {
                    $candidateLu = ([string]$luProp.Value).Trim()
                    if (Test-Path -LiteralPath (Join-Path $UserDataDir $candidateLu) -PathType Container) {
                        $lastUsed = $candidateLu
                    }
                }
                $cacheProp = $prof.PSObject.Properties['info_cache']
                if ($null -ne $cacheProp -and $null -ne $cacheProp.Value) {
                    foreach ($entry in $cacheProp.Value.PSObject.Properties) {
                        $dirName = $entry.Name
                        if ([string]::IsNullOrWhiteSpace($dirName) -or ($excluded -contains $dirName) -or $dirName.StartsWith('-') -or $dirName.Contains('/') -or $dirName.Contains('\')) {
                            continue
                        }
                        if (-not (Test-Path -LiteralPath (Join-Path $UserDataDir $dirName) -PathType Container)) {
                            continue
                        }
                        $meta = $entry.Value
                        $dispName = $dirName
                        $email = ''
                        $gaia = ''
                        if ($null -ne $meta) {
                            $np = $meta.PSObject.Properties['name']
                            if ($null -ne $np -and -not [string]::IsNullOrWhiteSpace([string]$np.Value)) { $dispName = ([string]$np.Value).Trim() }
                            $up = $meta.PSObject.Properties['user_name']
                            if ($null -ne $up -and -not [string]::IsNullOrWhiteSpace([string]$up.Value)) { $email = ([string]$up.Value).Trim() }
                            $gp = $meta.PSObject.Properties['gaia_name']
                            if ($null -ne $gp -and -not [string]::IsNullOrWhiteSpace([string]$gp.Value)) { $gaia = ([string]$gp.Value).Trim() }
                        }
                        $byDir[$dirName] = [PSCustomObject]@{
                            Directory  = $dirName
                            Name       = $dispName
                            Email      = $email
                            GaiaName   = $gaia
                            IsLastUsed = ($dirName -eq $lastUsed)
                        }
                    }
                }
            }
        } catch { }
    }

    foreach ($sub in (Get-ChildItem -LiteralPath $UserDataDir -Directory -ErrorAction SilentlyContinue)) {
        $dirName = $sub.Name
        if ($byDir.ContainsKey($dirName) -or ($excluded -contains $dirName) -or $dirName.StartsWith('-')) {
            continue
        }
        $isLike = ($dirName -eq 'Default') -or $dirName.StartsWith('Profile ') -or (Test-Path -LiteralPath (Join-Path $sub.FullName 'Preferences') -PathType Leaf)
        if (-not $isLike) { continue }
        $byDir[$dirName] = [PSCustomObject]@{
            Directory  = $dirName
            Name       = $dirName
            Email      = ''
            GaiaName   = ''
            IsLastUsed = ($dirName -eq $lastUsed)
        }
    }

    $sorted = @($byDir.Values | Sort-Object -Property @{
        Expression = {
            if ($_.Directory -eq 'Default') { 0 }
            elseif ($_.Directory -match '^Profile\s+(\d+)$') { 1 }
            else { 2 }
        }
    }, @{
        Expression = {
            if ($_.Directory -match '^Profile\s+(\d+)$') { [int]$Matches[1] }
            else { 0 }
        }
    }, Directory)

    $result.LastUsed = $lastUsed
    $result.Profiles = $sorted
    return $result
}

function Format-ChromeProfileLabel {
    param($Profile)
    $label = $Profile.Directory
    if (-not [string]::IsNullOrWhiteSpace($Profile.Name) -and $Profile.Name -ne $Profile.Directory) {
        $label = "$label — $($Profile.Name)"
    }
    if (-not [string]::IsNullOrWhiteSpace($Profile.Email)) {
        $label = "$label ($($Profile.Email))"
    } elseif (-not [string]::IsNullOrWhiteSpace($Profile.GaiaName) -and $Profile.GaiaName -ne $Profile.Name) {
        $label = "$label ($($Profile.GaiaName))"
    }
    if ($Profile.IsLastUsed) {
        $label = "$label [last used]"
    }
    return $label
}

if ($ListProfiles) {
    $scan = Get-ChromeProfiles -UserDataDir $ProfileDir
    Write-Host "Chrome user-data-dir: $ProfileDir" -ForegroundColor Cyan
    if (-not $scan.Exists) {
        Write-Host '(directory does not exist yet)'
    } elseif ($scan.Profiles.Count -eq 0) {
        Write-Host '(no Chrome profiles found yet)'
    } else {
        for ($i = 0; $i -lt $scan.Profiles.Count; $i++) {
            Write-Host ("  [{0}] {1}" -f ($i + 1), (Format-ChromeProfileLabel $scan.Profiles[$i]))
        }
    }
    exit 0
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

if ([string]::IsNullOrWhiteSpace($ProfileName)) {
    $scan = Get-ChromeProfiles -UserDataDir $resolvedProfile
    $isInteractive = (-not $NonInteractive) -and [Environment]::UserInteractive
    $shouldPrompt = ($PickProfile -and $scan.Profiles.Count -gt 0) -or ($isInteractive -and $scan.Profiles.Count -ge 2)
    if ($shouldPrompt) {
        Write-Host "Detected Chrome profiles in ${resolvedProfile}:" -ForegroundColor Cyan
        for ($i = 0; $i -lt $scan.Profiles.Count; $i++) {
            Write-Host ("  [{0}] {1}" -f ($i + 1), (Format-ChromeProfileLabel $scan.Profiles[$i]))
        }
        $defaultHint = if (-not [string]::IsNullOrWhiteSpace($scan.LastUsed)) { "last used: $($scan.LastUsed)" } else { 'Chrome default' }
        while ($true) {
            $choice = Read-Host ("Select Chrome profile [1-{0}, directory name, or Enter for {1}]" -f $scan.Profiles.Count, $defaultHint)
            if ([string]::IsNullOrWhiteSpace($choice)) {
                if (-not [string]::IsNullOrWhiteSpace($scan.LastUsed)) {
                    $ProfileName = $scan.LastUsed
                }
                break
            }
            $choice = $choice.Trim()
            $parsedNum = 0
            if ([int]::TryParse($choice, [ref]$parsedNum) -and $parsedNum -ge 1 -and $parsedNum -le $scan.Profiles.Count) {
                $ProfileName = $scan.Profiles[$parsedNum - 1].Directory
                break
            }
            $exact = $scan.Profiles | Where-Object { $_.Directory -ieq $choice } | Select-Object -First 1
            if ($null -ne $exact) {
                $ProfileName = $exact.Directory
                break
            }
            Write-Warning ("Invalid selection '{0}'. Enter 1-{1} or an exact profile directory name." -f $choice, $scan.Profiles.Count)
        }
    }
}

if (-not [string]::IsNullOrWhiteSpace($ProfileName)) {
    $ProfileName = $ProfileName.Trim()
    if ($ProfileName -eq '.' -or $ProfileName -eq '..' -or $ProfileName.StartsWith('-') -or $ProfileName.Contains('/') -or $ProfileName.Contains('\')) {
        throw "Invalid Chrome profile directory name: $ProfileName"
    }
}

if ($ForceRestart -or (-not $NoCleanupZombies)) {
    Stop-DedicatedChromeProcesses -TargetProfileDir $resolvedProfile
}

# Include background anti-throttling flags so minimized/occluded Windows tabs stay responsive to CDP.
$chromeArgs = @(
    '--remote-debugging-address=127.0.0.1',
    "--remote-debugging-port=$CdpPort",
    ('--user-data-dir="{0}"' -f $resolvedProfile)
)
if (-not [string]::IsNullOrWhiteSpace($ProfileName)) {
    $chromeArgs += ('--profile-directory="{0}"' -f $ProfileName)
}
$chromeArgs += @(
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-timer-throttling',
    '--disable-renderer-backgrounding',
    '--disable-backgrounding-occluded-windows',
    '--disable-features=CalculateNativeWinOcclusion',
    ('"{0}"' -f $Url)
)

if (-not [string]::IsNullOrWhiteSpace($ProfileName)) {
    Write-Host "Starting dedicated Chrome with CDP on 127.0.0.1:$CdpPort (profile: $ProfileName)..." -ForegroundColor Cyan
} else {
    Write-Host "Starting dedicated Chrome with CDP on 127.0.0.1:$CdpPort..." -ForegroundColor Cyan
}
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
