#!/usr/bin/env python3
"""Reread same-name pasted PNGs through a packaged full-mode Debug Session.

python3 scripts/tests/attachment-image-read-debug.py --artifact bin/debug/macos-arm64 --work-root NEW_DIR
python scripts/tests/attachment-image-read-debug.py --artifact bin/debug/win64 --work-root NEW_DIR
Verifies pixels in the actual outbound Provider request, not just a successful tool receipt.
"""
import argparse
import base64
import hashlib
import http.server
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import threading
import urllib.request
import zlib


def png(rgb):
    def chunk(name, data):
        return struct.pack('!I', len(data)) + name + data + struct.pack('!I', zlib.crc32(name + data))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('!2I5B', 3, 2, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress((b'\0' + bytes(rgb) * 3) * 2)) + chunk(b'IEND', b''))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact', required=True, type=Path)
    parser.add_argument('--work-root', required=True, type=Path)
    args = parser.parse_args()
    package, root = args.artifact.resolve(), args.work_root.resolve()
    if sys.platform == 'darwin':
        contents = package / 'Achbit-Debug.app' / 'Contents'
        runtime, binaries, suffix = contents / 'Resources', contents / 'MacOS', ''
    elif sys.platform == 'win32':
        runtime, binaries, suffix = package, package, '.exe'
    else:
        parser.error('Run this check on a macOS or Windows Debug host.')
    build = json.loads((runtime / 'BUILDINFO.json').read_text(encoding='utf-8'))
    assert build['buildKind'] == 'debug' and build['debugControl']
    root.mkdir(); state = root / 'state'; workspace = root / 'workspace'; workspace.mkdir()
    for name in list(os.environ):
        if name.startswith('ACHBIT_') or name.lower() in ('all_proxy', 'http_proxy', 'https_proxy'):
            del os.environ[name]
    cli = binaries / f'achbit-cli{suffix}'
    os.environ.update(
        ACHBIT_RUNTIME_DIR=str(runtime),
        ACHBIT_USER_ROOT=str(state),
        ACHBIT_E2E_CLI=str(cli),
        ACHBIT_E2E_TUI=str(binaries / f'achbit-tui{suffix}'),
        ACHBIT_E2E_DAEMON=str(binaries / f'achbit-kernel{suffix}'),
        ACHBIT_E2E_SESSION_BRIDGE=str(runtime / 'session-core/dist/debug/sessionServiceBridge.js'),
        ACHBIT_LLM_API_KEY='debug-fixture',
        NO_PROXY='127.0.0.1,localhost',
    )
    import support as f
    red, blue = png((230, 30, 45)), png((20, 70, 210))
    def digest(data): return hashlib.sha256(data).hexdigest()
    (workspace / 'image.png').write_bytes(blue)  # Negative control: ordinary text-only profile reading an image.
    refs, seen = [], []
    class Provider(f.MockProviderHandler):
        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body): return
                frames = [digest(base64.b64decode(part['image_url']['url'].split(',', 1)[1], validate=True))
                          for m in body['messages'] if isinstance(m.get('content'), list)
                          for part in m['content'] if part.get('type') == 'image_url']
                names = {t['function']['name']: t['function'] for t in body['tools']}
                reader = next(names[n] for n in ('read','fs_read') if n in names)
                receipts = {m['tool_call_id']: f.message_text(m['content']) for m in body['messages'] if m['role']=='tool'}
                text_only = body['model'] == 'text-only'
                seen.append({'profile':body['model'], 'images':frames, 'readerAdvertisesImages':'model images' in reader['description'],
                             'reads':{k: ('binary_extension' if 'binary_extension' in v else 'error' if 'tool_execution_failed' in v else 'returned') for k,v in receipts.items()}})
                self.send_response(200); self.send_header('content-type','text/event-stream'); self.send_header('connection','close'); self.end_headers()
                if text_only:
                    assert not frames and 'model images' not in reader['description']
                    if 'text-read' not in receipts: self._send_tool_calls([('text-read',reader['name'],{'path':'image.png'})]); return
                    assert 'binary_extension' in receipts['text-read']; self._send_text('文本模型没有收到图片。'); return
                if not receipts:
                    assert frames == list(map(digest,(red,blue))), 'Initial pasted images not delivered exactly once'
                    entries = [x for m in body['messages'] if m['role']=='user' for x in f.message_text(m['content']).splitlines() if '[{"referenceId"' in x]
                    attached = json.loads(entries[0][entries[0].index('[{"referenceId"'):]); assert [r['referenceId'] for r in attached] == [r['referenceId'] for r in refs]
                    assert attached[0]['workspace'] != attached[1]['workspace'] and all(r['path']=='clipboard.png' for r in attached)
                    print('Full-mode initial attach: distinct workspace handles, original PNG bytes both present.',flush=True)
                    self._send_tool_calls([('read-blue',reader['name'],{'workspace':attached[1]['workspace'],'path':'clipboard.png'})]); return
                if 'read-red' not in receipts:
                    assert frames == [digest(blue)], f"Reread second clipboard.png: expected only blue bytes, got {frames}; {seen[-1]['reads']}"
                    # The first request's two input images must not masquerade as the reread.
                    entries = next(f.message_text(m['content']) for m in body['messages'] if m['role']=='user' and '[{"referenceId"' in f.message_text(m['content']))
                    attached = json.loads(entries[entries.index('[{"referenceId"'):]); self._send_tool_calls([('read-red',reader['name'],{'workspace':attached[0]['workspace'],'path':'clipboard.png'})]); return
                assert frames == [digest(red)] and seen[-1]['readerAdvertisesImages']; self._send_text('两张图片均按对应的工作区读取。')
            except Exception as error:
                self.provider_state.record_failure(error)
                # End the fixture turn cleanly so a failed assertion is not retried as a network failure.
                try: self._send_text('Fixture check failed.')
                except OSError: pass
                self.close_connection=True

    srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider);srv.provider_state=f.ProviderState(workspace)
    thread=threading.Thread(target=srv.serve_forever,daemon=True);thread.start()
    f.write_configuration(state,f'http://127.0.0.1:{srv.server_port}/v1',{'agent.minimalMode':False,'gui.autoUpdate':False})
    path=state/'config/user/local/settings/llm-profiles.json';profiles=json.loads(path.read_text(encoding='utf-8'));profile=profiles['profiles'][0];profile['imageInput']=True
    profiles['profiles'].append({**profile,'id':'text-only','model':'text-only','imageInput':False});path.write_text(json.dumps(profiles),encoding='utf-8')
    def debug(*words):
        out=subprocess.run([cli,'debug',*words,'--state-root',str(state)],cwd=package,capture_output=True,encoding='utf-8',timeout=90)
        if out.returncode: raise RuntimeError(f'{words[:2]}: {out.stderr[-500:]}')
        return json.loads(out.stdout)
    try:
        debug('launch','--artifact',str(package),'--workspace',str(workspace),'--headless')
        ident=json.loads((state/'data/agent-runtime/host-connection.json').read_text(encoding='utf-8'))
        address,token=ident['identity']['address'],ident['shellToken']
        def api(path,body=None): return f.api_json(address,'/api/conversation/sessions'+path,token=token,method='POST' if body is not None else 'GET',body=body)
        for profile_id in ['e2e-main','text-only']:
            sid=api('',{'workspacePaths':[str(workspace)]})['sessionId']
            if profile_id=='e2e-main':
                for k,img in enumerate((red,blue)):
                    request=urllib.request.Request(f'{address}/api/conversation/sessions/{sid}/input-resources/fixture-{k}',data=img,headers={f.HOST_TOKEN_HEADER:token,'content-type':'image/png'})
                    with f.URL_OPENER.open(request,timeout=8) as res: refs.append(json.load(res)['data']['reference'])
            reply=api(f'/{sid}/commands',{'type':'message.submit','schemaVersion':f.COMMAND_VERSION,'sessionId':sid,'commandId':'command:image-read-'+profile_id,
                'text':'请按附件身份重新读取。' if profile_id=='e2e-main' else 'Read image.png.', 'filesystemReferences':refs if profile_id=='e2e-main' else [],'profileId':profile_id})
            assert reply['status']=='accepted',reply
            def terminal():
                srv.provider_state.assert_healthy(); p=api(f'/{sid}/projection'); status=(p.get('run') or {}).get('status');
                assert status not in ('failed','cancelled','indeterminate'),p.get('terminalError');return status=='completed'
            f.wait_until(terminal,30,'Image regression did not settle');srv.provider_state.assert_healthy()
        assert len(seen)==5
        print('PASS full-mode Debug: after initial delivery reread blue then red by exact handle, one correct image each; text-only read did not emit pixels.',flush=True)
    finally:
        (root/'image-receipt.json').write_text(json.dumps({'build':build,'requests':seen},indent=2),encoding='utf-8')
        try:
            if (state/'data/agent-runtime/debug-controller.json').is_file(): debug('stop');print('Owned Debug Host stopped.',flush=True)
        finally:
            srv.shutdown();srv.server_close();thread.join(timeout=3)


if __name__=='__main__': main()
