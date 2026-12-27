# Start Chrome with xrmimic as its OpenXR runtime, on a separate profile.
# The runtime is chosen through XR_RUNTIME_JSON for this Chrome only; the
# system's active runtime changes only if you pick one in the headset window.
#
#   .\xrmimic-chrome.ps1 [-Url <url>] [-Minimal] [-Chrome <path>] [-UserDataDir <dir>] [-NoSandbox]
#
# Without -Url it opens the XRMimic test page (tools\testpage), served on
# http://localhost:8771/ by xrmimic-launch until this Chrome exits. -Minimal
# opens the smallest WebXR app instead (tools\webxr-minimal, on port 8772).
#
# Chrome keeps its sandbox: its XR process runs in an AppContainer, so the
# runtime copy, manifest and log live in %LOCALAPPDATA%\xrmimic\runtime, the one
# folder app containers are granted access to.
param(
    [string]$Url = "",
    [int]$TestPagePort = 8771,
    [string]$Chrome = "C:\Program Files\Google\Chrome\Application\chrome.exe",
    [string]$UserDataDir = (Join-Path $env:LOCALAPPDATA "xrmimic\chrome-profile"),
    [switch]$NoSandbox,
    # The minimal WebXR app (tools\webxr-minimal) instead of the test page.
    [switch]$Minimal
)
$pageDir = "tools\testpage"
if ($Minimal) { $pageDir = "tools\webxr-minimal"; if (-not $PSBoundParameters.ContainsKey("TestPagePort")) { $TestPagePort = 8772 } }

# The binaries: next to this script in a release package, or in a checkout's build.
$bin = $PSScriptRoot
if (-not (Test-Path (Join-Path $bin "xrmimic_runtime.dll"))) { $bin = Join-Path $PSScriptRoot "target\release" }
$dll = Join-Path $bin "xrmimic_runtime.dll"
$helper = Join-Path $bin "xrmimic-launch.exe"
if (-not (Test-Path $dll) -or -not (Test-Path $helper)) {
    Write-Error "Not built: run 'cargo build --release' in $PSScriptRoot"
    exit 1
}

$running = Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" | Where-Object {
    $_.CommandLine -like "*--user-data-dir=*$UserDataDir*" -and $_.CommandLine -notlike "*--type=*"
}
if ($running) {
    Write-Error "Chrome is already running on this profile (pid $($running.ProcessId -join ', ')). Close that window first: a second launch would reuse it with the old runtime."
    exit 1
}
New-Item -ItemType Directory -Force $UserDataDir | Out-Null

# Chrome keeps the runtime DLL loaded while it runs, so each launch gets its
# own copy and cargo can rebuild target\release meanwhile.
$runtimeRoot = Join-Path $env:LOCALAPPDATA "xrmimic\runtime"
New-Item -ItemType Directory -Force $runtimeRoot | Out-Null
# ALL APPLICATION PACKAGES may read the runtime and write its log here (only here).
icacls $runtimeRoot /grant "*S-1-15-2-1:(OI)(CI)(M)" | Out-Null
# Each running Chrome's helper names its folder: that one stays (on another
# profile, whose Chrome may not have loaded the DLL yet).
$held = @(Get-CimInstance Win32_Process -Filter "Name='xrmimic-launch.exe'" | ForEach-Object { $_.CommandLine })
Get-ChildItem $runtimeRoot -Directory | Where-Object { -not ($held -like "*$($_.Name)*") } | ForEach-Object {
    try { Remove-Item -Recurse -Force $_.FullName -ErrorAction Stop } catch {}
}
$runtimeDir = Join-Path $runtimeRoot (Get-Date -Format "yyyyMMdd-HHmmss")
New-Item -ItemType Directory -Force $runtimeDir | Out-Null
Copy-Item $dll $runtimeDir
$manifest = Join-Path $runtimeDir "xrmimic.json"
@'
{
    "file_format_version": "1.0.0",
    "runtime": { "name": "XRMimic", "library_path": "./xrmimic_runtime.dll" }
}
'@ | Set-Content -Encoding ascii $manifest
$log = Join-Path $runtimeDir "xrmimic.log"

