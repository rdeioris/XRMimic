#!/usr/bin/env python3
"""The native picture checks: each example client in each of its modes, its window photographed and checked.

Standard library only. Needs a GPU, and a desktop on Windows (the windows show).

    python tests/clients.py             all of them (after cargo build --release --examples)
    python tests/clients.py -k depth    those with "depth" in their line

Windows runs all six; elsewhere vk_client is the one that is not D3D or WGL.
The exit code is 1 if any failed.
"""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WINDOWS = sys.platform == 'win32'
EXAMPLES = os.path.join(os.environ.get('CARGO_TARGET_DIR') or os.path.join(ROOT, 'target'), 'release', 'examples')

VK = ['', 'msaa', 'array', 'depth', 'depth16', 'depth32s8', 'formatlist', 'v1', 'v1 depth', 'late', 'late depth']
CLIENTS = {
    'quad_client': ['', 'msaa', 'depth', 'centre', 'centre-nodepth', 'reproject', 'reproject-nodepth', 'depthtest',
                    'passthrough', 'passthrough-additive', 'passthrough-inverted', 'mask', 'scalebias', 'equirect1'],
    'scene': ['centre', 'centre nodepth', 'input', 'hands', 'features', 'depthview', 'depthview flipdepth'],
    'vk_client': VK,
    'd3d12_client': ['', 'msaa', 'depth', 'depth16', 'depth32s8', 'depth-srgb'],
    'gl_client': ['', 'msaa', 'array', 'depth', 'depth16', 'depth24'],
    'quad_views_client': [''],
} if WINDOWS else {
    'vk_client': VK + ['depth24'],
}


def run(client, mode):
    """(passed, the output, the work folder) of one client in one mode."""
    work = tempfile.mkdtemp(prefix=f'xrmimic-client-{client}-')
    env = {k: v for k, v in os.environ.items() if not k.startswith('XRMIMIC_')}
    env.update({'XRMIMIC_TEST_SNAPSHOT': os.path.join(work, 'window.bmp'), 'XRMIMIC_LOG': os.path.join(work, 'xrmimic.log'),
                'XRMIMIC_DEVICE_FILE': os.path.join(work, 'device.ini'), 'XRMIMIC_PASSTHROUGH_CAMERA': 'off'})
    exe = os.path.join(EXAMPLES, client + ('.exe' if WINDOWS else ''))
    log = os.path.join(work, 'client.txt')
    with open(log, 'w', encoding='utf-8') as out:
        try:
            passed, why = subprocess.run([exe, *mode.split()], env=env, cwd=work, stdout=out, stderr=subprocess.STDOUT, timeout=120).returncode == 0, ''
        except (OSError, subprocess.TimeoutExpired) as e:
            passed, why = False, str(e)
    with open(log, encoding='utf-8', errors='replace') as fh:
        return passed, fh.read() + why, work


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('-k', dest='pattern', default='', help='only the lines (client and mode) that contain this')
    args = ap.parse_args()
    lines = [(c, m) for c, modes in CLIENTS.items() for m in modes if args.pattern in f'{c} {m}']
    failed = 0
    for client, mode in lines:
        ok, output, work = run(client, mode)
        print(f"{'PASS' if ok else 'FAIL'} {client} {mode}".rstrip(), flush=True)
        if ok:
            shutil.rmtree(work, ignore_errors=True)
        else:
            failed += 1
            for line in [s for s in output.splitlines() if not s.startswith('ok')][-20:]:
                print('  ' + line)
            print(f'  (work folder {work})')
    print(f'{len(lines) - failed} of {len(lines)} passed')
    return 1 if failed or not lines else 0


if __name__ == '__main__':
    sys.exit(main())
