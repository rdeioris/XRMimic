#!/usr/bin/env python3
"""Every check this machine can run, one after another; the exit code is 1 if any failed.

    python tests/all.py

Needs a GPU, and Node and Chrome for the smoke check (left out without Node).
"""

import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

STEPS = [
    ['cargo', 'test', '--workspace', '--locked'],
    ['cargo', 'build', '--release', '--locked', '--lib', '--bins', '--examples'],
    [sys.executable, 'tests/runner_test.py'],
    [sys.executable, 'tests/xrmimic_test.py'],
    [sys.executable, 'tests/scripts.py'],
    [sys.executable, 'tests/clients.py'],
]
if shutil.which('node'):
    STEPS.append(['node', 'tools/smoke/smoke.mjs'])
else:
    print('no node: the smoke check is left out')

failed = []
for step in STEPS:
    name = ' '.join(['python' if s == sys.executable else s for s in step])
    print(f'==== {name}', flush=True)
    if subprocess.run(step, cwd=ROOT).returncode:
        failed.append(name)
        if name.startswith('cargo build'):
            break  # what follows would check an old build
print('FAILED: ' + '; '.join(failed) if failed else 'all passed')
sys.exit(1 if failed else 0)
