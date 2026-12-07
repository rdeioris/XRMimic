# Run any OpenXR app (Unreal, Unity, Godot, LÖVR, your own) on XRMimic.
# The runtime is chosen through XR_RUNTIME_JSON for that app only: nothing
# system-wide changes.
#
#   .\xrmimic-run.ps1 <app.exe> [app arguments...]
#   .\xrmimic-run.ps1 -Control 127.0.0.1:8790 <app.exe> ...   (the control API, for tests)
#   .\xrmimic-run.ps1 -Server <app.exe> ...                    (the headset in xrmimic-server)
#   .\xrmimic-run.ps1 -Device index <app.exe> ...              (another headset preset)
#
# Unreal: add -vr, and -d3d11 or -vulkan (XRMimic has no D3D12 binding).
# The log goes to %LOCALAPPDATA%\xrmimic\run\xrmimic.log unless XRMIMIC_LOG is set.
param(
    [Parameter(Mandatory = $true, Position = 0)][string]$App,
    [Parameter(Position = 1, ValueFromRemainingArguments = $true)][string[]]$AppArgs = @(),
    [string]$Control = "",
    [switch]$Server,
    [string]$Device = ""
)

# The binaries: next to this script in a release package, or in a checkout's build.
$bin = $PSScriptRoot
if (-not (Test-Path (Join-Path $bin "xrmimic_runtime.dll"))) { $bin = Join-Path $PSScriptRoot "target\release" }
if (-not (Test-Path (Join-Path $bin "xrmimic_runtime.dll"))) {
    Write-Error "XRMimic is not built: run 'cargo build --release' in $PSScriptRoot"
    exit 1
}

$env:XR_RUNTIME_JSON = Join-Path $PSScriptRoot "xrmimic.json"
if (-not $env:XRMIMIC_LOG) {
    $logDir = Join-Path $env:LOCALAPPDATA "xrmimic\run"
    New-Item -ItemType Directory -Force $logDir | Out-Null
    $env:XRMIMIC_LOG = Join-Path $logDir "xrmimic.log"
}
if ($Device) { $env:XRMIMIC_DEVICE = $Device }

$serverProcess = $null
if ($Server) {
    # The window, the device and the control API then belong to the server.
    if ($Control) { $env:XRMIMIC_CONTROL = $Control }
    $serverProcess = Start-Process -FilePath (Join-Path $bin "xrmimic-server.exe") -PassThru -WindowStyle Minimized
    Remove-Item Env:XRMIMIC_CONTROL -ErrorAction SilentlyContinue
    $env:XRMIMIC_SERVER = "local"
} elseif ($Control) {
    $env:XRMIMIC_CONTROL = $Control
}

"XRMimic: $App (log: $env:XRMIMIC_LOG)"
try {
    $p = Start-Process -FilePath $App -ArgumentList $AppArgs -PassThru -Wait -NoNewWindow
    exit $p.ExitCode
} finally {
    if ($serverProcess -and -not $serverProcess.HasExited) { Stop-Process -Id $serverProcess.Id -Force }
}
