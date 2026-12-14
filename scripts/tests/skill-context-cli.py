#!/usr/bin/env python3
"""An actual CLI conversation with deterministic Provider replies and two independent checkpoints."""
import http.server
import importlib.util
import json
from pathlib import Path
import tempfile
import threading
from contextlib import closing

spec = importlib.util.spec_from_file_location('support', Path(__file__).with_name('support.py'))
h = importlib.util.module_from_spec(spec); spec.loader.exec_module(h)
check = h.require
LABEL = 'Skill references:'
SECRET = 'BODY_ONLY_FIXTURE_TOKEN'


def put(root, rel, name, desc):
    path = root / rel; path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f'---\nname: {name}\ndescription: {desc}\n---\n{SECRET}: {desc}\n', encoding='utf-8')


class Provider(h.MockProviderHandler):
    def do_POST(self):
        s = self.provider_state
        try:
            body = json.loads(self.rfile.read(int(self.headers['content-length'])))
            if self.respond_to_title(body): return
            messages = body['messages']; texts = [h.message_text(m.get('content')) for m in messages]
            self.send_response(200); self.send_header('content-type', 'text/event-stream'); self.send_header('connection','close'); self.end_headers()
            s.requests_count += 1
            check(not any('choose by summary; open an entry as needed' in t for t in texts), 'unopened Skill usage guidance')
            check(SECRET not in '\n'.join(texts), 'a body entered context without a read')
            system = [m for m in messages if m['role'] in ('system','developer')]
            check(not any(LABEL in h.message_text(m['content']) for m in system), 'dynamic references in system')
            summarizing = 'Write a concise Markdown handoff' in texts[-1]
            if s.prefix is None:
                layout = [m for m in system if 'Answer simple questions directly.' in h.message_text(m['content'])]
                check(len(layout) == 1 and 'consider a fenced mermaid block' in h.message_text(layout[0]['content']),
                      'one conversation formatting component expected on the user turn')
                # Pure discoveries keep the entire prefix. The internal summary omits exactly the reply slice.
                s.prefix = system, body['tools']
                s.summary_prefix = [m for m in system if m != layout[0]], body['tools']
            check((system, body['tools']) == (s.summary_prefix if summarizing else s.prefix),
                  'system or callable declarations changed across pure discoveries')
            if summarizing:
                s.summaries += 1; self._send_text(f'Background {s.summaries}: inspected one source file.'); return
            markers = [(i, json.loads(t.split('\n')[1])) for i,t in enumerate(texts) if t.startswith(LABEL+'\n')]
            check(bool(markers), f'no discovery on {s.stage}: {texts[-3:]}')
            if s.stage.startswith('compact'):
                n=int(s.stage[-1]); check(s.summaries == n, 'CLI focus did not run compaction')
                marker, items = markers[0]; header=f'Earlier conversation summary:\nBackground {n}:'
                check(header in texts[marker] and texts[marker].index(LABEL)<texts[marker].index(header), 'references did not precede background')
                check(any('retain the task' in t for t in texts[marker+1:]), 'missing retained current task')
                check(sum(r['shortDescription']=='DESKTOP_CONVENTION' for _, rs in markers for r in rs)==1, 'lost or duplicated project 1')
                self._send_text(f'Checkpoint {n}: project 1 reference retained.');return
            if not s.issued:
                if s.stage=='start':
                    check('SERVER_CONVENTION' not in '\n'.join(texts) and 'DESKTOP_CONVENTION' not in '\n'.join(texts),'premature sibling disclosure')
                    check(any(r['shortDescription']=='INSTANCE_GUIDE' for _,rs in markers for r in rs),'user root missing')
                s.issued=True
                path='two/src/a.txt' if s.stage=='two' else 'one/src/a.txt'
                self._send_tool_calls([('inspect-'+s.stage,'read',{'path':path})]);return
            wanted='SERVER_CONVENTION' if s.stage=='two' else 'DESKTOP_CONVENTION'
            active = [r for r in markers[-1][1] if r['displayName']=='build']
            check(len(active)==1 and active[0]['shortDescription']==wanted, f'{s.stage}: wrong latest reference: {markers}')
            check('FALLBACK_VARIANT' not in '\n'.join(texts), 'project convention lost to product fallback')
            if s.stage=='start':check('SERVER_CONVENTION' not in '\n'.join(texts),'sibling pre-scanned')
            sibling = 'DESKTOP_CONVENTION' if s.stage == 'two' else 'SERVER_CONVENTION'
            check(not any(r['shortDescription'] == sibling for _,rs in markers for r in rs),
                  'inactive sibling advertised after the next read')
            s.route[s.stage]=active[0];self._send_text(f'{s.stage}: {wanted}; no Skill body needed.')
        except Exception as error:
            s.record_failure(error);self.close_connection=True


