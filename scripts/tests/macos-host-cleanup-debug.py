#!/usr/bin/env python3
"""Exercise real foreground Host exit and POSIX scratch cleanup failure in a private macOS Debug run."""
import argparse
from contextlib import closing
import errno
import http.server
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import sys
import threading
import traceback


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True, type=Path)
    parser.add_argument('--work-root', required=True, type=Path)
    args = parser.parse_args()
    if sys.platform != 'darwin' or os.geteuid()==0 or not __debug__:
        parser.error('Run with ordinary user permissions on macOS, without Python -O.')
    package, root = args.artifact.resolve(), args.work_root.resolve()
    root.mkdir()
    state, workspace = root / 'state', root / 'workspace'
    workspace.mkdir()
    contents = package / 'Achbit-Debug.app/Contents'
    binaries, runtime = contents / 'MacOS', contents / 'Resources'
    build = json.loads((runtime / 'BUILDINFO.json').read_text())
    assert build['buildKind']=='debug' and build['debugControl']
    for key in list(os.environ):
        if key.startswith('ACHBIT_') or key.lower() in ('http_proxy','https_proxy','all_proxy'):
            del os.environ[key]
    os.environ.update(ACHBIT_E2E_CLI=str(binaries/'achbit-cli'), ACHBIT_E2E_DAEMON=str(binaries/'achbit-kernel'),
                      ACHBIT_E2E_TUI=str(binaries/'achbit-tui'), ACHBIT_RUNTIME_DIR=str(runtime), NO_PROXY='127.0.0.1,localhost',
                      ACHBIT_E2E_SESSION_BRIDGE=str(runtime/'session-core/dist/debug/sessionServiceBridge.js'),
                      PATH=str(runtime/'node/bin')+os.pathsep+os.environ['PATH'])
    import support as f
    temp_root = state / 'tmp'
    name = 'owned-blocked-dir'
    command_program = """set -eu
expected=EXPECTED_TEMP
[ "$(cd "$TMPDIR/.." && pwd -P)" = "$expected" ]
case "${TMPDIR##*/}" in achbit-agent-shell-com.achbit.process-scope.*) ;; *) exit 86;; esac
printf '%s\\n' "$TMPDIR" > "$1"
mkdir "$TMPDIR/BLOCK"
printf 'fixture-owned child\\n' > "$TMPDIR/BLOCK/file"
chmod 000 "$TMPDIR/BLOCK"
printf 'stdout-fixture-%s\\n' "$2"
printf 'stderr-fixture-%s\\n' "$2" >&2
exit "$2"
""".replace('EXPECTED_TEMP', shlex.quote(str(temp_root))).replace('BLOCK', name)
    (workspace/'exit-fixture.sh').write_text(command_program)
    server_state = f.ProviderState(workspace)
    wires = {}
    def recover_scratch(code):
        marker = workspace / f'scratch-{code}'
        if not marker.is_file():
            return None
        scratch = Path(marker.read_text().strip())
        assert scratch.is_absolute() and scratch.resolve()==scratch and scratch.parent==temp_root
        assert re.fullmatch(r'achbit-agent-shell-com\.achbit\.process-scope\.\d+\.\d+\.\d+', scratch.name)
        if scratch.exists():
            held = scratch / name
            if held.exists():
                assert not held.is_symlink()
                held.chmod(0o700)
            shutil.rmtree(scratch)
        assert not scratch.exists()
        return str(scratch)

    class Provider(f.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                self.send_response(200)
                self.send_header('content-type','text/event-stream')
                self.send_header('connection','close')
                self.end_headers()
                replies = [m for m in body['messages'] if m['role']=='tool']
                code = self.server.code
                if not replies:
                    shell = next(t['function'] for t in body['tools'] if 'requestHostPermission' in t['function']['parameters'].get('properties',{})
                                 and 'command' in t['function']['parameters']['properties'])
                    self._send_tool_calls([(f'owned-{code}', shell['name'], {'command':f'bash exit-fixture.sh scratch-{code} {code}',
                             'requestHostPermission':'Verify an owned scratch failure in this disposable fixture.'})])
                else:
                    reply, = replies
                    assert reply['tool_call_id']==f'owned-{code}' and code not in wires
                    wires[code]=json.loads(reply['content'])
                    self._send_text('Fixture result received.')
            except BaseException as error:
                server_state.record_failure(error)
                traceback.print_exc()
                self.close_connection=True

    daemon=f.OwnedDaemon(state)
    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider)
    server.provider_state=server_state
    thread=threading.Thread(target=server.serve_forever,daemon=True)
    thread.start()
    results=[]
    try:
        f.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {
            'agent.minimalMode':False,'gui.autoUpdate':False,'agent.permissions.shell':'ask','agent.permissions.shellAccess':'workspace'})
        daemon.start()
        for code in (0,7):
            server.code=code
            sid=f.create_session(daemon,workspace)['sessionId']
            f.cli(daemon,sid,'Run the private fixture once and report the result.',expected=5)
            pending=f.projection(daemon,sid)['pendingApproval']
            assert pending['preview']['authorizationScope']=='runHostShell'
            f.cli(daemon,sid,'/reply allow-host-run',run_timeout_seconds=24)
            server_state.assert_healthy()
            projection=f.projection(daemon,sid)
            assert projection['run']['status']=='completed', projection.get('terminalError')
            runtime_state=state/'data/agent-runtime'
            with closing(f.sqlite_read_only(runtime_state/'session.sqlite3')) as db:
                raw,=db.execute("SELECT payload_json FROM session_events WHERE session_id=? AND event_type='tool.completed'",(sid,)).fetchall()
                record=json.loads(raw[0])['record']
            with closing(f.sqlite_read_only(runtime_state/'tool-record.sqlite3')) as db:
                row,=db.execute("SELECT record_json FROM tool_records WHERE session_id=? AND call_id=?",(sid,record['callId'])).fetchone()
                assert json.loads(row)==record
            out=record['output']
            host=out['details']['host']
            primary='bash_exit_nonzero' if code else 'shell_cleanup_failed'
            wire=wires[code]
            assert record['outcome']=='failed' and record['error']['code']==primary, record.get('error')
            assert out['executionScope']=='host' and out['exitCode']==code and not out['timedOut']
            assert host['commandOutcome']=='exited' and host['tempCleanup']=='failed' and host['cleanupOsError']==errno.EACCES, host
            assert host['processReaped'] and host['outputArchived']
            assert wire['status']=='failed' and wire['executionScope']=='host' and wire['exitCode']==code
            assert wire['commandOutcome']=='exited' and wire['tempCleanup']=='failed' and wire['error']['code']==primary
            expected_secondary={'code':'shell_cleanup_failed'} if code else None
            assert host.get('secondaryError')==wire.get('secondaryError')==expected_secondary
            for stream in ('stdout','stderr'):
                expected=f'{stream}-fixture-{code}'
                assert expected in out[stream] and expected in wire[stream]
                assert expected in Path(out['fullOutput'][stream]['path']).read_text()
            held=Path((workspace/f'scratch-{code}').read_text().strip())/name
            assert held.parent.parent==temp_root and (held.stat().st_mode & 0o777)==0
            scratch=recover_scratch(code)
            results.append(dict(sessionId=sid,runId=record['runId'],callId=record['callId'],recordId=record['recordId'],
                                commandExit=code,commandOutcome='exited',kernelPrimary=primary,providerPrimary=wire['error']['code'],
                                secondary=expected_secondary,cleanupOsError=host['cleanupOsError'],tempCleanup='failed',
                                processReaped=True,outputArchived=True,providerOutputVerified=True,fixtureScratchRemoved=scratch))
        daemon.shutdown()
        report={'build':build,'cases':results,'ownedHostStopped':True}
        (root/'result.json').write_text(json.dumps(report,indent=2)+'\n')
        print(json.dumps(report))
    finally:
        try:
            if daemon.process and daemon.process.poll() is None:
                try: daemon.shutdown()
                finally: daemon.terminate_group()
            for code in (0,7): recover_scratch(code)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(3)
            daemon.log_file.close()


if __name__=='__main__':
    main()
