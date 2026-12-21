#!/usr/bin/env python3
"""Local-only MXC Debug proxy fixture. No arbitrary destinations, credentials or system edits."""
import argparse
import contextlib
import http.client
import http.server
import importlib.util
import os
from pathlib import Path
import queue
import subprocess
import threading
from types import SimpleNamespace

spec = importlib.util.spec_from_file_location('windows_shell', Path(__file__).with_name('windows-mxc-debug.py'))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
qa, check = fixture.qa, fixture.check


class Service(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.server.origin is None and self.path == '/proof':
            data = b'origin-confirmed'
        elif self.server.origin and self.path == 'http://fixture.invalid/check':
            conn = http.client.HTTPConnection('127.0.0.1', self.server.origin, timeout=4)
            try:
                conn.request('GET', '/proof')
                response = conn.getresponse()
                data = response.read(128)
                check(response.status == 200 and data == b'origin-confirmed', 'wrong origin')
            finally:
                conn.close()
        else:
            self.send_error(400)
            return
        self.server.seen.append(self.path)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(data)


@contextlib.contextmanager
def service(origin=None):
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Service) as server:
        server.origin = origin
        server.seen = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(2)


# The Store edition runs with a package identity. The fixture only accepts
# the one synthetic URL and always fetches the fixed local origin.
PACKAGED = r"""
$ErrorActionPreference='Stop'
Add-Type @"
using System.Runtime.InteropServices;
public static class Peer {
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode)]
  public static extern int GetCurrentPackageFamilyName(ref int len, System.Text.StringBuilder buf);
}
"@
$len=512
$name=[Text.StringBuilder]::new($len)
if ([Peer]::GetCurrentPackageFamilyName([ref]$len,$name) -ne 0) {throw 'Package identity required'}
$listener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$listener.Start()
try {
    [Console]::WriteLine("$name $($listener.LocalEndpoint.Port)")
    $timer=[Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 150) {
        if (!$listener.Pending()) {Start-Sleep -Milliseconds 30; continue}
        $socket=$listener.AcceptTcpClient()
        try {
            $socket.ReceiveTimeout=4000
            $stream=$socket.GetStream()
            $reader=[IO.StreamReader]::new($stream)
            $line=$reader.ReadLine()
            if ($line -cne 'GET http://fixture.invalid/check HTTP/1.1') {throw 'unexpected proxy request'}
            while ($reader.ReadLine()) {}
            $handler=[Net.Http.HttpClientHandler]::new()
            $handler.UseProxy=$false
            $client=[Net.Http.HttpClient]::new($handler)
            $client.Timeout=[TimeSpan]::FromSeconds(4)
            try {
                $body=$client.GetStringAsync('http://127.0.0.1:ORIGIN/proof').GetAwaiter().GetResult()
            } finally {$client.Dispose()}
            $reply=[Text.Encoding]::ASCII.GetBytes("HTTP/1.0 200 OK`r`nConnection: close`r`n`r`n$body")
            $stream.Write($reply,0,$reply.Length)
            [Console]::WriteLine('http://fixture.invalid/check')
        } finally {$socket.Dispose()}
    }
} finally {$listener.Stop()}
"""


@contextlib.contextmanager
def packaged_proxy(origin):
    exe = Path(os.environ['LOCALAPPDATA']) / 'Microsoft/WindowsApps/pwsh.exe'
    with subprocess.Popen([exe, '-NoProfile', '-NoLogo', '-NonInteractive', '-Command',
                           PACKAGED.replace('ORIGIN', str(origin))],
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True) as proc:
        ready = queue.Queue(maxsize=1)
        proxy = SimpleNamespace(seen=[])

        def read_receipts():
            ready.put(proc.stdout.readline())
            for line in proc.stdout:
                proxy.seen.append(line.strip())

        reader = threading.Thread(target=read_receipts, daemon=True)
        reader.start()
        try:
            name, port = ready.get(timeout=15).split()
            check(name == 'Microsoft.PowerShell_8wekyb3d8bbwe', 'unexpected package identity')
            proxy.server_port = int(port)
            proxy.peer = name
            yield proxy
            check(proc.poll() is None, 'packaged proxy stopped')
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=8)
            reader.join(timeout=3)
            check(not reader.is_alive(), 'proxy output did not close')


