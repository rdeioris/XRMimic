#!/usr/bin/env python3
"""XRMimic's script suite: every tests/scripts/*.rhai, run headless in its app.

Standard library only; Windows and Linux.

    python tests/scripts.py              every script (after cargo build --release --lib --bins --examples)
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

    // app: probe | scene | chrome which app (default probe; chrome: a WebXR
                                   page in Chrome against xrmimic-server, see webxr_chrome.py)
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

and for Chrome scripts (Windows and Linux, where the runner starts a headless
GNOME Shell for Chrome unless WAYLAND_DISPLAY is set; skipped when Chrome is
not found):

    // page: probe                 the page in tests/chrome (default probe)
    // features: hand-tracking     WebXR optional features to ask for (comma-separated)
    // restart: 1                  enter VR again when the page's session ends, that many times
    // page-expect: <JS>           true in the page once the script ended (repeatable)
    // chrome-args: --flag         more Chrome switches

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
import threading
import time

import webxr_chrome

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
BUILD = 'cargo build --release --lib --bins --examples'
SERVER = release('xrmimic-server' + EXE)
RUNTIME = release('xrmimic_runtime.dll' if WINDOWS else 'libxrmimic_runtime.so')


KEYS = {'app', 'platform', 'env', 'device', 'server', 'expect', 'absent', 'log', 'repeat', 'identical', 'file', 'timeout',
        'page', 'features', 'restart', 'page-expect', 'chrome-args'}
CHROME = webxr_chrome.find_chrome()
# One Chrome at a time: each has a GPU process, an XR process and a server.
CHROME_LANE = threading.Semaphore(1)
# Set when the run is interrupted: scripts under way end their processes and give up.
STOP = threading.Event()


def header(path):
    """The script's leading // lines, as (key, value) pairs."""
    meta = []
    with open(path, encoding='utf-8') as fh:
        for line in fh:
            line = line.strip()
            if not line.startswith('//'):
                break
            m = re.match(r'//\s*([a-z-]+):\s*(.*)$', line)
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
    chrome = dict(meta).get('app') == 'chrome'
    app = None if chrome else APPS[dict(meta).get('app', 'probe')]
    script = os.path.join(work, name + '.rhai')
    report = os.path.join(work, 'report.json')
    # The last round's (// repeat): both are waited for below.
    for f in (report, os.path.join(work, 'server.log')):
        if os.path.exists(f):
            os.remove(f)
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
    if chrome:
        with CHROME_LANE:
            started = time.monotonic()
            rep, why = run_chrome(name, meta, work, env, scripting, timeout)
            return rep, why, int((time.monotonic() - started) * 1000)
    started = time.monotonic()
    srv = None
    app_env = dict(env)
    if server:
        # The headset (and the script) in xrmimic-server, with the app's environment.
        pipe = f'xrmimic-scripts-{os.getpid()}-{name}'
        app_env.update({'XRMIMIC_SERVER': 'local', 'XRMIMIC_SERVER_PIPE': pipe})
        srv_env = dict(app_env, XRMIMIC_LOG=os.path.join(work, 'server.log'), **scripting)
        srv = subprocess.Popen([SERVER], env=srv_env, cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        webxr_chrome.wait_server(srv, srv_env['XRMIMIC_LOG'])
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
    # After a script that passed the app quits by itself; 1 is a failed one's.
    for what, c in [('app', code)] + ([('server', srv.returncode)] if srv is not None else []):
        if not why and c not in ((0,) if rep.get('passed') else (0, 1)):
            why = 'the app did not quit after the script' if c == 4 else f'the {what} ended with exit code {c}'
    return rep, why, ms


def run_chrome(name, meta, work, env, scripting, timeout):
    """A script on a WebXR page in Chrome (// app: chrome): the headset and
    the script in xrmimic-server, Chrome's runtime its client. (report or
    None, why not)."""
    d = dict(meta)
    report = scripting['XRMIMIC_SCRIPT_REPORT']
    features = [f.strip() for f in d.get('features', '').split(',') if f.strip()]
    restarts = int(d.get('restart', 0))
    pipe = f'xrmimic-chrome-{os.getpid()}-{name}'
    app_env = dict(env, XRMIMIC_SERVER='local', XRMIMIC_SERVER_PIPE=pipe,
                   XR_RUNTIME_JSON=webxr_chrome.runtime_manifest(work, RUNTIME))
    # The server stays up when the script ends (no XRMIMIC_SCRIPT_EXIT): Chrome
    # is closed first, while its runtime still has the server to talk to.
    srv_env = dict(env, XRMIMIC_SERVER_PIPE=pipe, XRMIMIC_LOG=os.path.join(work, 'server.log'), **scripting)
    del srv_env['XRMIMIC_SCRIPT_EXIT']
    if not WINDOWS:
        try:
            webxr_chrome.linux_display(app_env, srv_env)
        except (OSError, RuntimeError) as e:
            return None, str(e)
    deadline = time.monotonic() + timeout
    srv = subprocess.Popen([SERVER], env=srv_env, cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    pages = webxr_chrome.Pages()
    browser = None
    why = ''
    try:
        webxr_chrome.wait_server(srv, srv_env['XRMIMIC_LOG'])
        url = pages.url(d.get('page', 'probe'))
        browser = webxr_chrome.Chrome(CHROME, work, url, app_env, headless=os.environ.get('XRMIMIC_CHROME_WINDOW') != '1',
                                      extra=d.get('chrome-args', '').split())
        browser.connect()
        browser.grant(url.rsplit('/', 1)[0], ['vr'] + (['handTracking'] if 'hand-tracking' in features else []))
        if not browser.wait_for("typeof webprobeStart === 'function'"):
            return None, 'the page did not load'
        start = f'webprobeStart({json.dumps(features)})'
        if browser.page.evaluate(start) != 'running':
            return None, f'the session did not start: {browser.page.evaluate("JSON.stringify(webprobe.errors)")}'
        started = 1
        # Until the script ends (its report is written); a new session each time the
        # page's ends, as many times as // restart says.
        while srv.poll() is None and not os.path.exists(report):
            if time.monotonic() > deadline:
                why = f'timed out after {timeout:.0f} s'
                break
            if STOP.is_set():
                why = 'interrupted'
                break
            if started <= restarts and browser.page.evaluate('webprobe.ended'):
                time.sleep(0.2)
                if browser.page.evaluate(start) != 'running':
                    why = f'session {started + 1} did not start: {browser.page.evaluate("JSON.stringify(webprobe.errors)")}'
                    break
                started += 1
            browser.note_processes()
            time.sleep(0.1)
        if srv.poll() is not None and not why:
            why = f'the server ended (exit code {srv.returncode}) without a report'
        for k, v in meta:
            # The page's events may come a moment after the script's end.
            if k == 'page-expect' and not why and not browser.wait_for(v, 5):
                why = f'the page: {v} is not true (see page.json)'
        state = browser.page.evaluate('webprobeState()')
        with open(os.path.join(work, 'page.json'), 'w', encoding='utf-8') as fh:
            fh.write(state or '')
    except (OSError, RuntimeError) as e:
        why = why or f'Chrome: {e}'
    finally:
        if browser:
            browser.close()
        if srv.poll() is None:
            srv.kill()
            srv.wait()
        pages.shutdown()
    if not os.path.exists(report):
        return None, why or f'no report (see {work})'
    with open(report, encoding='utf-8') as fh:
        return json.load(fh), why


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
    if d.get('app') == 'chrome':
        if not CHROME:
            return Result(name, 'SKIP', 'Chrome not found (CHROME= its path)')
        if not os.path.exists(SERVER):
            return Result(name, 'FAIL', f'{SERVER} not built: {BUILD}')
    if d.get('app', 'probe') not in (*APPS, 'chrome'):
        return Result(name, 'FAIL', f"// app: {d['app']} is not one of {', '.join((*APPS, 'chrome'))}")
    app = APPS.get(d.get('app', 'probe'), SERVER)
    if not os.path.exists(app):
        return Result(name, 'SKIP' if d.get('app') == 'scene' and not WINDOWS else 'FAIL', f'{app} not built: {BUILD}')
    if server and d.get('server') == 'skip':
        return Result(name, 'SKIP', 'not with --server')
    work = tempfile.mkdtemp(prefix=f'xrmimic-script-{name}-')
    if d.get('app') == 'chrome':
        webxr_chrome.grant_sandbox(work)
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
        if STOP.is_set():
            return Result(name, 'SKIP', 'interrupted', work=work)
        rep, why, ms = run_once(name, meta, server, work)
        total += ms
        if rep is None or why:
            if rep is not None and not rep.get('passed') and not d.get('expect'):
                why = '; '.join(messages(rep) + [why])[:300]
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
        print(f'{RUNTIME} not built: {BUILD}')
        return 2
    if args.server and not os.path.exists(SERVER):
        print(f'{SERVER} not built: {BUILD}')
        return 2
    names = sorted(f[:-5] for f in os.listdir(SCRIPTS) if f.endswith('.rhai'))
    if args.pattern:
        names = [n for n in names if args.pattern in n]
    started = time.monotonic()
    results = []
    pool = concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs))
    try:
        futures = {pool.submit(run, n, args.server): n for n in names}
        for f in concurrent.futures.as_completed(futures):
            r = f.result()
            results.append(r)
            print(r.line(), flush=True)
            if r.status == 'FAIL' and args.verbose and r.report:
                print(json.dumps(r.report, indent=1)[:4000])
            if r.status == 'PASS' and not args.keep and r.work:
                shutil.rmtree(r.work, ignore_errors=True)
    except KeyboardInterrupt:
        # Stopped: let the scripts under way end what they started (each
        # gives up at once), start no more, then end Chrome and the compositor.
        STOP.set()
        pool.shutdown(wait=True, cancel_futures=True)
        webxr_chrome.wait_closed()
        print('interrupted')
        return 130
    pool.shutdown()
    left = webxr_chrome.wait_closed()
    for r in results:
        # A Chrome still exiting above held files in its folder.
        if r.status == 'PASS' and not args.keep and r.work:
            shutil.rmtree(r.work, ignore_errors=True)
    if left:
        print(f'Chrome processes ended but still exiting 3 minutes later (browser PIDs {left})')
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
