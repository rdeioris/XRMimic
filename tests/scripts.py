#!/usr/bin/env python3
"""XRMimic's script suite: every tests/scripts/*.rhai, run headless in its app.

Standard library only; Windows and Linux.

    python tests/scripts.py              every script (after cargo build --release --examples)
    python tests/scripts.py -k haptics   the scripts whose name has "haptics"
    python tests/scripts.py --server     the headset in xrmimic-server (the scripts run there)
    python tests/scripts.py -j 1 -v      one at a time, with each failure's report

Each script runs once in a fresh process of its app, in a work folder of its
own (the script and tests/scripts/lib copied there, so captures and
recordings land there), with a clean XRMimic environment:

    XRMIMIC_SCRIPT=<work>/<name>.rhai       the script, from the session's first frame
    XRMIMIC_SCRIPT_REPORT=<work>/report.json
    XRMIMIC_SCRIPT_EXIT=1                   the app quits when the script ends
    XRMIMIC_HIDDEN=1                        no window on screen (Linux: no window at all)
    XR_RUNTIME_JSON=<this checkout's manifest>   never the system's runtime

The apps talk to the runtime they were built with (examples/probe_client:
Vulkan, Windows and Linux; examples/scene: D3D11, Windows only), so no
OpenXR loader or system runtime is involved; XR_RUNTIME_JSON is set anyway.

A script's first comment lines say what it needs:

    // app: probe | scene          which app (default probe)
    // platform: windows           skipped elsewhere
    // env: NAME=value             more environment for the app (repeatable)
    // device: key=value           a device setting at start (device.ini; repeatable)
    // server: skip                not with --server (it reads what only the app's process knows)
    // expect: fail <text>         the script must fail, with <text> in its error or a failure
    // absent: <text>              no failure may say <text> (it must not have run)
    // log: <text>                 the report's log must have this line
    // repeat: 2                   run it that many times ...
    // identical: end.png          ... and these files must be byte for byte the same each time
    // file: eyes.png              this file must exist afterwards (repeatable)
    // timeout: 120                seconds (default 120)

The line printed for each: PASS / FAIL / SKIP, the name, checks, frames,
milliseconds (and why, for a failure). The exit code is 1 if any failed.
"""

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPTS = os.path.join(ROOT, 'tests', 'scripts')
WINDOWS = sys.platform == 'win32'
EXE = '.exe' if WINDOWS else ''


def target_dir():
    return os.environ.get('CARGO_TARGET_DIR') or os.path.join(ROOT, 'target')


def release(*parts):
    return os.path.join(target_dir(), 'release', *parts)


APPS = {
    'probe': release('examples', 'probe_client' + EXE),
    'scene': release('examples', 'scene' + EXE),
}
SERVER = release('xrmimic-server' + EXE)
RUNTIME = release('xrmimic_runtime.dll' if WINDOWS else 'libxrmimic_runtime.so')


KEYS = {'app', 'platform', 'env', 'device', 'server', 'expect', 'absent', 'log', 'repeat', 'identical', 'file', 'timeout'}


def header(path):
    """The script's leading // lines, as (key, value) pairs."""
    meta = []
    with open(path, encoding='utf-8') as fh:
        for line in fh:
            line = line.strip()
            if not line.startswith('//'):
                break
            m = re.match(r'//\s*([a-z]+):\s*(.*)$', line)
            if m and m.group(1) in KEYS:
                meta.append((m.group(1), m.group(2).strip()))
    return meta


def manifest(work):
    """An OpenXR runtime manifest for this checkout's build."""
    path = os.path.join(work, 'xrmimic.json')
    with open(path, 'w', encoding='utf-8') as fh:
        json.dump({'file_format_version': '1.0.0', 'runtime': {'name': 'XRMimic', 'library_path': RUNTIME}}, fh)
    return path


class Result:
    def __init__(self, name, status, why='', report=None, ms=0, work=''):
        self.name, self.status, self.why, self.report, self.ms, self.work = name, status, why, report or {}, ms, work

    def line(self):
        r = self.report
        counts = f"{r.get('checks', 0):3} checks {r.get('frames', 0):5} frames" if r else ' ' * 23
        why = f'  {self.why}' if self.why else ''
        return f'{self.status:4} {self.name:32} {counts} {self.ms:6} ms{why}'