def approve(ctl, step, preview):
    op = preview['operation']
    files = preview.get('fileAccess') or {}
    check(step[0] == 'approved' and op['toolName'] == 'powershell'
          and 'runNetwork' in preview['authorizationScopes']
          and not (files.get('read') or files.get('write') or op['arguments'].get('requestFileAccess')),
          'expected one network-only approval')


# Verify denial at the socket API as well as the listeners. An unrelated
# timeout, a redirect or a failure before entering PowerShell must not pass.
DENIED = r"""
$tcp=$null
try {
    $tcp=[Net.Sockets.TcpClient]::new()
    $tcp.Connect('127.0.0.1',PORT)
    throw 'unexpected connection'
} catch {
    if ($_.Exception.GetBaseException().SocketErrorCode -ne [Net.Sockets.SocketError]::AccessDenied) { throw }
} finally {if ($tcp) {$tcp.Dispose()}}
"""

APPROVED = r"""
$ErrorActionPreference='Stop'
if ($env:HTTP_PROXY -ne 'ENDPOINT' -or $env:HTTPS_PROXY -ne 'ENDPOINT' -or
    $env:ALL_PROXY -or $env:NO_PROXY -or $env:ACHBIT_DEBUG_MXC_PROXY -or $env:ACHBIT_DEBUG_MXC_PROXY_PEER) {exit 41}
"""

ONLINE = APPROVED + r"""
if ([Console]::IsInputRedirected -or [Console]::ReadLine() -cne 'allow-once') {exit 40}
$client=[Net.Http.HttpClient]::new()
$client.Timeout=[TimeSpan]::FromSeconds(6)
try {
    $body=$client.GetStringAsync('http://fixture.invalid/check').GetAwaiter().GetResult()
    if ($body -cne 'origin-confirmed') {exit 42}
} finally {$client.Dispose()}
""" + DENIED + "Write-Output 'proxy-forward-ok'"

