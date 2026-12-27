#!/usr/bin/env python3
"""The launchers and runners themselves, without a headset: xrmimic-test.py's
--wine mode with a fake Wine (Linux), xrmimic-chrome.sh with a fake Chrome (Linux), xrmimic-run.ps1 (Windows).

    python tests/runner_test.py
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUNNER = os.path.join(ROOT, 'tools', 'test', 'xrmimic-test.py')

# Stands in for Wine: reads its paths as a Windows app would, then writes the
# report, or (HANG) leaves a process of its own session behind and waits.
FAKE_WINE = r'''
import json, os, subprocess, sys, time
host = lambda p: p.removeprefix('Z:').replace('\\', '/')
if sys.argv[1] == 'HANG':
    child = subprocess.Popen(['sleep', '60'], start_new_session=True)
    open(sys.argv[2], 'w').write(str(child.pid))
    time.sleep(60)
env = {k: v for k, v in os.environ.items() if k.startswith('XRMIMIC_') or k == 'XR_RUNTIME_JSON'}
lib = json.load(open(host(env['XR_RUNTIME_JSON'])))['runtime']['library_path']
ok = all(v.startswith('Z:\\') for k, v in env.items() if k not in ('XRMIMIC_HIDDEN', 'XRMIMIC_SCRIPT_EXIT'))
ok = ok and lib.startswith('Z:\\') and os.path.isfile(host(lib)) and os.path.isfile(host(env['XRMIMIC_SCRIPT']))
json.dump({'passed': ok, 'checks': 1, 'log': [json.dumps(env), lib]}, open(host(env['XRMIMIC_SCRIPT_REPORT']), 'w'))
'''


class Folder(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix='xrmimic-runner-')
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def file(self, name, text=''):
        path = os.path.join(self.dir, name)
        with open(path, 'w', encoding='utf-8') as fh:
            fh.write(text)
        return path


@unittest.skipIf(sys.platform == 'win32', 'Linux only')
class Wine(Folder):
    def run_wine(self, timeout, *args):
        self.file('xrmimic_runtime.dll')
        script, wine = self.file('t.rhai'), self.file('wine.py', FAKE_WINE)
        return subprocess.run([sys.executable, RUNNER, 'app', script, '--wine', '--timeout', str(timeout), '--',
                               sys.executable, wine, *args],
                              env=dict(os.environ, XRMIMIC_BIN=self.dir), capture_output=True, text=True, timeout=30)

    def test_paths_are_wine_paths(self):
        p = self.run_wine(20, 'Game.exe')
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)

    def test_timeout_ends_every_process(self):
        pid_file = os.path.join(self.dir, 'pid')
        p = self.run_wine(5, 'HANG', pid_file)  # time enough to write the file
        self.assertEqual(p.returncode, 2, p.stdout + p.stderr)
        with open(pid_file, encoding='utf-8') as fh:
            status = f'/proc/{fh.read()}/stat'
        for _ in range(100):
            try:
                with open(status, encoding='utf-8') as fh:
                    if fh.read().rsplit(')', 1)[1].split()[0] == 'Z':
                        return  # ended, and nobody has reaped it
            except OSError:
                return  # gone
            time.sleep(0.02)
        self.fail('the detached process is still running')


@unittest.skipIf(sys.platform == 'win32', 'Linux only')
class ChromeSh(Folder):
    """xrmimic-chrome.sh with a stand-in for Chrome that prints its switches."""

    def chrome_sh(self, **env):
        os.makedirs(os.path.join(self.dir, 'target', 'release'), exist_ok=True)
        self.file('target/release/libxrmimic_runtime.so')
        shutil.copy(os.path.join(ROOT, 'xrmimic-chrome.sh'), self.dir)
        chrome = self.file('chrome', '#!/bin/sh\necho "args: $*"\n')
        os.chmod(chrome, 0o755)
        return subprocess.run(['sh', os.path.join(self.dir, 'xrmimic-chrome.sh'), 'http://localhost:1/'], capture_output=True,
                              text=True, timeout=30, env=dict(os.environ, HOME=self.dir, XDG_DATA_HOME=self.dir, CHROME=chrome, **env))

    def test_switches(self):
        p = self.chrome_sh()
        self.assertIn('args: ', p.stdout, p.stderr)
        self.assertNotIn('--remote-debugging-port', p.stdout)
        p = self.chrome_sh(XRMIMIC_DEBUG_PORT='9333', XRMIMIC_NO_SANDBOX='1')
        self.assertIn('--remote-debugging-port=9333', p.stdout)
        self.assertIn('--no-sandbox', p.stdout)

    def test_a_helper_of_the_users_is_no_sandbox(self):
        # Setuid, but not root's (Chrome unpacked by hand), and no user namespaces.
        if os.geteuid() == 0:
            self.skipTest('needs a user other than root')
        os.chmod(self.file('chrome-sandbox'), 0o4755)
        os.chmod(self.file('unshare', '#!/bin/sh\nexit 1\n'), 0o755)
        p = self.chrome_sh(PATH=f'{self.dir}:{os.environ["PATH"]}')
        self.assertIn('--no-sandbox', p.stdout, p.stderr)

    @unittest.skipUnless(shutil.which('pgrep'), 'no pgrep')
    def test_leaves_a_running_chrome_its_runtime(self):
        self.chrome_sh()
        kept = os.listdir(os.path.join(self.dir, 'xrmimic', 'runtime'))
        flag = f'--user-data-dir={self.dir}/xrmimic/chrome-profile'
        running = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)', flag])
        self.addCleanup(running.wait)
        self.addCleanup(running.kill)
        p = self.chrome_sh()
        self.assertEqual(p.returncode, 1, p.stdout)
        self.assertEqual(os.listdir(os.path.join(self.dir, 'xrmimic', 'runtime')), kept)


@unittest.skipUnless(sys.platform == 'win32', 'Windows PowerShell')
class RunPs1(Folder):
    """xrmimic-run.ps1 in Windows PowerShell 5.1, beside a stand-in for the DLL."""

    def run_ps1(self, args):
        shutil.copy(os.path.join(ROOT, 'xrmimic-run.ps1'), self.dir)
        self.file('xrmimic_runtime.dll')
        # The variables afterwards: as they were before.
        command = f"& '{self.dir}\\xrmimic-run.ps1' {args}; \"code $LASTEXITCODE, json [$env:XR_RUNTIME_JSON]\""
        env = {k: v for k, v in os.environ.items() if k != 'XR_RUNTIME_JSON' and not k.startswith('XRMIMIC_')}
        return subprocess.run(['powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command', command],
                              env=env, capture_output=True, text=True, timeout=60)

    def test_no_arguments(self):
        p = self.run_ps1("-Device index 'C:\\Windows\\System32\\hostname.exe'")
        self.assertIn(os.environ['COMPUTERNAME'].lower(), p.stdout.lower(), p.stderr)
        self.assertIn('code 0, json []', p.stdout, p.stderr)

    def test_arguments_arrive_whole(self):
        out = os.path.join(self.dir, 'argv.json')
        echo = self.file('echo args.py', f'import json, sys\njson.dump(sys.argv[1:], open({out!r}, "w"))\n')
        self.run_ps1(f"'{sys.executable}' '{echo}' plain 'two words' 'C:\\my logs\\' 'say \"hi\"' ''")
        with open(out, encoding='utf-8') as fh:
            self.assertEqual(json.load(fh), ['plain', 'two words', 'C:\\my logs\\', 'say "hi"', ''])


if __name__ == '__main__':
    unittest.main()
