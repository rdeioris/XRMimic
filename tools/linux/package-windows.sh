#!/bin/sh
# Cross-build the Windows runtime on Linux (x86_64-pc-windows-gnu) into a flat
# folder that works where it is copied, a Proton prefix's drive included:
#
#   tools/linux/package-windows.sh [folder]     default: target/package/XRMimic-windows-x64-gnu
#
# Needs Rust with that target, MinGW-w64 and Python 3. tools/linux/Containerfile has them:
#
#   podman build -t xrmimic-build tools/linux
#   podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src xrmimic-build sh tools/linux/package-windows.sh
#
# The zip for users is tools/package.ps1's (built with MSVC, with the pages and the tests).
set -eu
cd "$(dirname "$0")/../.."
triple=x86_64-pc-windows-gnu
rel=${CARGO_TARGET_DIR:-target}/$triple/release
out=${1:-${CARGO_TARGET_DIR:-target}/package/XRMimic-windows-x64-gnu}
# The DXC compushady fetches for x86_64 Linux rejects a valid shader ("sample_* instructions
# require resource to be declared to return UNORM, SNORM or FLOAT"); Microsoft's build takes it.
if [ "$(uname -m)" = x86_64 ] && [ -z "${COMPUSHADY_DXC_PATH:-}" ]; then
    dxc=$(realpath -m "${CARGO_TARGET_DIR:-target}")/dxc-v1.10.2611
    if [ ! -f "$dxc/lib/libdxcompiler.so" ]; then
        mkdir -p "$dxc"
        curl -fsSL --retry 3 -o "$dxc/dxc.tar.gz" https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.10.2611/linux_dxc_2026_11_25.x86_x64.tar.gz
        echo "71ee050836a94a9086dd8dfae37c7aa82e7bec55743f4601c3c38d6fb648f005  $dxc/dxc.tar.gz" | sha256sum -c -
        tar -xzf "$dxc/dxc.tar.gz" -C "$dxc" --no-same-owner
    fi
    export COMPUSHADY_DXC_PATH="$dxc/lib"
fi
cargo build --release --locked --target $triple -p xrmimic-runtime -p xrmimic-select -p xrmimic-launch -p xrmimic-server
mkdir -p "$out"
cp "$rel/xrmimic_runtime.dll" "$rel/xrmimic-select.exe" "$rel/xrmimic-launch.exe" "$rel/xrmimic-server.exe" LICENSE-MIT LICENSE-APACHE "$out/"
sed 's|target/release/|./|' xrmimic.json > "$out/xrmimic.json"
python3 tools/notices.py $triple "$out/THIRD-PARTY-LICENSES.txt"
echo "$out"