def run_once(name, meta, server, work):
    """Run the script once in `work`: (report or None, why not, ms)."""
    app = APPS[dict(meta).get('app', 'probe')]
    script = os.path.join(work, name + '.rhai')
    report = os.path.join(work, 'report.json')
    if os.path.exists(report):
        os.remove(report)
    env = {k: v for k, v in os.environ.items() if not k.startswith('XRMIMIC_') and k != 'XR_RUNTIME_JSON'}
    env.update({
        'XR_RUNTIME_JSON': manifest(work),
        'XRMIMIC_HIDDEN': '1',
        'XRMIMIC_LOG': os.path.join(work, 'xrmimic.log'),
        'XRMIMIC_RECORD_DIR': work,
        # The device starts as Quest 2 with the script's settings, and is saved here, nowhere else.
        'XRMIMIC_DEVICE_FILE': os.path.join(work, 'device.ini'),
    })
    with open(env['XRMIMIC_DEVICE_FILE'], 'w', encoding='utf-8') as fh:
        fh.write(''.join(v + '\n' for k, v in meta if k == 'device'))
    if not WINDOWS:
        # Whatever is kept between runs, kept here (and never the system's OpenXR runtime).
        env['XDG_CONFIG_HOME'] = os.path.join(work, 'config')
        env.setdefault('XDG_RUNTIME_DIR', work)
    for k, v in meta:
        if k == 'env':
            key, _, value = v.partition('=')
            env[key.strip()] = value.strip()
    scripting = {'XRMIMIC_SCRIPT': script, 'XRMIMIC_SCRIPT_REPORT': report, 'XRMIMIC_SCRIPT_EXIT': '1'}
    timeout = float(dict(meta).get('timeout', 120))
    started = time.monotonic()
    srv = None
    app_env = dict(env)
    if server:
        # The headset (and the script) in xrmimic-server, with the app's environment.
        pipe = f'xrmimic-scripts-{os.getpid()}-{name}'
        app_env.update({'XRMIMIC_SERVER': 'local', 'XRMIMIC_SERVER_PIPE': pipe})
        srv_env = dict(app_env, XRMIMIC_LOG=os.path.join(work, 'server.log'), **scripting)
        srv = subprocess.Popen([SERVER], env=srv_env, cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.3)
    else:
        app_env.update(scripting)
    why = ''
    try:
        with open(os.path.join(work, 'app.out'), 'w', encoding='utf-8') as out:
            p = subprocess.run([app], env=app_env, cwd=work, stdout=out, stderr=subprocess.STDOUT, timeout=timeout)
        if srv is not None:
            try:
                srv.wait(timeout=30)
            except subprocess.TimeoutExpired:
                why = 'the server did not end'
        code = p.returncode
    except subprocess.TimeoutExpired:
        why = f'timed out after {timeout:.0f} s'
        code = None
    finally:
        if srv is not None and srv.poll() is None:
            srv.kill()
            srv.wait()
    ms = int((time.monotonic() - started) * 1000)
    if not os.path.exists(report):
        return None, why or f'no report (exit code {code}; see {work})', ms
    with open(report, encoding='utf-8') as fh:
        rep = json.load(fh)
    if not why and code not in (0, 1) and not server:
        why = f'the app ended with exit code {code}'
    return rep, why, ms


def messages(rep):
    out = [rep.get('error') or '']
    out += [f.get('message', '') for f in rep.get('failures', [])]
    return [m for m in out if m]