# An unbound listener can time out instead of returning WSAEACCES. Require
# a successful control request to the same listener first.
MISMATCH = APPROVED + r"""
$tcp=[Net.Sockets.TcpClient]::new()
try {
    $tcp.ConnectAsync('127.0.0.1',([uri]$env:HTTP_PROXY).Port).WaitAsync([TimeSpan]::FromSeconds(3)).GetAwaiter().GetResult()
    throw 'unexpected peer connection'
} catch {
    $cause=$_.Exception.GetBaseException()
    if ($cause -isnot [TimeoutException] -and $cause.SocketErrorCode -notin 'AccessDenied','TimedOut') {throw}
} finally {$tcp.Dispose()}
""" + DENIED + "Write-Output 'peer-blocked'"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--work-root')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--invalid', action='store_true', help='Verify rejection before launch.')
    mode.add_argument('--packaged-peer', action='store_true', help='Use the Microsoft Store PowerShell proxy fixture.')
    mode.add_argument('--peer-mismatch', action='store_true', help='Require package identity on an unpackaged listener.')
    args = parser.parse_args()
    ctl = qa.Control(args)
    backend = 'windows-mxc'
    start_proxy = packaged_proxy if args.packaged_peer else service
    with service() as origin, start_proxy(origin.server_port) as proxy:
        ctl.env.pop('ACHBIT_DEBUG_MXC_PROXY_PEER', None)
        if args.packaged_peer:
            ctl.env['ACHBIT_DEBUG_MXC_PROXY_PEER'] = proxy.peer
        elif args.peer_mismatch:
            ctl.env['ACHBIT_DEBUG_MXC_PROXY_PEER'] = 'Microsoft.PowerShell_8wekyb3d8bbwe'
            conn = http.client.HTTPConnection('127.0.0.1', proxy.server_port, timeout=4)
            try:
                conn.request('GET', 'http://fixture.invalid/check')
                check(conn.getresponse().read(128) == b'origin-confirmed', 'proxy control failed')
            finally:
                conn.close()
            check(len(proxy.seen) == len(origin.seen) == 1, 'missing control request')
            proxy.seen.clear()
            origin.seen.clear()
        endpoint = f'http://127.0.0.1:{proxy.server_port}'
        # Conflicting ambient values must never supersede the explicit policy.
        conflict = f'http://127.0.0.1:{origin.server_port}'
        ctl.env.update(ACHBIT_DEBUG_WINDOWS_SANDBOX=backend,
                       ACHBIT_DEBUG_MXC_PROXY=endpoint + ('/path' if args.invalid else ''),
                       HTTP_PROXY=conflict, HTTPS_PROXY=conflict,
                       NO_PROXY='127.0.0.1,localhost,fixture.invalid', ALL_PROXY=conflict)
        offline = {'command': "$ErrorActionPreference='Stop'; "
                              "if ($env:HTTP_PROXY -or $env:HTTPS_PROXY -or $env:ALL_PROXY -or "
                              "$env:NO_PROXY -or $env:ACHBIT_DEBUG_MXC_PROXY -or $env:ACHBIT_DEBUG_MXC_PROXY_PEER) {exit 43}\n"
                              + DENIED.replace('PORT', str(proxy.server_port)) + "Write-Output offline"}
        script = MISMATCH if args.peer_mismatch else ONLINE
        online = {'command': script.replace('PORT', str(origin.server_port)).replace('ENDPOINT', endpoint),
                  'timeout': 15,
                  'requestNetworkPermission': 'One request to a local test proxy and its temporary origin.'}
        if not args.peer_mismatch:
            online['terminal'] = {'stdin': 'allow-once\n'}
        steps = [('offline', offline), ('approved', online), ('expired', offline)]
        try:
            _, _, events, approved = fixture.run_session(ctl, backend, 'powershell7', lambda *_: steps, approve)
            check(approved, 'network approval missing')
            for label, _, record, out in fixture.observations(steps, events):
                facts = out.get('details', {}).get('sandbox', {})
                text = out.get('stdout', '').strip()
                ctl.report['cases'].append({'case': label, 'exit': out.get('exitCode'), 'sandbox': facts})
                check(facts.get('selectedBackend') == backend and facts.get('networkGranted') == (label == 'approved'),
                      'backend or network approval mismatch')
                if args.invalid and label == 'approved':
                    check(facts.get('commandStarted') == 'no' and facts.get('operation') == 'mxcNetwork'
                          and not facts.get('actualBackend') and not text, 'malformed proxy was not rejected')
                else:
                    check(facts.get('actualBackend') == backend and facts.get('processReaped') and facts.get('outputArchived')
                          and facts.get('tempCleanup') == 'removed' and out.get('executionScope') == 'workspace'
                          and out.get('exitCode') == 0, ('execution failed', label, out.get('exitCode'), record.get('error')))
                    if label != 'approved':
                        check(text == 'offline', ('wrong response', label))
                    elif args.peer_mismatch:
                        check(text == 'peer-blocked', 'wrong peer accepted')
                    else:
                        check('proxy-forward-ok' in text and out['environment']['terminal'], 'wrong response')
                print('PASS', label, flush=True)
        finally:
            try:
                ctl.shutdown()
            finally:
                ctl.report.update(proxyRequests=proxy.seen, originRequests=origin.seen)
                qa.dump(ctl.evidence / 'mxc-proxy.json', ctl.report)
    blocked = args.invalid or args.peer_mismatch
    check(proxy.seen == ([] if blocked else ['http://fixture.invalid/check'])
          and origin.seen == ([] if blocked else ['/proof']), 'proxy/origin counts')


if __name__ == '__main__':
    main()