# Runtimes the sandboxed window cannot discover itself: SteamVR (its path is in
# the user's AppData) and this checkout's xrmimic.
$extra = @((Join-Path $PSScriptRoot "xrmimic.json"))
$vrpath = Join-Path $env:LOCALAPPDATA "openvr\openvrpaths.vrpath"
if (Test-Path $vrpath) {
    $steam = (Get-Content -Raw $vrpath | ConvertFrom-Json).runtime | Select-Object -First 1
    if ($steam -and (Test-Path (Join-Path $steam "steamxr_win64.json"))) {
        $extra += (Join-Path $steam "steamxr_win64.json")
    }
}

$vars = @{
    XR_RUNTIME_JSON = $manifest
    XRMIMIC_LOG = $log
    # The Device tab's settings, kept between launches (readable inside the sandbox).
    XRMIMIC_DEVICE_FILE = Join-Path $runtimeRoot "device.ini"
    # Also what the helper below lets the window switch to.
    XRMIMIC_EXTRA_RUNTIMES = $extra -join ";"
    # Switch requests from the window go through this folder to the helper below.
    XRMIMIC_SWITCH_DIR = $runtimeDir
}
$chromeArgs = @(
    "--user-data-dir=`"$UserDataDir`"",
    "--no-first-run",
    "--no-default-browser-check",
    # WebXR through WebGPU (XRGPUBinding, e.g. renderia's XRDirect): Blink's
    # experimental binding and the browser feature that gives WebGPU sessions
    # their OpenXR swapchains. Both are off by default in Chrome 157.
    "--enable-blink-features=WebXRGPUBinding",
    "--enable-features=WebXRWebGPUBinding"
)
if ($NoSandbox) { $chromeArgs += "--no-sandbox" }

# No -Url: the XRMimic test page, served by the helper (unless something already
# serves that port, e.g. an earlier launch's server).
$server = $null
if (-not $Url) {
    $Url = "http://localhost:$TestPagePort/"
    $busy = Get-NetTCPConnection -LocalPort $TestPagePort -State Listen -ErrorAction SilentlyContinue
    if (-not $busy) {
        $page = Join-Path $PSScriptRoot $pageDir
        $server = Start-Process -FilePath $helper -ArgumentList @("serve", "`"$page`"", $TestPagePort) -WindowStyle Hidden -PassThru
        for ($i = 0; $i -lt 40; $i++) {
            if (Get-NetTCPConnection -LocalPort $TestPagePort -State Listen -ErrorAction SilentlyContinue) { break }
            Start-Sleep -Milliseconds 50
        }
    }
}
$chromeArgs += $Url
# The variables are this whole PowerShell's: put back once both have started.
$before = @{}
foreach ($n in $vars.Keys) { $before[$n] = [Environment]::GetEnvironmentVariable($n) }
try {
    foreach ($n in $vars.Keys) { Set-Item "Env:$n" $vars[$n] }
    $p = Start-Process -FilePath $Chrome -ArgumentList $chromeArgs -PassThru

    # Outside the sandbox: performs runtime switches (with the Windows prompt)
    # for the headset window, and exits with this Chrome (stopping the page server).
    $watchArgs = @("watch", "`"$runtimeDir`"", $p.Id)
    if ($server) { $watchArgs += $server.Id }
    $h = Start-Process -FilePath $helper -ArgumentList $watchArgs -WindowStyle Hidden -PassThru
} finally {
    foreach ($n in $before.Keys) {
        if ($null -eq $before[$n]) { Remove-Item "Env:$n" -ErrorAction SilentlyContinue } else { Set-Item "Env:$n" $before[$n] }
    }
}

Write-Host "Chrome pid $($p.Id), switch helper pid $($h.Id)$(if ($server) { ", page server pid $($server.Id)" })"
Write-Host "Page:    $Url"
Write-Host "Runtime: $manifest"
Write-Host "Log:     $log"
