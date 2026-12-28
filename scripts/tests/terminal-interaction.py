#!/usr/bin/env python3
"""Exercise both sides of a real Linux PTY, an owned Host/Session, and a loopback Provider."""
from __future__ import annotations
import fcntl
import http.server
import importlib.util
import json
import os
from pathlib import Path
import pty
import re
import unicodedata
import select
import struct
import subprocess
import tempfile
import termios
import threading
import time
from urllib.parse import quote

spec = importlib.util.spec_from_file_location('terminal_support', Path(__file__).with_name('support.py'))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)

CLI_PROMPT = '» '.encode()


class Provider(h.MockProviderHandler):
    def do_POST(self):
        state = self.provider_state
        body = json.loads(self.rfile.read(int(self.headers['content-length'])))
        if self.respond_to_title(body):
            return
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.send_header('connection', 'close')
        self.end_headers()
        state.requests.append(body)
        last = next((h.message_text(m['content']) for m in reversed(body['messages']) if m['role'] == 'user'), '')
        try:
            if 'HOLDSTREAM' in last and not state.release.is_set():
                self._send_payload({'choices': [{'index': 0, 'delta': {'content': 'live-marker'}, 'finish_reason': None}]})
                state.release.wait(12)
            elif 'EDIT_EXTERNAL' in last and body['messages'][-1]['role'] != 'tool':
                self._send_tool_calls([('approval-test', 'edit', {'path': str(state.external), 'edits': [{'oldText':'old-line','newText':'new-line'}]})]); return
            self._send_text('terminal-ok')
        except (BrokenPipeError, ConnectionResetError):
            # The HOLDSTREAM request is deliberately cancelled by the real client.
            pass


def visible_cells(data, width=96, height=28):
    # ratatui sends changed cells, not whole lines; looking for substrings in the raw stream
    # misses a label when one unchanged space divides it into two cursor writes.
    grid=[[' '] * width for _ in range(height)]; x=y=0
    for token in re.findall(r'\x1b\[[0-?]*[ -/]*[@-~]|[^\x1b]',data.decode('utf-8','replace')):
        if token.startswith('\x1b['):
            args=token[2:-1]; op=token[-1]
            if args.startswith('?'): continue
            ns=[int(v or '0') for v in args.split(';')] if all(ch in '0123456789;' for ch in args) else [0]
            n=ns[0] or 1
            if op in ('H','f'): y=n-1;x=(ns[1] or 1)-1 if len(ns)>1 else 0
            elif op=='G':x=n-1
            elif op=='A':y=max(0,y-n)
            elif op=='B':y=min(height-1,y+n)
            elif op=='J' and ns[0]==2:grid=[[' '] * width for _ in range(height)]
            elif op=='J' and ns[0]==0 and 0<=y<height:
                grid[y][x:]=[' '] * max(0,width-x)
                for iy in range(y+1,height):grid[iy]=[' ']*width
            continue
        if token=='\r':x=0;continue
        if token=='\n':y+=1;continue
        if ord(token)<32 or not 0<=y<height or not 0<=x<width:continue
        cells=2 if unicodedata.east_asian_width(token) in ('W','F') else 1
        grid[y][x]=token
        if cells==2 and x+1<width:grid[y][x+1]=''
        x+=cells
    return '\n'.join(''.join(line) for line in grid)


class Pty:
    def __init__(self, args, env, cwd):
        self.master, self.slave = pty.openpty()
        self.flags = termios.tcgetattr(self.slave)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', 28, 96, 0, 0))
        self.p = subprocess.Popen(args, stdin=self.slave, stdout=self.slave, stderr=self.slave, cwd=cwd, env=env, start_new_session=True)
        self.data = bytearray()
        self.fullscreen = Path(args[0]).name == 'achbit-tui'
    def send(self, data): os.write(self.master, data if isinstance(data,bytes) else data.encode())
    def pump(self):
        if select.select([self.master], [], [], .025)[0]: self.data.extend(os.read(self.master, 65536))
    def seen(self, marker, start=0):
        def read():
            self.pump()
            if self.fullscreen and not marker.startswith(b'\x1b'):
                return len(self.data)>start and marker.decode() in visible_cells(self.data)
            return marker in self.data[start:]
        try:h.wait_until(read, 12, f'terminal did not show {marker!r}')
        except AssertionError:
            if self.fullscreen:print(visible_cells(self.data),flush=True)
            raise
    def close(self):
        try:
            if self.p.poll() is None: self.p.terminate()
            self.p.wait(5)
        finally: os.close(self.master); os.close(self.slave)


