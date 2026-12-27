#!/usr/bin/env python3
"""Run an OpenXR app or a WebXR page on XRMimic under a test script; pass or fail.

Standard library only (Python 3.9+). Nothing system-wide changes: the app (or
Chrome) finds XRMimic through XR_RUNTIME_JSON, never the system's runtime.

    python xrmimic-test.py app  test.rhai -- C:\\Game\\Game.exe -vr     a native OpenXR app
    python xrmimic-test.py app  test.rhai --wine -- proton run Game.exe  a Windows app through Wine or Proton (Linux)
    python xrmimic-test.py web  test.rhai http://localhost:8080/        a WebXR page in Chrome
    python xrmimic-test.py web  test.rhai index.html --serve C:\\site    a folder served on localhost

The script runs inside the runtime on the frame-stepped clock from the
session's first frame (see TESTING.md). Everything a run makes goes to the
output folder (--out, default xrmimic-out\\<script name> next to the script):
the script and its lib\\ folder copied there (so captures land there),
report.json, xrmimic.log, and for the web: server.log, chrome.log, page.json.

Exit code: 0 the script passed, 1 it failed (or checked nothing, or the app
crashed or did not quit after it), 2 the run did not get that far
(no report: the app did not start a session, Chrome not found, a timeout ...).
"""

import argparse
import http.server
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
WINDOWS = sys.platform == 'win32'
EXE = '.exe' if WINDOWS else ''
DLL = 'xrmimic_runtime.dll'
LIB = DLL if WINDOWS else 'libxrmimic_runtime.so'
# What the runtime ends a process with whose app is still there 15 s after a script that passed.
NOT_QUIT = 4


def folder_of(lib):
    """Where the runtime and the server are: XRMIMIC_BIN, the package's folder
    (this file in its test\\ folder), or a checkout's build (tools\\test in it)."""
    target = os.environ.get('CARGO_TARGET_DIR') or os.path.join(HERE, '..', '..', 'target')
    for d in (os.environ.get('XRMIMIC_BIN', ''), os.path.dirname(HERE), HERE, os.path.join(target, 'release'),
              os.path.join(target, 'x86_64-pc-windows-gnu', 'release')):
        if os.path.isfile(os.path.join(d, lib)):
            return os.path.abspath(d)
    return None


BIN = folder_of(LIB)
sys.path[:0] = [HERE, os.path.join(HERE, '..', '..', 'tests')]

# The Chrome driver (DevTools over a WebSocket, Chrome's processes ended by PID).
import webxr_chrome  # noqa: E402

ENTER_VR = r"""(() => {
  const re = /\b(enter|start|launch)\s*(vr|xr)\b|^\s*vr\s*$|immersive/i;
  const el = [...document.querySelectorAll('button, a, [role=button], input[type=button], input[type=submit]')]
    .find(e => !e.disabled && re.test((e.textContent || e.value || e.getAttribute('aria-label') || '').trim()));
  if (!el) return false;
  el.click();
  return true;
})()"""


def fail(msg):
    print(f'ERROR {msg}', file=sys.stderr)
    sys.exit(2)


def prepare(args):
    """The output folder, with the script (and its lib folder) in it."""
    script = os.path.abspath(args.script)
    if not os.path.isfile(script):
        fail(f'no script {script}')
    name = os.path.splitext(os.path.basename(script))[0]
    out = os.path.abspath(args.out or os.path.join(os.path.dirname(script), 'xrmimic-out', name))
    os.makedirs(out, exist_ok=True)
    for f in ('report.json', 'page.json', 'server.log'):
        if os.path.exists(os.path.join(out, f)):
            os.remove(os.path.join(out, f))
    shutil.copy(script, os.path.join(out, name + '.rhai'))
    lib = os.path.join(os.path.dirname(script), 'lib')
    if os.path.isdir(lib):
        shutil.copytree(lib, os.path.join(out, 'lib'), dirs_exist_ok=True)
    return name, out


