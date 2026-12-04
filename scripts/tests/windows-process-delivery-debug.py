#!/usr/bin/env python3
"""Windows-only latency acceptance. One real GUI; closed-loop, distinct runs/jobs.

Observe the already-open activity in the native WebView. Measure through the
GUI's two-frame DOM observation, not the time its wait was submitted. Count raw
terminal notices at the receiving loopback Provider. No production roots/keys.
"""
import argparse
import http.server
import importlib.util
import json
import math
import secrets
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace

spec = importlib.util.spec_from_file_location('receipt_fixture', Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
qa = importlib.util.module_from_spec(spec); spec.loader.exec_module(qa)


def handler(ctl):
    class Provider(ctl.f.MockProviderHandler):
        @property
        def provider_state(self): return self.server.case.model

        def do_POST(self):
            try:
                c = self.server.case
                raw = self.rfile.read(int(self.headers['content-length'])); received = qa.ms(); body = json.loads(raw)
                if self.respond_to_title(body): return
                n, names, results = c.model.inspect(body)
                self.send_response(200); self.send_header('content-type','text/event-stream'); self.send_header('connection','close'); self.end_headers()
                start = next(t['function'] for t in body['tools'] if t['function']['parameters']['properties'].get('jobId') and 'start' in t['function']['parameters']['properties']['action']['enum'])
                if n == 1:
                    self._send_tool_calls([('worker',start['name'],{'action':'start','tool':'powershell','input':{'command':c.command,'timeout':60}})]); return
                value = results['worker']; job = value.get('result',value); job = job.get('job',job)
                qa.check(job.get('status')=='active' and job.get('jobId'), ('expected managed start',value)); c.job = job['jobId']
                notices = [v['process'] for v in ctl.f.json_payloads(body) if isinstance(v.get('process'),dict) and v['process'].get('jobId')==c.job and v['process'].get('status')=='completed']
                if n == 2:
                    qa.check(not notices, 'Premature result'); c.started.set()
                    if c.approval:
                        self._send_tool_calls([('review-input',names['read'],{'path':str(c.external)})]); return
                    self._send_text('Awaiting the running fixture.'); return
                qa.check(n==3 and len(notices)==1 and c.nonce in notices[0].get('stdout',''), ('lost, duplicate or unrelated job',n,notices))
                qa.check(not c.approval or 'review-input' in results, 'Main turn overtook approval')
                c.received = received; c.arrived.set(); qa.check(c.respond.wait(30),'No pending-state observation')
                self._send_text('fixture-result-received')
            except BaseException as ex:
                self.provider_state.record_failure(ex); self.close_connection=True
    return Provider


def run_sample(ctl, srv, pool, approval, ordinal):
    c = SimpleNamespace(approval=approval, model=ctl.f.ProviderState(ctl.ws), started=threading.Event(), arrived=threading.Event(), respond=threading.Event(), nonce=secrets.token_hex(8), job=None, aid=None, ctl=ctl)
    c.rec=ctl.evidence/f'{"approval" if approval else "idle"}-{ordinal:03}'; c.rec.mkdir()
    c.external=ctl.root/'review-input.txt'; c.gate=ctl.ws/(c.nonce+'.gate')
    c.command=f"$end=[datetime]::UtcNow.AddSeconds(45); while (-not (Test-Path -LiteralPath './{c.gate.name}')) {{ if([datetime]::UtcNow -ge $end) {{exit 8}}; Start-Sleep -Milliseconds 15 }}; Write-Output '{c.nonce}'"
    srv.case=c
    c.sid=ctl.debug('task','submit',params={'text':'Measure just this isolated process completion.','profileId':'e2e-main'})['sessionId']; ctl.sessions.add(c.sid)
    def ready():
        c.model.assert_healthy(); p=ctl.proj(c.sid)
        if (p.get('run') or {}).get('status') in ('failed','releaseFailed','indeterminate'): raise AssertionError(('run failure',p.get('terminalError')))
        if not c.started.is_set(): return None
        if approval: return p if p.get('pendingApproval') else None
        return p if any(e['type']=='process.wait.changed' and e['payload']['phase']=='waiting' for e in ctl.db(c.sid)[0]) else None
    try:
        p=qa.until(ready,30,'Run did not enter gated/idle state'); run=p['run']['runId']
        workers=[a for a in p['activities'] if a.get('tool',{}).get('process',{}).get('jobId')==c.job]; qa.check(len(workers)==1,('expected one activity',len(workers)))
        c.call_id=workers[0]['callId']; qa.open_card(c)
        sel = c.card + '.local-agent__tool-entry--completed ' + qa.QUIET_HEADING
        txt = c.command.split(';', 1)[0]
        qa.check_delivery(c, 'running')
        ctl.action('wait',{'waitFor':{'selector':c.card + ' ' + qa.SHELL_RUNNING,'text':'运行中','visible':True}})
        # Begin observing before opening the worker gate; both routes use the
        # same machine's epoch clock. A late observer only overestimates latency.
        watcher=pool.submit(ctl.action,'wait',{'waitFor':{'selector':sel,'text':txt,'visible':True,'timeoutMs':6000}},False)
        c.gate.write_text('release'); obs=watcher.result(timeout=12); actual=obs['result']; qa.check(actual['condition']['matched'] and actual['timing']['rendered'] and txt in actual['after']['text'],'GUI terminal text not rendered')
        gui=obs['acceptedAtMs']+math.ceil(obs['responseDurationMs']); qa.dump(c.rec/'gui-observation.json',{'renderedThroughMs':gui,'source':obs['operationId'],'text':actual['after']['text'],'timing':actual['timing']})
        qa.check_delivery(c, 'pending')
        if approval:
            gate=p['pendingApproval']; op=gate['preview']['operation']; qa.check(op['toolName']=='fs.read' and qa.winpath(op['arguments']['path'])==c.external and not gate['preview']['fileAccess']['write'],('wrong fixture decision',op))
            ctl.action('wait', {'waitFor': {'selector': '.local-agent__decision button[aria-label="拒绝"]', 'visible': True}})
            qa.check(not c.arrived.is_set(), 'Main turn overtook the pending read approval')
            # Reject this one fixture read: no external data or lasting grant is needed.
            ctl.debug('task','respond',params={'sessionId':c.sid,'command':{'type':'approval.respond','runId':run,'callId':gate['callId'],'approvalId':gate['approvalId'],'decision':'deny'}})
        qa.until(lambda:(c.model.assert_healthy() or c.arrived.is_set()),12,'Provider never received terminal result'); c.respond.set()
        qa.until(lambda: ctl.proj(c.sid)['run']['status']=='completed',12,'run did not settle')
        qa.check_delivery(c, 'sent')
        ev,_=ctl.db(c.sid); terms=[e for e in ev if e['type']=='process.updated' and e['payload']['job']['jobId']==c.job and e['payload']['job']['status']!='active']; qa.check(len(terms)==1,'terminal event not unique'); term=terms[0]; j=term['payload']['job']
        ack=[ref for e in ev if e['type']=='provider.turn.settled' and e['payload']['purpose']=='agent' and e['payload']['outcome']=='completed' for ref in e['payload'].get('processResults',[])]; qa.check(ack==[{k:j[k] for k in ('sessionId','runId','callId','attemptId','jobId','revision')}],('delivery receipt mismatch',ack))
        base=int(term['at']); approved=max([base]+[int(e['at']) for e in ev if e['type']=='approval.resolved']); sample={'guiMs':gui-base,'providerMs':c.received-approved,'gateWaitMs':approved-base,'terminalMs':base,'receivedMs':c.received,'renderedMs':gui,'eligibleMs':approved,'delivery':ack[0]}; qa.check(min(sample['guiMs'],sample['providerMs'])>=0,'Clock or event ordering disagreement');qa.dump(c.rec/'sample.json',sample);return sample
    finally:
        c.gate.touch(exist_ok=True); c.respond.set(); ctl.sessions.discard(c.sid) if (ctl.proj(c.sid).get('run') or {}).get('status')=='completed' else None


def main():
    ap=argparse.ArgumentParser(description=__doc__); ap.add_argument('--artifact',required=True);ap.add_argument('--commit',required=True);ap.add_argument('--work-root');ap.add_argument('--samples',type=int,default=50);ap.add_argument('--scenario',choices=['idle','approval','both'],default='both'); a=ap.parse_args();qa.check(1<=a.samples<=200,'sample count');ctl=qa.Control(a);srv= http.server.ThreadingHTTPServer(('127.0.0.1',0),handler(ctl)); th=threading.Thread(target=srv.serve_forever,daemon=True);th.start();(ctl.root/'review-input.txt').write_text('synthetic')
    try:
        ctl.f.write_configuration(ctl.state,f'http://127.0.0.1:{srv.server_port}/v1',{'workbench.language':'zh-CN','gui.autoUpdate':False,'agent.windows.shell':'powershell7','agent.permissions.shell':'ask','agent.permissions.shellAccess':'workspace','agent.permissions.workspaceMutation':'plan','agent.permissions.networkRead':'deny','agent.permissions.external':'ask'});ctl.launch(); ctl.report['scenarios']={}
        with ThreadPoolExecutor(max_workers=1) as pool:
            for mode in (['idle','approval'] if a.scenario=='both' else [a.scenario]):
                samples=[];ctl.report['scenarios'][mode]={'samples':samples}
                for i in range(1,a.samples+1):
                    sample=run_sample(ctl,srv,pool,mode=='approval',i);samples.append(sample);qa.dump(ctl.evidence/'latency.json',ctl.report);print(mode,i,sample['guiMs'],sample['providerMs'],flush=True)
                p95=lambda k:sorted(s[k] for s in samples)[math.ceil(.95*len(samples))-1];ctl.report['scenarios'][mode].update(guiP95=p95('guiMs'),providerP95=p95('providerMs'));qa.check(p95('guiMs')<=1000 and p95('providerMs')<=2000,('P95 exceeded',mode,p95('guiMs'),p95('providerMs')))
    finally:
        try:ctl.shutdown()
        finally:
            srv.shutdown();srv.server_close();th.join(2);qa.dump(ctl.evidence/'latency.json',ctl.report)
            reset=ctl.run([ctl.kernel,'--workspace-sandbox-reset'],timeout=180);qa.check(reset.returncode==0,'Owned sandbox reset failed')
if __name__=='__main__': main()