def sessions(host):
    catalog = h.api_json(host.base_url, '/api/conversation/catalog', token=host.token)
    return {s['id'] for s in catalog['sessions']}


def check_minimal_project(host, view, workspace):
    h.require(view.get('mode') == 'minimal', 'new Session did not start in minimal mode')
    h.require(view['permissionOverrides'].get('agent.permissions.shellAccess') != 'full', 'mode elevated shell permission')
    api = f"/api/conversation/sessions/{quote(view['sessionId'], safe='')}/resources"
    roots = h.api_json(host.base_url, api + '/roots', token=host.token)
    categories = {entry['resource']['workspaceId']: entry['category'] for entry in roots if 'workspaceId' in entry['resource']}
    bound = [b['workspaceId'] for b in view['workspaceBindings']]
    h.require(sorted(categories[b] for b in bound) == ['project', 'session'], f'unexpected bound root set: {bound}, {categories}')
    bindings = [b for b in bound if categories[b] == 'project']
    h.require(len(bindings) == 1, f'expected one explicit project root: {bindings}')

    def root_path(binding):
        value = h.api_json(host.base_url, api + '/read', token=host.token, method='POST',
                           body={'workspaceId': binding, 'logicalPath': '', 'format': 'path'})
        h.require(value['kind'] == 'directory', f'not a directory: {value}')
        return Path(value['path'])

    h.require(root_path(bindings[0]) == workspace.resolve(), '-C . did not bind the caller’s cwd')
    managed = root_path(next(b for b in bound if categories[b] == 'session'))
    h.require(managed.is_relative_to(host.config_root.resolve()), 'managed root is outside the test-owned Host')
    return managed


def check_local_commands(term, state, host, target):
    """Errors must consume the submitted command without swallowing the next line."""
    requests = len(state.requests)
    delete = f'/delete {target}'.encode()
    for command in (b'/cancel-plan', b'/attach', b'/detach', b'/resume bad-selector', b'/show',
                    delete, b'n', b'/status', delete, b'y', b'/status'):
        mark = len(term.data)
        term.send(command + b'\r')

        def committed():
            term.pump()
            return re.search(re.escape(CLI_PROMPT) + rb'([^\r\n\x1b]*)\r*\n', term.data[mark:])

        line = h.wait_until(committed, 8, f'No submitted line for {command!r}')
        h.require(line.group(1) == command, f'Expected {command!r}, got {line.group(1)!r}')
        term.seen(CLI_PROMPT, mark + line.end())
        if command in (b'n', b'y'):
            h.require((target in sessions(host)) == (command == b'n'), 'Wrong delete confirmation result')
    h.require(len(state.requests) == requests, 'A local command reached the Provider')


