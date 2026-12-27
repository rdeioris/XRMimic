"""Chrome for the script suite (tests/scripts.py): a WebXR page against
xrmimic-server, its session started through the DevTools protocol.

Standard library only. Chrome's XR process is sandboxed (it cannot listen on
a port nor run a script thread the runner can reach), so the headset and the
script run in xrmimic-server and Chrome's runtime is a client of it
(XRMIMIC_SERVER=local, a pipe of its own). Chrome gets its own profile in the
work folder, XR_RUNTIME_JSON at a copy of this build's runtime there (never
the system's runtime), and the page is served on localhost. The session is
started by calling webprobeStart() in the page with Runtime.evaluate and
userGesture: true: a gesture inside the page, no OS input.
"""

import base64
import http.server
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

WINDOWS = sys.platform == 'win32'
PAGES = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'chrome')


def find_chrome():
    """Chrome's executable, or None: CHROME, else the default install
    (Windows), else on Linux an unpacked Chrome in ~/chrome, then
    google-chrome or google-chrome-stable on the PATH."""
    if os.environ.get('CHROME'):
        path = os.environ['CHROME']
        return path if os.path.isfile(path) else None
    if WINDOWS:
        path = r'C:\Program Files\Google\Chrome\Application\chrome.exe'
        return path if os.path.isfile(path) else None
    path = os.path.expanduser('~/chrome/opt/google/chrome/google-chrome')
    if os.path.isfile(path):
        return path
    return shutil.which('google-chrome') or shutil.which('google-chrome-stable')