def run(name, server):
    path = os.path.join(SCRIPTS, name + '.rhai')
    meta = header(path)
    d = dict(meta)
    platform = d.get('platform')
    if platform and platform != ('windows' if WINDOWS else 'linux'):
        return Result(name, 'SKIP', f'{platform} only')
    app = APPS[d.get('app', 'probe')]
    if not os.path.exists(app):
        return Result(name, 'SKIP' if d.get('app') == 'scene' and not WINDOWS else 'FAIL', f'{app} not built')
    if server and d.get('server') == 'skip':
        return Result(name, 'SKIP', 'not with --server')
    work = tempfile.mkdtemp(prefix=f'xrmimic-script-{name}-')
    shutil.copy(path, work)
    lib = os.path.join(SCRIPTS, 'lib')
    if os.path.isdir(lib):
        shutil.copytree(lib, os.path.join(work, 'lib'))
    repeat = int(d.get('repeat', 1))
    identical = d.get('identical', '').split()
    seen = {}
    total = 0
    rep = None
    for i in range(repeat):
        rep, why, ms = run_once(name, meta, server, work)
        total += ms
        if rep is None or why:
            return Result(name, 'FAIL', why, rep, total, work)
        want_fail = d.get('expect', '')
        if want_fail.startswith('fail'):
            text = want_fail[4:].strip()
            if rep.get('passed'):
                return Result(name, 'FAIL', 'passed, but it should fail', rep, total, work)
            if text and not any(text in m for m in messages(rep)):
                return Result(name, 'FAIL', f'failed without {text!r}: {messages(rep)}', rep, total, work)
        elif not rep.get('passed'):
            return Result(name, 'FAIL', '; '.join(messages(rep))[:300], rep, total, work)
        for k, v in meta:
            if k == 'absent' and any(v in m for m in messages(rep)):
                return Result(name, 'FAIL', f'{v!r} ran', rep, total, work)
            if k == 'log' and v not in rep.get('log', []):
                return Result(name, 'FAIL', f'no log line {v!r}: {rep.get("log")}', rep, total, work)
        for f in identical:
            with open(os.path.join(work, f), 'rb') as fh:
                data = fh.read()
            if f in seen and seen[f] != data:
                return Result(name, 'FAIL', f'{f} differs between runs 1 and {i + 1}', rep, total, work)
            seen[f] = data
    for k, v in meta:
        if k == 'file' and not (os.path.exists(os.path.join(work, v)) and os.path.getsize(os.path.join(work, v)) > 0):
            return Result(name, 'FAIL', f'no {v} written', rep, total, work)
    return Result(name, 'PASS', '', rep, total, work)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('-k', dest='pattern', help='only scripts whose name contains this')
    ap.add_argument('-j', dest='jobs', type=int, default=4, help='scripts at once (default 4)')
    ap.add_argument('-v', dest='verbose', action='store_true', help="print each failure's report")
    ap.add_argument('--server', action='store_true', help='run the headset in xrmimic-server')
    ap.add_argument('--keep', action='store_true', help="keep the work folders of scripts that passed")
    args = ap.parse_args()
    if not os.path.exists(RUNTIME):
        print(f'{RUNTIME} not built: cargo build --release --examples')
        return 2
    if args.server and not os.path.exists(SERVER):
        print(f'{SERVER} not built')
        return 2
    names = sorted(f[:-5] for f in os.listdir(SCRIPTS) if f.endswith('.rhai'))
    if args.pattern:
        names = [n for n in names if args.pattern in n]
    started = time.monotonic()
    results = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        futures = {pool.submit(run, n, args.server): n for n in names}
        for f in concurrent.futures.as_completed(futures):
            r = f.result()
            results.append(r)
            print(r.line(), flush=True)
            if r.status == 'FAIL' and args.verbose and r.report:
                print(json.dumps(r.report, indent=1)[:4000])
            if r.status == 'PASS' and not args.keep and r.work:
                shutil.rmtree(r.work, ignore_errors=True)
    by = {s: sum(1 for r in results if r.status == s) for s in ('PASS', 'FAIL', 'SKIP')}
    secs = time.monotonic() - started
    print(f"{by['PASS']} passed, {by['FAIL']} failed, {by['SKIP']} skipped, in {secs:.1f} s"
          f"{' (xrmimic-server)' if args.server else ''}")
    for r in sorted(results, key=lambda r: r.name):
        if r.status == 'FAIL':
            print(f'  FAIL {r.name}: {r.why} ({r.work})')
    return 1 if by['FAIL'] else 0


if __name__ == '__main__':
    sys.exit(main())