def environment(args, out):
    """A clean XRMimic environment: none of the caller's XRMIMIC_* settings."""
    env = {k: v for k, v in os.environ.items() if not k.startswith('XRMIMIC_') and k != 'XR_RUNTIME_JSON'}
    env.update({
        'XRMIMIC_LOG': os.path.join(out, 'xrmimic.log'),
        'XRMIMIC_RECORD_DIR': out,
        # The device starts as Quest 2 with --device's settings, and is saved here only.
        'XRMIMIC_DEVICE_FILE': os.path.join(out, 'device.ini'),
    })
    if not args.window:
        env['XRMIMIC_HIDDEN'] = '1'
    with open(env['XRMIMIC_DEVICE_FILE'], 'w', encoding='utf-8') as fh:
        fh.write(''.join(v + '\n' for v in args.device))
    if not WINDOWS and LIB != DLL:
        env['XDG_CONFIG_HOME'] = os.path.join(out, 'config')
        env.setdefault('XDG_RUNTIME_DIR', out)
    for kv in args.env:
        k, _, v = kv.partition('=')
        env[k.strip()] = v.strip()
    return env


def wine_path(path):
    """Wine shows Linux's / as drive Z:."""
    return 'Z:' + path.replace('/', '\\')


def wine_env(env):
    """`env` with the paths XRMimic and the OpenXR loader read as Wine names them."""
    return {k: wine_path(v) if v.startswith('/') and (k.startswith('XRMIMIC_') or k == 'XR_RUNTIME_JSON') else v
            for k, v in env.items()}


def stop_wine(report):
    """End what a Wine run left: its processes are no children of the one
    started here, but all have its environment, `report` in it."""
    mark = f'XRMIMIC_SCRIPT_REPORT={wine_path(report)}\0'.encode()
    for pid in filter(str.isdigit, os.listdir('/proc')):
        try:
            with open(f'/proc/{pid}/environ', 'rb') as fh:
                if mark in fh.read():
                    os.kill(int(pid), signal.SIGKILL)
        except OSError:
            pass  # gone, or another user's


def manifest(out, wine=False):
    path = os.path.join(out, 'xrmimic.json')
    lib = os.path.join(BIN, LIB)
    with open(path, 'w', encoding='utf-8') as fh:
        json.dump({'file_format_version': '1.0.0',
                   'runtime': {'name': 'XRMimic', 'library_path': wine_path(lib) if wine else lib}}, fh)
    return path


