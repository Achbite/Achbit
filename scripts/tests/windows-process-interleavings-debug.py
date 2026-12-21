#!/usr/bin/env python3
"""Windows Debug: journal -> real loopback requests across approval, query, retry and compaction.

The compact case reports synthetic pressure on a specific model response. The
real Session decides whether to compact; a summary without the result marker
must NOT count as delivery. The disconnect case drops one real response body.
"""
import argparse
import http.server
import importlib.util
import json
from pathlib import Path
import secrets
import threading
from types import SimpleNamespace

spec=importlib.util.spec_from_file_location('receipts',Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
qa=importlib.util.module_from_spec(spec); spec.loader.exec_module(qa)


def handler(ctl):
    class Provider(ctl.f.MockProviderHandler):
        @property
        def provider_state(self): return self.server.case.model

        def _send_payload(self, payload):
            c=self.server.case
            if c.mode=='compact' and c.main==2 and 'usage' in payload and not self.summarizing:
                payload['usage']={'prompt_tokens':65520,'completion_tokens':8,'total_tokens':65528}
            super()._send_payload(payload)

        def do_POST(self):
            c=self.server.case; self.summarizing=False
            try:
                body=json.loads(self.rfile.read(int(self.headers['content-length'])))
                if self.respond_to_title(body): return
                self.summarizing=body.get('tool_choice')=='none' and any('concise Markdown handoff' in str(m.get('content')) for m in body['messages'])
                def headers():
                    self.send_response(200); self.send_header('content-type','text/event-stream'); self.send_header('connection','close'); self.end_headers()
                if self.summarizing:
                    qa.check(c.mode=='compact' and not c.summaries,'unexpected summary'); c.summaries+=1
                    qa.dump(c.rec/'summary-http.json',body); headers(); self._send_text('The earlier task used a bounded worker. Consult its original result.'); return
                c.main+=1; n=c.main; qa.check(n<=4,'extra model request'); qa.dump(c.rec/f'agent-http-{n}.json',body)
                # Check every call/result pairing, including after the intentional
                # checkpoint (which legitimately changes the transcript prefix).
                _,names,results=ctl.f.ProviderState(ctl.ws).inspect(body)
                proc=next(t['function']['name'] for t in body['tools'] if 'start' in t['function']['parameters']['properties'].get('action',{}).get('enum',[]) and t['function']['parameters']['properties'].get('jobId'))
                if n==1:
                    headers(); self._send_tool_calls([(k,proc,{'action':'start','tool':'powershell','input':{'command':v['command'],'timeout':75}}) for k,v in c.work.items()]); return
                if n==2:
                    for k,v in c.work.items():
                        j=results[k]; j=j.get('result',j); j=j.get('job',j); qa.check(j['status']=='active',j['status']); v['job']=j['jobId']
                    c.ready.set(); qa.check(c.reply.wait(40),'test did not release second response'); headers()
                    if c.mode=='approvals':
                        self._send_tool_calls([(f'review-{i}',names['read'],{'path':str(p)}) for i,p in enumerate(c.external)]); return
                    if c.mode=='compact': self._send_tool_calls([('small-read',names['read'],{'path':'fixture.txt'})]); return
                    j=c.work['worker-0']['job']; self._send_tool_calls([('query',proc,{'action':c.mode,'jobId':j})]); return
                notices=[m['process'] for m in ctl.f.json_payloads(body) if isinstance(m.get('process'),dict)]
                if c.mode in ('wait','status'):
                    j=results['query']; j=j.get('result',j); j=j.get('job',j)
                    if c.mode=='wait' and j['status']=='active':
                        # A dependency wait can return an active handle first. The
                        # one terminal notice after release is not a duplicate.
                        qa.check(len(notices)==1 and j['jobId']==notices[0]['jobId'],'unpaired wait wake'); arrivals=notices
                    else:
                        qa.check(not notices,'duplicate alongside a terminal query receipt'); arrivals=[j]
                else:
                    arrivals=notices; qa.check(len(notices)==len(c.work),'missing, extra, or duplicate result')
                for v in c.work.values():
                    match=[j for j in arrivals if j['jobId']==v['job']]; qa.check(len(match)==1 and match[0]['status']=='completed' and v['marker'] in match[0].get('stdout',''),('wrong job/output',match))
                if c.mode=='approvals':
                    qa.check(all(f'review-{i}' in results for i in range(2)),'main overtook unresolved approval')
                    if n==3:
                        c.before_disconnect=body; c.dropped.set(); qa.check(c.disconnect.wait(20),'disconnect observation missing')
                        self.send_response(200); self.send_header('content-type','text/event-stream'); self.send_header('transfer-encoding','chunked'); self.end_headers()
                        chunk=b': partial response\n\n'; self.wfile.write(f'{len(chunk):x}\r\n'.encode()+chunk+b'\r\n'); self.wfile.flush(); self.close_connection=True; return
                    qa.check(n==4 and c.before_disconnect['messages']==body['messages'] and c.before_disconnect['tools']==body['tools'],'retry changed the original request')
                else: qa.check(n==3,'extra model turn')
                if c.mode=='compact': qa.check(c.summaries==1,'did not actually compact')
                headers(); self._send_text('fixture-settled')
            except BaseException as error:
                c.model.record_failure(error); self.close_connection=True
    return Provider


def run(ctl, srv, mode):
    c=SimpleNamespace(mode=mode,model=ctl.f.ProviderState(ctl.ws),rec=ctl.evidence/mode,ready=threading.Event(),reply=threading.Event(),dropped=threading.Event(),disconnect=threading.Event(),work={},main=0,summaries=0)
    c.rec.mkdir(); c.external=[ctl.root/f'review-{i}.txt' for i in range(2)]; srv.case=c
    for p in c.external: p.write_text('private synthetic input')
    for i in range(2 if mode=='approvals' else 1):
        marker=secrets.token_hex(10); gate=ctl.ws/(marker+'.gate'); cmd=f"$t=[datetime]::UtcNow.AddSeconds(60); while(-not(Test-Path './{gate.name}')) {{if([datetime]::UtcNow -gt $t){{exit 8}}; Start-Sleep -Milliseconds 25}}; Write-Output '{marker}'"
        c.work[f'worker-{i}']={'gate':gate,'marker':marker,'command':cmd}
    sid=ctl.debug('task','submit',params={'text':'Run the isolated '+mode+' case.','profileId':'e2e-main'})['sessionId']; ctl.sessions.add(sid)
    def wait(fact, reason, seconds=35): return qa.until(lambda:(c.model.assert_healthy() or fact()),seconds,reason)
    def events(): return ctl.db(sid)[0]
    def terminal(): return [e for e in events() if e['type']=='process.updated' and e['payload']['job']['status']!='active']
    def delivered(): return [j for e in events() if e['type']=='provider.turn.settled' for j in e['payload'].get('processResults',[])]
    def finish_workers():
        for v in c.work.values(): v['gate'].touch()
        wait(lambda:len(terminal())==len(c.work),'terminal notifications not journaled')
    try:
        wait(c.ready.is_set,'no active receipts')
        if mode in ('compact','status'): finish_workers()
        c.reply.set()
        if mode=='wait':
            wait(lambda:any(e['type']=='tool.requested' and e['payload']['input'].get('action')=='wait' for e in events()),'explicit wait not admitted'); finish_workers()
        elif mode=='approvals':
            wait(lambda:ctl.proj(sid).get('pendingApproval'),'approval missing'); finish_workers()
            seen=set()
            for i in range(2):
                a=wait(lambda:(p if (p:=ctl.proj(sid).get('pendingApproval')) and p['approvalId'] not in seen else None),'second approval missing')
                op=a['preview']['operation']; qa.check(op['toolName']=='fs.read' and qa.winpath(op['arguments']['path']) in c.external and not a['preview']['fileAccess']['write'],'wrong approval')
                qa.check(c.main==2 and not delivered(),'approval boundary was crossed'); seen.add(a['approvalId'])
                ctl.debug('task','respond',params={'sessionId':sid,'command':{'type':'approval.respond','runId':a['runId'],'callId':a['callId'],'approvalId':a['approvalId'],'decision':'deny'}})
            wait(c.dropped.is_set,'result did not arrive at the real provider'); qa.check(not delivered(),'a composed or unacknowledged request marked sent'); c.disconnect.set()
        wait(lambda:ctl.proj(sid)['run']['status'] in ('completed','failed','releaseFailed','indeterminate'),'run did not finish')
        ev=events(); p=ctl.proj(sid); qa.check(p['run']['status']=='completed',(mode,p.get('terminalError')))
        refs=delivered(); terms=terminal(); expected=[{k:j[k] for k in ('sessionId','runId','callId','attemptId','jobId','revision')} for e in terms for j in [e['payload']['job']]]
        qa.check(len(terms) == len(c.work), 'unexpected number of completed jobs')
        for event in terms:
            result = event['payload']['job']['result']
            sandbox = result['details']['sandbox']
            qa.check(sandbox['actualBackend'] == ctl.report['backend'] and sandbox['networkGranted'] is False
                     and sandbox['processReaped'] and sandbox['tempCleanup'] == 'removed'
                     and sandbox['outputArchived'], ('missing cleanup proof', mode))
        qa.check(sorted(refs,key=lambda j:j['jobId'])==sorted(expected,key=lambda j:j['jobId']),'receipt lost, mispaired, or acknowledged twice')
        for v in c.work.values():
            act=[a for a in p['activities'] if a.get('tool',{}).get('process',{}).get('jobId')==v['job']]; qa.check(len(act)==1 and act[0]['tool']['process']['delivery']=='sent','sent projection mismatch')
        qa.check(len([e for e in ev if e['type']=='tool.requested' and e['payload']['input'].get('action')=='start'])==len(c.work),'replayed execution')
        if mode=='compact':
            checkpoints=[e for e in ev if e['type']=='context.compacted']; qa.check(len(checkpoints)==1 and checkpoints[0]['payload']['coveredThroughSequence']>=terms[0]['n'],'compaction did not actually cover undelivered result')
        if mode=='approvals': qa.check(any(e['type']=='provider.attempt.updated' and e['payload']['phase']=='retryWaiting' for e in ev),'retry not journaled')
        ctl.report['cases'].append({'case':mode,'terminalJobs':len(terms),'acknowledged':len(refs),'httpRequests':c.main,'summaries':c.summaries}); print('PASS',mode,flush=True)
    finally:
        c.reply.set(); c.disconnect.set()
        for v in c.work.values(): v['gate'].touch()
        qa.dump(c.rec/'journal.json',events())


def main():
    ap=argparse.ArgumentParser(description=__doc__); ap.add_argument('--artifact',required=True); ap.add_argument('--commit',required=True); ap.add_argument('--work-root'); ap.add_argument('--cases',default='approvals,wait,status,compact')
    ap.add_argument('--backend', choices=['windows-lpac','windows-mxc'], default='windows-lpac')
    ap.add_argument('--headless', action='store_true')
    a=ap.parse_args()
    ctl=qa.Control(a); srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),handler(ctl)); th=threading.Thread(target=srv.serve_forever,daemon=True); th.start()
    try:
        ctl.report['backend'] = a.backend
        if a.backend == 'windows-mxc':
            ctl.env['ACHBIT_DEBUG_WINDOWS_SANDBOX'] = a.backend
        (ctl.ws/'fixture.txt').write_text('independent read'); ctl.f.write_configuration(ctl.state,f'http://127.0.0.1:{srv.server_port}/v1',{'agent.windows.shell':'powershell7','agent.permissions.shellAccess':'workspace','agent.permissions.external':'ask','agent.permissions.networkRead':'deny','workbench.language':'zh-CN','gui.autoUpdate':False}); ctl.launch(gui=not a.headless)
        for mode in a.cases.split(','):
            qa.check(mode in ('approvals','wait','status','compact'),'invalid case'); run(ctl,srv,mode)
    finally:
        try: ctl.shutdown()
        finally:
            srv.shutdown();srv.server_close();th.join(2);qa.dump(ctl.evidence/'interleavings.json',ctl.report)
            result=ctl.run([ctl.kernel,'--workspace-sandbox-reset'],timeout=180);qa.check(result.returncode==0,'owned sandbox reset failed')

if __name__=='__main__': main()
