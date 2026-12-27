#!/bin/sh
# Start Chrome (157+) on Linux with xrmimic as its OpenXR runtime, on its own profile.
#
#   ./xrmimic-chrome.sh [url]
#
# Without a url it opens the XRMimic test page (tools/testpage), served on
# http://localhost:8771/ by xrmimic-launch until Chrome exits.
#
# Environment:
#   CHROME        Chrome binary (default: google-chrome, else ~/xrmimic-chrome/root/opt/google/chrome/chrome)
#   XRMIMIC_DEBUG_PORT  DevTools port to open so a script can drive the page (default: none)
#   XRMIMIC_NO_SANDBOX  1 runs Chrome without its sandbox (if VR does not start in it)
#
# Chrome needs a Wayland compositor for WebXR frames to reach the runtime (its
# GPU process cannot share them under --headless). Without a desktop session,
# start one first: tools/linux/headless-compositor.sh, then
#   export XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=xrmimic-wl
set -eu
here=$(cd "$(dirname "$0")" && pwd)
url=${1:-}
so="$here/target/release/libxrmimic_runtime.so"
[ -f "$so" ] || { echo "not built: cargo build --release -p xrmimic-runtime" >&2; exit 1; }
chrome=${CHROME:-$(command -v google-chrome || echo "$HOME/xrmimic-chrome/root/opt/google/chrome/chrome")}
# Chrome refuses to run when its sandbox cannot start: that takes its helper,
# root's and setuid, or user namespaces, and a Chrome unpacked without root may have neither.
sandbox=
helper=$(dirname "$(readlink -f "$chrome")")/chrome-sandbox
if [ "${XRMIMIC_NO_SANDBOX:-0}" != 0 ] ||
    { [ -z "$(find -H "$helper" -user 0 -perm -4000 2>/dev/null)" ] && ! unshare -Ur true 2>/dev/null; }; then
    sandbox=--no-sandbox
fi

# Chrome keeps the runtime loaded while it runs: give it its own copy.
base=${XDG_DATA_HOME:-$HOME/.local/share}/xrmimic
if pgrep -f -- "--user-data-dir=$base/chrome-profile" >/dev/null; then
    echo "Chrome is already running on this profile: close it first (it would keep its old runtime)" >&2
    exit 1
fi
rm -rf "$base/runtime"
dir="$base/runtime/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$dir"
cp "$so" "$dir/"
cat > "$dir/xrmimic.json" <<'EOF'
{
    "file_format_version": "1.0.0",
    "runtime": { "name": "XRMimic", "library_path": "./libxrmimic_runtime.so" }
}
EOF

export XR_RUNTIME_JSON="$dir/xrmimic.json"
export XRMIMIC_LOG="$dir/xrmimic.log"
# Device settings (preset=..., name=..., see README), kept between launches.
export XRMIMIC_DEVICE_FILE="${XRMIMIC_DEVICE_FILE:-$base/device.ini}"
platform=--headless=new
[ -n "${WAYLAND_DISPLAY:-}" ] && platform=--ozone-platform=wayland
echo "runtime: $XR_RUNTIME_JSON"
echo "log:     $XRMIMIC_LOG"
[ -n "$sandbox" ] && echo "sandbox: off"
server=
if [ -z "$url" ]; then
    url=http://localhost:8771/
    if ! curl -s -o /dev/null http://127.0.0.1:8771/ 2>/dev/null; then
        "$here/target/release/xrmimic-launch" serve "$here/tools/testpage" 8771 >/dev/null 2>&1 &
        server=$!
        sleep 0.3
    fi
fi
echo "page:    $url"
"$chrome" --user-data-dir="$base/chrome-profile" --no-first-run --no-default-browser-check \
    --enable-features=OpenXR --use-angle=vulkan "$platform" $sandbox \
    ${XRMIMIC_DEBUG_PORT:+--remote-debugging-port="$XRMIMIC_DEBUG_PORT"} "$url" || true
[ -n "$server" ] && kill "$server" 2>/dev/null
exit 0