def exercise(hst, state, workspace, tui, env):
    args = ['achbit-tui' if tui else 'achbit', '--minimal', '-C', '.', '--no-auto-start-kernel']
    if tui: args += ['--language','en-US']
    before = sessions(hst)
    if not tui:
        target = json.loads(subprocess.check_output(
            ['achbit', '--no-auto-start-kernel', 'new', '--json'], cwd=workspace, env=env))['sessionId']
    term = Pty(args, env, workspace)
    state.release.clear()
    try:
        term.seen(b'\x1b[?2004h'); term.seen(b'Ready' if tui else CLI_PROMPT)
        if tui: h.require(sessions(hst)==before, 'Opening a TUI draft created a Session')
        else: check_local_commands(term, state, hst, target)
        term.send('xy'); term.send(b'\x1b[D'); term.send('中'); term.send(b'\r')
        sid = h.wait_until(lambda: next(iter(sessions(hst)-before),None),12,'no fresh session')
        def p(): return h.projection(hst,sid)
        def users(): return [m for m in p()['messages'] if m['role']=='user']
        def settled(n):
            def check():
                term.pump(); v=p(); return v if (v.get('run') or {}).get('status')=='completed' and sum(m['role']=='user' for m in v['messages'])==n else None
            return h.wait_until(check,15,f'run {n} did not settle')
        v=settled(1); managed = check_minimal_project(hst, v, workspace)
        (managed / 'unique-managed-only.txt').write_text('not part of the chosen project')
        h.require(users()[0]['content']=='x中y',repr(users()))
        term.send(b'\x1b[A'); term.send('!'); term.send(b'\r'); settled(2);h.require(users()[-1]['content']=='x中y!', 'history not restored')
        mark = len(term.data); term.send('inspect @unique'); term.seen(b'unique-terminal.txt', mark)
        choices = visible_cells(term.data) if tui else bytes(term.data[mark:]).decode(errors='replace')
        h.require('unique-managed-only.txt' not in choices, '@ picker included an implicit Session work directory')
        term.send(b'\t'); term.send('now');term.send(b'\r');settled(3)
        msg=users()[-1];h.require(len(msg['filesystemReferences'])==1 and msg['filesystemReferences'][0]['logicalPath']=='unique-terminal.txt' and msg['content'].endswith(' now'),repr(msg))
        mark=len(term.data);term.send('EDIT_EXTERNAL\r');h.wait_until(lambda:p().get('pendingApproval'),12,'missing human approval');term.send(b'\x1bOQ');term.seen(b'Proposed replacements',mark);term.seen(b'old-line',mark);term.send(b'\r');term.send(b'\x1b[B');term.send(b'\r');settled(4);h.require(state.external.read_text()=='new-line','wrong approval target or incorrect selected action')
        term.send('HOLDSTREAM\r');term.seen(b'live-marker');term.send('kept');term.send(b'\x03');h.wait_until(lambda:(p().get('run') or {}).get('status')=='cancelled',12,'run did not cancel');state.release.set();h.require(term.p.poll() is None,'first Ctrl+C exited client');term.send('!\r');settled(6);h.require(users()[-1]['content']=='kept!','cancel lost or submitted draft')
        mark=len(term.data);term.send(b'\x03');term.seen(b'Ctrl+C',mark);term.send(b'\x03')
        def exited():
            term.pump(); return term.p.poll() is not None
        h.wait_until(exited,8,'double Ctrl+C did not exit normally');h.require(term.p.returncode==0,'double Ctrl+C did not exit normally');h.require(termios.tcgetattr(term.slave)==term.flags,'PTY flags not restored')
        h.require((b'\x1b[?1049h' in term.data)==tui,'incorrect main vs alternate-screen routing')
    except BaseException:
        print('last terminal output:', bytes(term.data[-2600:]).decode(errors='replace'),flush=True);raise
    finally:state.release.set();term.close()
    print('[PASS]', 'TUI' if tui else 'CLI', 'PTY: minimal, middle edit, recall, scoped file, human approval, cancel, draft, terminal restore',flush=True)


