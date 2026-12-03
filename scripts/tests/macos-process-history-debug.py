#!/usr/bin/env python3
"""Verify cold MCP preparation and legacy job delivery through an isolated macOS Debug Host."""
import argparse
from contextlib import closing
import http.server
import json
import os
from pathlib import Path
import shlex
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.parse


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True, type=Path)
    parser.add_argument('--work-root', required=True, type=Path)
    args = parser.parse_args()
    if sys.platform != 'darwin' or not __debug__:
        parser.error('Use native macOS and Python without -O.')
    package, root = args.artifact.resolve(), args.work_root.resolve()
    root.mkdir()
    workspace, state = root / 'workspace', root / 'state'
    workspace.mkdir()
    contents = package / 'Achbit-Debug.app/Contents'
    binaries, runtime = contents / 'MacOS', contents / 'Resources'
    build = json.loads((runtime / 'BUILDINFO.json').read_text())
    assert build['buildKind'] == 'debug' and build['debugControl']
    cli = binaries / 'achbit-cli'
    for key in list(os.environ):
        if key.startswith('ACHBIT_') or key.lower() in ('http_proxy', 'https_proxy', 'all_proxy'):
            del os.environ[key]
    os.environ.update(ACHBIT_E2E_CLI=str(cli), ACHBIT_E2E_DAEMON=str(binaries / 'achbit-kernel'),
                      ACHBIT_E2E_TUI=str(binaries / 'achbit-tui'), ACHBIT_RUNTIME_DIR=str(runtime),
                      ACHBIT_E2E_SESSION_BRIDGE=str(runtime / 'session-core/dist/debug/sessionServiceBridge.js'),
                      ACHBIT_USER_ROOT=str(state), ACHBIT_LLM_API_KEY='local-fixture-only', NO_PROXY='127.0.0.1,localhost')
    import support as f
    marker = root / 'mcp-started'
    ready = root / 'mcp-ready'
    slow = root / 'slow_mcp.py'
    fixture = f.ROOT / 'fixtures/skill-mcp-smoke/mcp/mcp-text-tools/server.py'
    slow.write_text("import os, runpy, time\nfrom pathlib import Path\n"
                    f"with Path({str(marker)!r}).open('a') as f: f.write(str(os.getpid())+' '+str(time.monotonic())+'\\n')\n"
                    f"time.sleep(16.5)\nPath({str(ready)!r}).write_text(str(time.monotonic()))\nrunpy.run_path({str(fixture)!r}, run_name='__main__')\n")
    observed = f.ProviderState(workspace)
    seen_jobs = []
    terminal_marker = 'macos-legacy-job-finished'

    class Provider(f.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body):
                    return
                ordinal, _, _ = observed.inspect(body)
                self.send_response(200)
                self.send_header('content-type', 'text/event-stream')
                self.send_header('connection', 'close')
                self.end_headers()
                if ordinal == 1:
                    tools = [tool['function'] for tool in body['tools']]
                    assert any('everse' in tool.get('description', '') for tool in tools), 'selected MCP tool missing'
                    process = next(tool for tool in tools
                                   if 'start' in tool['parameters'].get('properties', {}).get('action', {}).get('enum', [])
                                   and 'jobId' in tool['parameters']['properties'])
                    self._send_tool_calls([('owned-worker', process['name'], {'action':'start','tool':'bash',
                        'input':{'command':f'sleep 2; echo {terminal_marker}', 'timeout':10}})])
                    return
                jobs = [v['process'] for v in f.json_payloads(body) if isinstance(v.get('process'), dict)
                        and v['process'].get('status') == 'completed' and terminal_marker in v['process'].get('stdout', '')]
                if jobs:
                    seen_jobs.extend(jobs)
                    self._send_text('Observed the terminal job.')
                else:
                    assert ordinal < 4, 'job did not reach the Provider'
                    self._send_text('Waiting for the worker.')
            except BaseException as error:
                observed.record_failure(error)
                self.close_connection = True

    def debug(*words, params=None):
        argv = [str(cli), 'debug', *words, '--state-root', str(state)]
        if params is not None:
            argv += ['--params', json.dumps(params)]
        result = subprocess.run(argv, cwd=workspace, capture_output=True, text=True, timeout=100)
        if result.returncode:
            raise RuntimeError((words[:2], result.stderr[-1500:], result.stdout[-700:]))
        return json.loads(result.stdout)

    owned = False
    def launch():
        nonlocal owned
        receipt = debug('launch','--artifact',str(package),'--workspace',str(workspace),'--headless')
        assert receipt['ownsHost'] and Path(receipt['stateRoot']).resolve() == state
        owned = True
        connection = json.loads((state / 'data/agent-runtime/host-connection.json').read_text())
        assert connection['identity']['instanceId'] == receipt['instanceId']
        return connection

    def stop():
        nonlocal owned
        if owned:
            assert debug('stop')['cleanupComplete']
            owned = False

    def get(connection, path, value=None):
        return f.api_json(connection['identity']['address'], path, token=connection['shellToken'],
                          method='GET' if value is None else 'POST', body=value)

    server = http.server.ThreadingHTTPServer(('127.0.0.1',0), Provider)
    server.provider_state = observed
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        f.write_configuration(state, f'http://127.0.0.1:{server.server_port}/v1', {
            'agent.minimalMode':False, 'agent.permissions.shellAccess':'workspace', 'agent.permissions.shell':'allow',
            'gui.autoUpdate':False, 'mcp.autoLoad':True, 'mcp.servers':json.dumps([{
                'id':'slow-fixture','name':'Slow fixture','transport':'stdio','command':sys.executable,
                'args':shlex.quote(str(slow)), 'enabled':True}])})
        connection = launch()
        plugin, = [p for p in get(connection,'/api/conversation/plugins')['plugins'] if p['uri']=='plugin://slow-fixture@mcp']
        assert not marker.exists(), 'MCP launched before selection'
        submitted = debug('task','submit',params={'text':'Run one owned workspace fixture.', 'profileId':'e2e-main',
                          'pluginSelections':[{'selectionId':'selected:slow','uri':plugin['uri'],'label':plugin['displayName']}]})
        sid = submitted['sessionId']
        api = '/api/conversation/sessions/' + urllib.parse.quote(sid, safe='')
        def settled():
            observed.assert_healthy()
            view = get(connection,api+'/projection')
            status = (view.get('run') or {}).get('status')
            assert status not in ('cancelled','failed','indeterminate','releaseFailed'), (status,view.get('terminalError'))
            return view if status=='completed' else None
        current = f.wait_until(settled, 35, 'native managed process never completed')
        run = current['run']['runId']
        assert len(seen_jobs)==1
        job_id = seen_jobs[0]['jobId']
        pid_text, started = marker.read_text().split()
        cold_seconds = float(ready.read_text()) - float(started)
        assert 15 < cold_seconds < 30, cold_seconds
        def exited():
            try: os.kill(int(pid_text), 0)
            except ProcessLookupError: return True
            return False
        f.wait_until(exited, 5, 'original owner did not reap the MCP server')
        stop()

        database = state / 'data/agent-runtime/session.sqlite3'
        with closing(sqlite3.connect(database)) as db, db:
            rows = db.execute('SELECT sequence,event_type,payload_json FROM session_events WHERE session_id=? AND run_id=? ORDER BY sequence', (sid,run)).fetchall()
            parsed = [(n,kind,json.loads(raw)) for n,kind,raw in rows]
            startup, = [p['runtimeSnapshot'] for _,kind,p in parsed if kind=='run.started']
            released, = [p for _,kind,p in parsed if kind=='run.runtime.released']
            assert startup['kernelCatalogSnapshotRef']==released['kernelCatalogSnapshotRef']
            assert [p['outcome'] for _,kind,p in parsed if kind=='run.settled']==['completed']
            terminal, = [(n,p['job']) for n,kind,p in parsed if kind=='process.updated' and p['job']['jobId']==job_id and p['job']['status']=='completed']
            ack, = [(n,p) for n,kind,p in parsed if kind=='provider.turn.settled' and any(
                ref['jobId']==job_id and ref['revision']==terminal[1]['revision'] for ref in p.get('processResults',[]))]
            assert ack[1]['purpose']=='agent' and ack[1]['outcome']=='completed'
            for n,kind,p in parsed:
                if kind=='provider.turn.settled' and 'processResults' in p:
                    del p['processResults']
                    db.execute('UPDATE session_events SET payload_json=? WHERE session_id=? AND sequence=?',(json.dumps(p),sid,n))
        requests_before = len(observed.requests)
        connection = launch()
        archive = get(connection,api+'/projection')
        page = get(connection,api+'/read',{'view':'transcript','around':terminal[0]})['transcript']
        for activities in [archive['activities'], page['content']['activities']]:
            match, = [a for a in activities if a.get('tool',{}).get('process',{}).get('jobId')==job_id]
            assert match['tool']['process']['delivery']=='sent', match['tool']['process']
        assert len(marker.read_text().splitlines())==1 and len(observed.requests)==requests_before
        stop()
        report={'build':build,'sessionId':sid,'runId':run,'jobId':job_id,'revision':terminal[1]['revision'],
                'mcpInitializationSeconds':round(cold_seconds,2),'mcpExitedBeforeHostShutdown':True,
                'providerRequests':requests_before,'archiveDelivery':'sent','transcriptDelivery':'sent'}
        (root/'result.json').write_text(json.dumps(report,indent=2)+'\n')
        print(json.dumps(report, ensure_ascii=False))
    finally:
        try: stop()
        finally:
            server.shutdown()
            server.server_close()
            thread.join(3)


if __name__ == '__main__':
    main()