def server(env, scripting, out, pipe):
    srv_env = dict(env, XRMIMIC_SERVER_PIPE=pipe, XRMIMIC_LOG=os.path.join(out, 'server.log'), **scripting)
    srv = subprocess.Popen([os.path.join(BIN, 'xrmimic-server' + EXE)], env=srv_env, cwd=out,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    webxr_chrome.wait_server(srv, srv_env['XRMIMIC_LOG'])
    return srv


def stop(proc):
    if proc is not None and proc.poll() is None:
        proc.kill()
        proc.wait()


def run_app(args, name, out):
    env = environment(args, out)
    env['XR_RUNTIME_JSON'] = manifest(out, args.wine)
    report = os.path.join(out, 'report.json')
    scripting = {'XRMIMIC_SCRIPT': os.path.join(out, name + '.rhai'), 'XRMIMIC_SCRIPT_REPORT': report,
                 'XRMIMIC_SCRIPT_EXIT': '1'}
    srv = None
    app_env = dict(env)
    if args.server:
        pipe = f'xrmimic-test-{os.getpid()}'
        srv = server(env, scripting, out, pipe)
        app_env.update({'XRMIMIC_SERVER': 'local', 'XRMIMIC_SERVER_PIPE': pipe})
    else:
        app_env.update(scripting)
    if args.wine:
        app_env = wine_env(app_env)
    why = ''
    started = time.monotonic()
    try:
        with open(os.path.join(out, 'app.out'), 'w', encoding='utf-8') as fh:
            app = subprocess.Popen(args.command, env=app_env, cwd=args.cwd or out, stdout=fh, stderr=subprocess.STDOUT)
            # Until the report is written and the app has quit (it is asked to, at
            # the script's end), or the time is up.
            while app.poll() is None:
                if time.monotonic() - started > args.timeout:
                    why = f'timed out after {args.timeout:.0f} s'
                    break
                if os.path.exists(report) and time.time() - os.path.getmtime(report) > 20:
                    why = 'the app did not quit after the script (ended it)'
                    break
                time.sleep(0.1)
            stop(app)
            if args.wine and why:
                stop_wine(report)
        code = app.returncode
        # With --server the script ends the server (once the app is gone), so
        # the server has the exit code; one still there is ended below.
        if srv and not code and not why and os.path.exists(report):
            try:
                code = srv.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
    except OSError as e:
        fail(f'cannot start {args.command[0]}: {e}')
    finally:
        stop(srv)
    return report, why, code


class Folder(http.server.ThreadingHTTPServer):
    """A folder on 127.0.0.1 (localhost is a secure context for WebXR)."""

    def __init__(self, root):
        class Handler(http.server.SimpleHTTPRequestHandler):
            def __init__(self, *a, **k):
                super().__init__(*a, directory=root, **k)

            def log_message(self, *a):
                pass

        super().__init__(('127.0.0.1', args_port()), Handler)
        threading.Thread(target=self.serve_forever, daemon=True).start()


def args_port():
    return int(os.environ.get('XRMIMIC_TEST_PORT', '0'))


def run_web(args, name, out):
    chrome = args.chrome or webxr_chrome.find_chrome()
    if not chrome:
        fail('Chrome not found (install it, or pass --chrome <path to chrome.exe>)')
    env = environment(args, out)
    report = os.path.join(out, 'report.json')
    scripting = {'XRMIMIC_SCRIPT': os.path.join(out, name + '.rhai'), 'XRMIMIC_SCRIPT_REPORT': report}
    webxr_chrome.grant_sandbox(out)
    pipe = f'xrmimic-test-{os.getpid()}'
    # Chrome's XR process is sandboxed: the headset and the script run in
    # xrmimic-server, and Chrome's runtime (a copy in the output folder) is its client.
    app_env = dict(env, XRMIMIC_SERVER='local', XRMIMIC_SERVER_PIPE=pipe,
                   XR_RUNTIME_JSON=webxr_chrome.runtime_manifest(out, os.path.join(BIN, LIB)))
    srv_env = dict(env)
    if not WINDOWS:
        try:
            webxr_chrome.linux_display(app_env, srv_env)
        except (OSError, RuntimeError) as e:
            fail(str(e))
    srv = server(srv_env, scripting, out, pipe)
    folder = Folder(os.path.abspath(args.serve)) if args.serve else None
    url = args.url
    if folder:
        url = f'http://localhost:{folder.server_address[1]}/{url.lstrip("/")}'
    browser = None
    why = ''
    started = time.monotonic()
    try:
        browser = webxr_chrome.Chrome(chrome, out, url, app_env, headless=not args.window,
                                      extra=args.chrome_arg)
        browser.connect()
        origin = '/'.join(url.split('/')[:3])
        perms = ['vr'] + (['handTracking'] if args.hand_tracking else [])
        browser.grant(origin, perms)
        enter = args.enter or ENTER_VR
        # The page may build its button late: try for a while.
        if not browser.wait_for(enter, args.enter_timeout):
            why = 'could not enter VR: ' + ('--enter never returned true' if args.enter
                                            else 'no "Enter VR" button found (pass --enter "<JS that starts the session>")')
        while not why and srv.poll() is None and not os.path.exists(report):
            if time.monotonic() - started > args.timeout:
                why = f'timed out after {args.timeout:.0f} s'
                break
            browser.note_processes()
            time.sleep(0.1)
        if srv.poll() is not None and not why and not os.path.exists(report):
            why = f'the server ended (exit code {srv.returncode}) without a report'
        for js in args.page_expect:
            if not why and not browser.wait_for(js, 5):
                why = f'the page: {js} is not true'
        if args.page_state:
            try:
                value = browser.page.evaluate(f'JSON.stringify({args.page_state})')
                with open(os.path.join(out, 'page.json'), 'w', encoding='utf-8') as fh:
                    fh.write(value or '')
            except RuntimeError as e:
                why = why or f'--page-state: {e}'
    except (OSError, RuntimeError) as e:
        why = why or f'Chrome: {e}'
    finally:
        if browser:
            browser.close()
        stop(srv)
        if folder:
            folder.shutdown()
        webxr_chrome.wait_closed()
    return report, why, 0


def summary(report, why, code, out):
    if not os.path.exists(report):
        print(f'ERROR {why or f"no report, exit code {code}"}  (see {out}: xrmimic.log / server.log / app.out / chrome.log)')
        return 2
    with open(report, encoding='utf-8') as fh:
        rep = json.load(fh)
    if rep.get('passed') and not why:
        if code == NOT_QUIT:
            why = 'the app did not quit after the script (the runtime ended it)'
        elif code:
            why = f'the app (or its server) ended with exit code {code} after the script'
        elif not rep.get('checks'):
            why = 'the script checked nothing (no expect or require ran)'
    passed = rep.get('passed') and not why
    print(f"{'PASS' if passed else 'FAIL'}  {rep.get('checks', 0)} checks, {rep.get('failed', 0)} failed, "
          f"{rep.get('frames', 0)} frames, {rep.get('duration_ms', 0)} ms")
    if rep.get('error'):
        print(f"  script error: {rep['error']}")
    for f in rep.get('failures', []):
        print(f"  frame {f.get('frame', '?')}: {f.get('message', '')}")
    if why:
        print(f'  {why}')
    for line in rep.get('log', [])[-20:]:
        print(f'  log: {line}')
    print(f'  output: {out}')
    return 0 if passed else 1


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__.split('\n', 2)[2])
    sub = ap.add_subparsers(dest='mode', required=True)

    def common(p):
        p.add_argument('script', help='the .rhai test script')
        p.add_argument('--out', help='output folder (default: xrmimic-out\\<name> next to the script)')
        p.add_argument('--timeout', type=float, default=180, help='seconds for the whole run (default 180)')
        p.add_argument('--device', action='append', default=[], metavar='KEY=VALUE',
                       help='a device setting at start, e.g. preset=index or ipd_mm=70 (repeatable)')
        p.add_argument('--env', action='append', default=[], metavar='NAME=VALUE', help='more environment (repeatable)')
        p.add_argument('--window', action='store_true', help='show the headset window (and Chrome) instead of headless')

    a = sub.add_parser('app', help='a native OpenXR app')
    common(a)
    a.add_argument('--server', action='store_true', help='the headset (and the script) in xrmimic-server')
    a.add_argument('--wine', action='store_true',
                   help='Linux: the app is a Windows program started through Wine or Proton (uses xrmimic_runtime.dll)')
    a.add_argument('--cwd', help="the app's working folder (default: the output folder)")
    # The app and its arguments come after "--" (taken off before parsing).

    w = sub.add_parser('web', help='a WebXR page in Chrome')
    common(w)
    w.add_argument('url', help='the page (with --serve: a path in that folder)')
    w.add_argument('--serve', metavar='DIR', help='serve this folder on localhost and open url in it')
    w.add_argument('--enter', metavar='JS', help='JS that starts the XR session and returns true '
                   '(run with a user gesture; default: click the button saying "Enter VR")')
    w.add_argument('--enter-timeout', type=float, default=30, help='seconds to keep trying --enter (default 30)')
    w.add_argument('--hand-tracking', action='store_true', help="grant WebXR's hand-tracking permission")
    w.add_argument('--page-expect', action='append', default=[], metavar='JS',
                   help='must be true in the page after the script (repeatable)')
    w.add_argument('--page-state', metavar='JS', help='a value of the page to save as page.json')
    w.add_argument('--chrome', help='chrome.exe (default: CHROME, then the usual install)')
    w.add_argument('--chrome-arg', action='append', default=[], help='one more Chrome switch (repeatable)')

    argv = sys.argv[1:]
    command = []
    if '--' in argv:
        i = argv.index('--')
        argv, command = argv[:i], argv[i + 1:]
    args = ap.parse_args(argv)
    args.command = command
    if args.mode == 'app' and args.wine:
        if WINDOWS or args.server:
            fail('--wine is for Linux, without --server')
        global LIB, BIN
        LIB, BIN = DLL, folder_of(DLL)
    if BIN is None:
        fail(f'{LIB} not found next to this tool or in target/release')
    if args.mode == 'app' and not args.command:
        fail('no app: python xrmimic-test.py app test.rhai -- C:\\Path\\To\\App.exe')
    name, out = prepare(args)
    report, why, code = (run_app if args.mode == 'app' else run_web)(args, name, out)
    sys.exit(summary(report, why, code, out))


if __name__ == '__main__':
    main()
