# Build the Windows package: XRMimic-<version>-windows-x64.zip in target\package.
#
#   .\tools\package.ps1 [-NoBuild]
#
# The package is a flat folder that works where it is unzipped: the runtime and
# its manifest, the runtime selector, the helper and the server, the two launch
# scripts, the WebXR test page, a small native demo, the test runner and its
# guide (TESTING.md), the README and the licences, those of the crates it
# contains included (tools\notices.py: needs Python and cargo, also with -NoBuild).
param([switch]$NoBuild)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
    if (-not $NoBuild) {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
        cargo build --release --locked -p xrmimic-runtime --example scene
        if ($LASTEXITCODE -ne 0) { throw "cargo build of the demo failed" }
    }
    $name = "XRMimic-$version-windows-x64"
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
    $out = Join-Path $target "package"
    $stage = Join-Path $out $name
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force $stage | Out-Null

    $rel = Join-Path $target "release"
    Copy-Item (Join-Path $rel "xrmimic_runtime.dll") $stage
    Copy-Item (Join-Path $rel "xrmimic-select.exe") $stage
    Copy-Item (Join-Path $rel "xrmimic-launch.exe") $stage
    Copy-Item (Join-Path $rel "xrmimic-server.exe") $stage
    Copy-Item (Join-Path $rel "examples\scene.exe") (Join-Path $stage "xrmimic-demo.exe")
    Copy-Item xrmimic-chrome.ps1, xrmimic-run.ps1, README.md, LICENSE-MIT, LICENSE-APACHE $stage
    python tools\notices.py x86_64-pc-windows-msvc (Join-Path $stage "THIRD-PARTY-LICENSES.txt")
    if ($LASTEXITCODE -ne 0) { throw "tools\notices.py failed" }
    New-Item -ItemType Directory -Force (Join-Path $stage "tools") | Out-Null
    Copy-Item -Recurse tools\testpage (Join-Path $stage "tools\testpage")
    Copy-Item -Recurse tools\webxr-minimal (Join-Path $stage "tools\webxr-minimal")
    # Tests: the runner, its Chrome driver, the guide, examples and the suite's scripts.
    $test = Join-Path $stage "test"
    New-Item -ItemType Directory -Force $test | Out-Null
    Copy-Item tools\test\xrmimic-test.py, tests\webxr_chrome.py $test
    Copy-Item -Recurse tools\test\examples (Join-Path $test "examples")
    Copy-Item -Recurse tests\scripts (Join-Path $test "reference")
    Copy-Item -Recurse tests\chrome (Join-Path $test "reference\chrome")
    Copy-Item tools\test\TESTING.md (Join-Path $stage "TESTING.md")
    # The manifest: the runtime next to it (the loader reads the path relative to the file).
    @'
{
    "file_format_version": "1.0.0",
    "runtime": { "name": "XRMimic", "library_path": "./xrmimic_runtime.dll" }
}
'@ | Set-Content -Encoding ascii (Join-Path $stage "xrmimic.json")
    @"
XRMimic $version for Windows x64: an OpenXR runtime that simulates a headset.

1. Run xrmimic-select.exe, pick XRMimic, click Use (Windows asks once).
2. Start any OpenXR app or open a WebXR page in Chrome: it runs on XRMimic.
3. Run xrmimic-select.exe again to switch back.

  xrmimic-select.exe       makes XRMimic (or any installed runtime) the system's runtime
  xrmimic-demo.exe         a small native VR scene: run it to see the headset window
  xrmimic.json             the runtime's manifest
  xrmimic-server.exe       the headset in a process of its own (XRMIMIC_SERVER=local)
  test\xrmimic-test.py     run an app or a WebXR page under a test script: PASS / FAIL (see TESTING.md)
  TESTING.md               automated testing with scripts (written for Claude Code and people alike)

Optional, for one app only (nothing system-wide changes):
  xrmimic-run.ps1 <app>    run one OpenXR app (Unreal, Unity, Godot, ...) on XRMimic
  xrmimic-chrome.ps1       a separate Chrome with WebXR on XRMimic (the test page, or -Url <page>)
  PowerShell may need: Set-ExecutionPolicy -Scope CurrentUser RemoteSigned

Everything else is in README.md.
"@ | Set-Content -Encoding utf8 (Join-Path $stage "READ ME FIRST.txt")

    $zip = Join-Path $out "$name.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    # Windows' own tar writes a standard zip; Compress-Archive in PowerShell 5.1
    # stores backslashes in the paths, which other unzip tools mishandle.
    & "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C $out $name
    if ($LASTEXITCODE -ne 0) { throw "tar failed" }
    $size = [math]::Round((Get-Item $zip).Length / 1MB, 1)
    "$zip ($size MB)"
} finally {
    Pop-Location
}