def main():
    with tempfile.TemporaryDirectory(prefix='achbit-skill-context-') as tmp:
        root=Path(tmp); w=root/'work'; w.mkdir(); d=h.OwnedDaemon(root/'host')
        for sub,desc in [('one','DESKTOP_CONVENTION'),('two','SERVER_CONVENTION')]:
            put(w,f'{sub}/.agents/skills/build/SKILL.md','build',desc)
            (w/sub/'src').mkdir();(w/sub/'src/a.txt').write_text('source file for '+sub)
        put(w,'one/.achbit/skills/build/SKILL.md','build','FALLBACK_VARIANT')
        put(d.config_root,'config/user/local/skills/common/SKILL.md','common','INSTANCE_GUIDE')
        s=h.ProviderState(w);s.prefix=None;s.summaries=0;s.route={};s.requests_count=0
        with http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider) as server:
            server.provider_state=s; thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
            try:
                h.write_configuration(d.config_root,f'http://127.0.0.1:{server.server_port}/v1',{'skills.autoLoad':True,'agent.subagents.enabled':False})
                d.start(); session=h.api_json(d.base_url,'/api/conversation/sessions',method='POST',token=d.token,
                    body={'workspacePaths':[str(w)],'recipe':{'tools':{'kernel':['fs.read','plugin.search'],'controls':['plugin.activate'],'plugins':True}}}); sid=session['sessionId']
                for stage,prompt in [('start','Inspect one/src/a.txt. Use summaries where sufficient.'),('compact1','/focus retain the task one'),('compact2','/focus retain the task two'),('two','Inspect two/src/a.txt.'),('return','Return to one/src/a.txt.')]:
                    s.stage=stage;s.issued=False
                    try: reply=h.cli(d,sid,prompt,run_timeout_seconds=30)
                    finally: s.assert_healthy()
                    print(f'CLI > {prompt}\n{reply.stdout.strip()}')
                check(s.route['start']==s.route['return'] and s.route['two']['path']!=s.route['start']['path'],'same-name address drift')
                with closing(h.sqlite_read_only(d.config_root/'data/agent-runtime/session.sqlite3')) as db:
                    rows=[(k,json.loads(raw)) for k,raw in db.execute('SELECT event_type,payload_json FROM session_events WHERE session_id=? ORDER BY sequence',(sid,))]
                reads=[p['record']['input']['path'] for k,p in rows if k=='tool.completed' and p['record']['toolName']=='fs.read']
                check(reads==['one/src/a.txt','two/src/a.txt','one/src/a.txt'],f'unexpected reads: {reads}')
                check(sum(k=='context.compacted' for k,_ in rows)==2 and sum(k=='run.settled' for k,_ in rows)==5,'journal terminals missing')
                print(f'PASS: 1 real CLI session, 5 runs, {s.requests_count} Provider requests, 2 checkpoints, {len(reads)} source reads, 0 Skill body reads.');print('Entry addresses:',s.route)
            finally:
                try:d.close()
                finally:server.shutdown();thread.join()

if __name__=='__main__':main()
