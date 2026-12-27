#!/usr/bin/env python3
"""The licence texts of every crate linked into XRMimic for a target, for a package.

    python tools/notices.py <target triple> <out.txt>

Standard library and cargo only.
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEXTS = re.compile(r'(licen[cs]e|copying|copyright|notice|unlicense)', re.I)
HEADER = """XRMimic is MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE). It contains
the crates below, each under its own licence, and Rust's standard library
(MIT OR Apache-2.0, https://github.com/rust-lang/rust/blob/master/COPYRIGHT).
A build for windows-gnu also contains parts of the MinGW-w64 runtime
(https://www.mingw-w64.org) and of GCC's (GPL with the runtime exception).
"""


def linked(meta):
    """The packages reached from the workspace's own through normal dependencies."""
    nodes = {n['id']: n for n in meta['resolve']['nodes']}
    seen, todo = set(), list(meta['workspace_members'])
    while todo:
        i = todo.pop()
        if i not in seen:
            seen.add(i)
            todo += [d['pkg'] for d in nodes[i]['deps'] if any(k['kind'] is None for k in d['dep_kinds'])]
    packages = [p for p in meta['packages'] if p['id'] in seen and p['source']]
    return sorted(packages, key=lambda p: (p['name'], p['version']))


def texts(package):
    """The licence files in the crate's folder; a crate from a git repository may keep them at its root."""
    folder = os.path.dirname(package['manifest_path'])
    while True:
        found = sorted(f for f in os.listdir(folder) if TEXTS.match(f) and os.path.isfile(os.path.join(folder, f)))
        if found or not package['source'].startswith('git+') or os.path.exists(os.path.join(folder, '.git')):
            return [os.path.join(folder, f) for f in found]
        folder = os.path.dirname(folder)


def main():
    triple, out = sys.argv[1:]
    meta = json.loads(subprocess.run(['cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', triple],
                                     cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout)
    crates = linked(meta)
    parts, bare = [HEADER], []
    for p in crates:
        parts.append(f"{'=' * 78}\n{p['name']} {p['version']}  ({p['license'] or 'see below'})\n{p['repository'] or ''}\n")
        files = texts(p)
        if not files:
            bare.append(p['name'])
        for f in files:
            with open(f, encoding='utf-8', errors='replace') as fh:
                parts.append(fh.read().strip() + '\n')
    with open(out, 'w', encoding='utf-8') as fh:
        fh.write('\n'.join(parts))
    print(f'{out}: {len(crates)} crates; licence named but no text shipped by: {", ".join(bare) or "none"}')


if __name__ == '__main__':
    main()