def path_checks(root):
    home = root / 'home 空格'
    home.mkdir()
    rc = home / '.bashrc'
    prior = 'export LOCAL_TEST=1\n'
    rc.write_text(prior)
    commands = home / '.local/share/achbit/commands'
    env = dict(os.environ, HOME=str(home), SHELL='/bin/bash', ZDOTDIR=str(home), LC_ALL='C.UTF-8')

    def run(*args, check=True):
        return subprocess.run([h.CLI_BINARY, 'path', *args], env=env, check=check, capture_output=True, text=True)

    def new_shell(script):
        return subprocess.run(['bash', '--noprofile', '-ic', script], env=env, stdin=subprocess.DEVNULL,
                              check=True, capture_output=True, text=True).stdout

    def has_status(output, registered, current):
        lines = output.splitlines()
        return (f'registered in profile: {str(registered).lower()}' in lines and
                f'on current PATH: {str(current).lower()}' in lines)

    h.require(has_status(run('status').stdout, False, False) and rc.read_text() == prior and not commands.exists(),
              'initial status must be read-only')
    commands.mkdir(parents=True)
    other = commands / 'achbit-cli'
    other.write_text('unrelated launcher')
    h.require(run('install', check=False).returncode != 0 and other.read_text() == 'unrelated launcher'
              and list(commands.iterdir()) == [other] and rc.read_text() == prior, 'overwrote a conflicting launcher')
    other.unlink()
    run('install')
    text = rc.read_text()
    run('install')
    h.require(rc.read_text() == text and has_status(run('status').stdout, True, False),
              'registration must be idempotent and visible before restarting the shell')
    result = new_shell('set -e; command -v achbit; command -v achbit-cli; command -v achbit-tui; '
                       'achbit --help; achbit-tui --help; achbit path status')
    h.require(all(str(commands / name) in result.splitlines() for name in ('achbit', 'achbit-cli', 'achbit-tui'))
              and '--minimal' in result and has_status(result, True, True), 'new shell did not resolve the registered commands')
    customized = text.rstrip('\n') + ' (user edited)\n'
    rc.write_text(customized)
    h.require(run('remove', check=False).returncode != 0 and rc.read_text() == customized, 'removed a user-edited entry')
    rc.write_text(text)
    run('install', '--shell', 'zsh')
    run('remove'); run('remove')
    h.require(rc.read_text() == prior and has_status(run('status').stdout, False, False) and
              str(commands / 'achbit') not in new_shell('command -v achbit || :').splitlines(),
              'removal changed the original profile or left a registration in a new bash')
    h.require(has_status(run('status', '--shell', 'zsh').stdout, True, False) and other.is_file(),
              'removing the bash registration broke another shell')
    run('remove', '--shell', 'zsh')
    run('install')
    print('[PASS] isolated HOME: saved vs active PATH, three names, conflict preservation, idempotence and scoped removal', flush=True)
    return {'HOME': str(home), 'SHELL': '/bin/bash', 'PATH': new_shell('printf %s "$PATH"')}


def main():
    with tempfile.TemporaryDirectory(prefix='achbit-terminal-') as tmp:
        root=Path(tmp);registered = path_checks(root);ws=root/'project 中文';ws.mkdir();(ws/'unique-terminal.txt').write_text('source')
        state=h.ProviderState(ws);state.external=root/'approval-target.txt';state.release=threading.Event();daemon=h.OwnedDaemon(root/'host')
        with http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider) as provider:
            provider.provider_state=state;threading.Thread(target=provider.serve_forever,daemon=True).start()
            try:
                h.write_configuration(daemon.config_root,f'http://127.0.0.1:{provider.server_port}/v1',{'workbench.language':'en-US','agent.permissions.approvalReviewer':'user'});daemon.start()
                env = {**h.shell_environment(daemon), **registered, 'TERM': 'xterm-256color', 'LC_ALL': 'C.UTF-8',
                       'ACHBIT_API_URL': daemon.base_url, 'ACHBIT_USER_ROOT': str(daemon.config_root)}
                for tui in (False,True):state.external.write_text('old-line');exercise(daemon,state,ws,tui,env)
                before = sessions(daemon)
                result = subprocess.run(['achbit', '--minimal', 'ask', 'one shot', '-C', '.', '--plain', '--no-auto-start-kernel'],
                                        cwd=ws, env=env, capture_output=True, text=True, timeout=20)
                h.require(result.returncode == 0 and result.stdout.strip() == 'terminal-ok' and '\x1b' not in result.stdout, repr(result))
                created = sessions(daemon) - before
                h.require(len(created) == 1, 'one-shot command must create just one Session')
                check_minimal_project(daemon, h.projection(daemon, created.pop()), ws)
                print('[PASS] registered achbit --minimal ask -C . --plain: caller project, session mode, clean stdout', flush=True)
            finally:state.release.set();daemon.close();provider.shutdown()

if __name__=='__main__':main()