class DevTools:
    """A DevTools protocol connection over a hand-made WebSocket (RFC 6455)."""

    def __init__(self, url, timeout=30):
        rest = url.split('://', 1)[1]
        hostport, _, path = rest.partition('/')
        host, _, port = hostport.partition(':')
        self.sock = socket.create_connection((host, int(port)), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall((f'GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\n'
                           f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n').encode())
        head = b''
        while b'\r\n\r\n' not in head:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError('DevTools closed the connection')
            head += chunk
        head, _, self.buf = head.partition(b'\r\n\r\n')
        if b' 101 ' not in head.split(b'\r\n')[0]:
            raise ConnectionError(f'DevTools refused the WebSocket: {head[:200]!r}')
        self.next_id = 0

    def _read(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError('DevTools closed the connection')
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _send(self, opcode, data):
        head = bytes([0x80 | opcode])
        n = len(data)
        if n < 126:
            head += bytes([0x80 | n])
        elif n < 65536:
            head += bytes([0x80 | 126]) + struct.pack('>H', n)
        else:
            head += bytes([0x80 | 127]) + struct.pack('>Q', n)
        mask = os.urandom(4)
        self.sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def _message(self):
        parts = b''
        while True:
            b0, b1 = self._read(2)
            n = b1 & 0x7f
            if n == 126:
                n = struct.unpack('>H', self._read(2))[0]
            elif n == 127:
                n = struct.unpack('>Q', self._read(8))[0]
            data = self._read(n)
            opcode = b0 & 0x0f
            if opcode == 9:
                self._send(10, data)
                continue
            if opcode == 8:
                raise ConnectionError('DevTools closed the connection')
            parts += data
            if b0 & 0x80:
                return json.loads(parts)

    def call(self, method, params=None, timeout=30):
        self.next_id += 1
        mid = self.next_id
        self._send(1, json.dumps({'id': mid, 'method': method, 'params': params or {}}).encode())
        self.sock.settimeout(timeout)
        while True:
            msg = self._message()
            if msg.get('id') == mid:
                if 'error' in msg:
                    raise RuntimeError(f'{method}: {msg["error"]}')
                return msg.get('result', {})

    def evaluate(self, expression, timeout=30):
        """The expression's value in the page (awaited), with a user gesture."""
        r = self.call('Runtime.evaluate', {'expression': expression, 'awaitPromise': True,
                                           'userGesture': True, 'returnByValue': True}, timeout)
        if 'exceptionDetails' in r:
            raise RuntimeError(f'{expression[:60]}: {r["exceptionDetails"].get("exception", {}).get("description") or r["exceptionDetails"]}')
        return r.get('result', {}).get('value')

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


class Pages(http.server.ThreadingHTTPServer):
    """tests/chrome on 127.0.0.1 (localhost is a secure context for WebXR)."""

    def __init__(self):
        class Handler(http.server.SimpleHTTPRequestHandler):
            def __init__(self, *a, **k):
                super().__init__(*a, directory=PAGES, **k)

            def log_message(self, *a):
                pass

        super().__init__(('127.0.0.1', 0), Handler)
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def url(self, page):
        return f'http://localhost:{self.server_address[1]}/{page}.html'


def wait_server(srv, log, timeout=30):
    """Until xrmimic-server is up (its log, new for this run, names its pipe),
    has ended or the time is up. An app started then still tries for 2 s."""
    deadline = time.monotonic() + timeout
    while srv.poll() is None and time.monotonic() < deadline:
        try:
            with open(log, encoding='utf-8', errors='replace') as fh:
                if 'xrmimic-server on ' in fh.read():
                    return
        except OSError:
            pass  # not written yet
        time.sleep(0.01)


def grant_sandbox(work):
    """Chrome's XR process runs in an AppContainer: let it read the runtime
    and write its log in the work folder (and nowhere else)."""
    if WINDOWS:
        subprocess.run(['icacls', work, '/grant', '*S-1-15-2-1:(OI)(CI)(M)'],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


def runtime_manifest(work, runtime):
    """A copy of the runtime in the work folder (cargo can rebuild meanwhile)
    and a manifest naming it, for this Chrome alone."""
    lib = os.path.basename(runtime)
    shutil.copy(runtime, os.path.join(work, lib))
    path = os.path.join(work, 'xrmimic.json')
    with open(path, 'w', encoding='utf-8') as fh:
        json.dump({'file_format_version': '1.0.0', 'runtime': {'name': 'XRMimic', 'library_path': f'./{lib}'}}, fh)
    return path


class Compositor:
    """A headless Wayland compositor of the runner's own (GNOME Shell, no
    root, its own D-Bus session), for Chrome on Linux: headless Chrome's GPU
    process cannot share WebXR frames with the runtime (every frame arrives
    empty), a Wayland window's can. Ended by its process group, ours alone."""

    def __init__(self):
        run = os.environ.get('XDG_RUNTIME_DIR') or f'/run/user/{os.getuid()}'
        self.socket = os.path.join(run, f'xrmimic-scripts-wl-{os.getpid()}')
        self.log = os.path.join(tempfile.gettempdir(), f'xrmimic-scripts-wl-{os.getpid()}.log')
        with open(self.log, 'w', encoding='utf-8') as log:
            self.proc = subprocess.Popen(
                ['dbus-run-session', '--', 'gnome-shell', '--headless', '--wayland', '--no-x11',
                 '--virtual-monitor', '1920x1080', f'--wayland-display={os.path.basename(self.socket)}'],
                env=dict(os.environ, XDG_RUNTIME_DIR=run), stdin=subprocess.DEVNULL, stdout=log,
                stderr=subprocess.STDOUT, start_new_session=True)
        deadline = time.monotonic() + 30
        while not os.path.exists(self.socket):
            if self.proc.poll() is not None or time.monotonic() > deadline:
                self.close()
                raise RuntimeError(f'the Wayland compositor did not start (see {self.log})')
            time.sleep(0.1)
        self.started = True

    def close(self):
        if self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, 15)
                self.proc.wait(10)
            except (OSError, subprocess.TimeoutExpired):
                kill(self.proc.pid)
                self.proc.wait()
        if getattr(self, 'started', False):
            try:
                os.remove(self.log)
            except OSError:
                pass


COMPOSITOR = []
COMPOSITOR_LOCK = threading.Lock()


def wayland_display():
    """WAYLAND_DISPLAY for Chrome and the headset window on Linux: the
    session's, else (an absolute path to) the runner's own compositor,
    started on first use."""
    if os.environ.get('WAYLAND_DISPLAY'):
        return os.environ['WAYLAND_DISPLAY']
    with COMPOSITOR_LOCK:
        if not COMPOSITOR:
            COMPOSITOR.append(Compositor())
        return COMPOSITOR[0].socket


def own_display():
    """The display is the runner's own compositor, not a desktop session's."""
    return bool(COMPOSITOR) and not os.environ.get('WAYLAND_DISPLAY')


def linux_display(app_env, srv_env):
    """Linux: Chrome's window, and the headset's, on a Wayland compositor (the
    headset window composites every layer; headless shows only the
    projection, as the hidden window does on Windows). Raises OSError or
    RuntimeError when the runner's own compositor cannot start."""
    app_env['WAYLAND_DISPLAY'] = srv_env['WAYLAND_DISPLAY'] = wayland_display()
    if own_display():
        # No desktop session to answer Chrome on D-Bus: without one it
        # starts at once, on the desktop's bus it waits 25 s for a reply.
        app_env['DBUS_SESSION_BUS_ADDRESS'] = 'disabled:'
    srv_env.pop('XRMIMIC_HIDDEN', None)


def sandbox_usable(exe):
    """Whether Chrome's Linux sandbox can start: its setuid helper beside the
    executable owned by root and setuid, or user namespaces this user may
    map itself into (Ubuntu 23.10+ forbids that to a Chrome without an
    AppArmor profile, as an unpacked one is). Without either Chrome aborts
    rather than run unsandboxed, so the runner passes --no-sandbox."""
    helper = os.path.join(os.path.dirname(os.path.realpath(exe)), 'chrome-sandbox')
    try:
        st = os.stat(helper)
        if st.st_uid == 0 and st.st_mode & 0o4000:
            return True
    except OSError:
        pass
    try:
        return subprocess.run(['unshare', '-Ur', 'true'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              timeout=10).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def chrome_args(exe, profile, url, headless, extra=()):
    return [
        f'--user-data-dir={profile}',
        '--remote-debugging-port=0',
        '--no-first-run',
        '--no-default-browser-check',
        '--disable-features=Translate,CalculateNativeWinOcclusion',
        '--disable-backgrounding-occluded-windows',
        '--disable-renderer-backgrounding',
        '--disable-background-timer-throttling',
        # Linux: a window on a Wayland compositor (see wayland_display()).
        *((['--headless=new'] if headless else ['--window-position=-3000,-3000']) if WINDOWS
          else ['--ozone-platform=wayland']),
        '--window-size=800,600',
        *([] if WINDOWS else ['--enable-features=OpenXR', '--use-angle=vulkan']),
        *([] if WINDOWS or sandbox_usable(exe) else ['--no-sandbox']),
        *extra,
        url,
    ]


def processes():
    """{pid: (parent pid, executable name)} of every process (Windows)."""
    import ctypes
    from ctypes import wintypes

    class Entry(ctypes.Structure):
        _fields_ = [('dwSize', wintypes.DWORD), ('cntUsage', wintypes.DWORD), ('th32ProcessID', wintypes.DWORD),
                    ('th32DefaultHeapID', ctypes.c_size_t), ('th32ModuleID', wintypes.DWORD),
                    ('cntThreads', wintypes.DWORD), ('th32ParentProcessID', wintypes.DWORD),
                    ('pcPriClassBase', ctypes.c_long), ('dwFlags', wintypes.DWORD), ('szExeFile', ctypes.c_wchar * 260)]

    k32 = ctypes.WinDLL('kernel32', use_last_error=True)
    k32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    snap = k32.CreateToolhelp32Snapshot(2, 0)  # TH32CS_SNAPPROCESS
    out = {}
    e = Entry()
    e.dwSize = ctypes.sizeof(Entry)
    ok = k32.Process32FirstW(snap, ctypes.byref(e))
    while ok:
        out[e.th32ProcessID] = (e.th32ParentProcessID, e.szExeFile)
        ok = k32.Process32NextW(snap, ctypes.byref(e))
    k32.CloseHandle(snap)
    return out


def started(pid):
    """When a process started (a FILETIME count), or None."""
    import ctypes
    from ctypes import wintypes
    k32 = ctypes.WinDLL('kernel32', use_last_error=True)
    k32.OpenProcess.restype = ctypes.c_void_p
    h = k32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not h:
        return None
    times = [wintypes.FILETIME() for _ in range(4)]
    ok = k32.GetProcessTimes(ctypes.c_void_p(h), *[ctypes.byref(t) for t in times])
    k32.CloseHandle(ctypes.c_void_p(h))
    return (times[0].dwHighDateTime << 32 | times[0].dwLowDateTime) if ok else None


def family(pid, known=None):
    """{pid: (parent, exe, start time)} of the processes `pid` started, and
    those started by them, plus `known` ones (seen before) that are still the
    same process.
    A child must have started after its parent: a parent's PID may since have
    been given to another process."""
    procs = processes()
    out = {}
    todo = [(pid, started(pid))]
    while todo:
        parent, since = todo.pop()
        if since is None:
            continue
        for p, (pp, exe) in procs.items():
            if pp == parent and p not in out and p != pid:
                t = started(p)
                if t is not None and t >= since:
                    out[p] = (pp, exe, t)
                    todo.append((p, t))
    # A child whose parent is gone no longer shows as its child: the same PID,
    # parent, executable and start time as before is the same process.
    for p, v in (known or {}).items():
        if procs.get(p) == v[:2] and started(p) == v[2]:
            out[p] = v
    return out


def kill(pid):
    """End one process of ours, by PID."""
    if WINDOWS:
        import ctypes
        k32 = ctypes.WinDLL('kernel32', use_last_error=True)
        k32.OpenProcess.restype = ctypes.c_void_p
        h = k32.OpenProcess(0x0001, False, pid)  # PROCESS_TERMINATE
        if h:
            k32.TerminateProcess(ctypes.c_void_p(h), 1)
            k32.CloseHandle(ctypes.c_void_p(h))
    else:
        try:
            os.killpg(pid, 9)  # Chrome was started as a process group of its own
        except OSError:
            pass


class Chrome:
    """Chrome on its own profile showing `url`; connect() opens DevTools to the page."""

    def __init__(self, exe, work, url, env, headless=True, extra=()):
        self.work, self.url = work, url
        self.page = self.browser = None
        self.family = {}
        # A profile of its own each time (an earlier run's Chrome may still be going).
        self.profile = tempfile.mkdtemp(prefix='profile-', dir=work)
        with open(os.path.join(work, 'chrome.log'), 'a', encoding='utf-8') as log:
            self.proc = subprocess.Popen([exe, *chrome_args(exe, self.profile, url, headless, extra)], env=env, cwd=work,
                                         stdout=log, stderr=subprocess.STDOUT, start_new_session=not WINDOWS)

    def connect(self):
        port_file = os.path.join(self.profile, 'DevToolsActivePort')
        port = None
        for _ in range(300):
            try:
                with open(port_file, encoding='utf-8') as fh:
                    port = int(fh.read().split()[0])
                break
            except (ValueError, IndexError, OSError):
                time.sleep(0.1)
        if not port:
            raise RuntimeError('Chrome did not open a DevTools port')
        target = None
        for _ in range(100):
            with urllib.request.urlopen(f'http://127.0.0.1:{port}/json/list', timeout=5) as r:
                target = next((t for t in json.load(r) if t.get('type') == 'page' and t.get('url', '').startswith(self.url)), None)
            if target:
                break
            time.sleep(0.1)
        if not target:
            raise RuntimeError('the page did not open')
        with urllib.request.urlopen(f'http://127.0.0.1:{port}/json/version', timeout=5) as r:
            self.browser = DevTools(json.load(r)['webSocketDebuggerUrl'])
        self.page = DevTools(target['webSocketDebuggerUrl'])
        # An off-screen or headless window never gets the focus: emulate it.
        self.page.call('Emulation.setFocusEmulationEnabled', {'enabled': True})

    def grant(self, origin, permissions):
        """WebXR's permissions up front, so Chrome never prompts."""
        self.browser.call('Browser.grantPermissions', {'permissions': permissions, 'origin': origin})

    def wait_for(self, expression, timeout=20):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.page.evaluate(expression):
                return True
            time.sleep(0.05)
        return False

    def note_processes(self):
        """Remember Chrome's processes (its XR process among them), to end any
        that outlive the browser."""
        if WINDOWS and self.proc.poll() is None:
            self.family.update(family(self.proc.pid))

    def close(self):
        """End Chrome: its processes by PID, children first (the XR process
        holds the browser up). They take some 15 s to go whether Chrome is
        asked to close or ended (its GPU and XR processes): a thread sees to
        it meanwhile (wait_closed() waits for all)."""
        self.note_processes()
        for c in (self.page, self.browser):
            if c:
                c.close()
        if WINDOWS:
            for pid in family(self.proc.pid, self.family):
                kill(pid)
        if WINDOWS:
            if self.proc.poll() is None:
                # Through our own handle: Chrome's browser process refuses others
                # PROCESS_TERMINATE.
                self.proc.kill()
        elif self.proc.poll() is None:
            # Its whole process group (its own: start_new_session), so no GPU
            # or XR process outlives the browser. Only while the browser is
            # there: once it is gone its PID may name another group.
            kill(self.proc.pid)
        t = threading.Thread(target=self._reap, daemon=True)
        t.start()
        CLOSING.append(t)

    def _reap(self):
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            left = family(-1, self.family) if WINDOWS else {}
            if not left and self.proc.poll() is not None:
                return
            for pid in left:
                kill(pid)
            time.sleep(0.5)
        LEFT.append(self.proc.pid)


CLOSING = []
LEFT = []


def wait_closed():
    """Wait for every Chrome closed so far to be gone (then end the runner's
    compositor); the PIDs of browsers some process of which is still there
    (ended but still exiting: a GPU under load can hold a process's exit for
    minutes)."""
    for t in CLOSING:
        t.join()
    for c in COMPOSITOR:
        c.close()
    COMPOSITOR.clear()
    return LEFT
