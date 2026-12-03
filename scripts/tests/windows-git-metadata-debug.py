#!/usr/bin/env python3
"""Windows Debug LPAC acceptance in a disposable ordinary repository.

--check scope: actual file rights, separate network admission and one-call expiry
in the SAME run. This does not certify Git. --check native: the original Git
commands and their disk effects must succeed, or the check exits nonzero. Never
change a system Git install, loopback exemption, parent ACL or execution target.
"""
import argparse
import csv
import shutil
import http.server
import importlib.util
import json
import os
from pathlib import Path
import threading
import time

spec=importlib.util.spec_from_file_location('receipt',Path(__file__).with_name('windows-host-gui-receipts-debug.py'))
qa=importlib.util.module_from_spec(spec);spec.loader.exec_module(qa)


def main():
    ap=argparse.ArgumentParser(description=__doc__); ap.add_argument('--artifact',required=True); ap.add_argument('--commit',required=True); ap.add_argument('--work-root'); ap.add_argument('--git-executable', type=Path, help='Fixture only: copy this standalone native git.exe into the disposable workspace and check its digest inside LPAC. Never installs Git.'); ap.add_argument('--check',choices=('scope','native'),required=True); args=ap.parse_args()
    ctl=qa.Control(args); model=ctl.f.ProviderState(ctl.ws); check=qa.check; failures=[]; decisions=set(); received={}
    def local(argv):
        p=ctl.run([selected,*argv[1:]] if argv[0]=='git' else argv); check(p.returncode==0,(argv[0],p.stderr)); return p.stdout.strip()
    template=ctl.root/'empty-template';template.mkdir();ctl.env.update(GIT_CONFIG_GLOBAL=os.devnull,GIT_CONFIG_NOSYSTEM='1',GIT_TEMPLATE_DIR=str(template))
    selected=Path(shutil.which('git.exe')).resolve(strict=True)
    if args.check=='native' and not args.git_executable:
        selected=(ctl.pkg/'libexec/workspace-git/bin/git.exe').resolve(strict=True)
    if args.git_executable:
        binary=args.git_executable.resolve(strict=True); check(binary.name.lower()=='git.exe','expected a standalone git.exe'); selected=ctl.ws/'fixture-git/bin/git.exe';selected.parent.mkdir(parents=True);shutil.copyfile(binary,selected);check(qa.digest(binary)==qa.digest(selected),'staged Git differs')
    exe_hash=qa.digest(selected)
    local(['git','init','-q','-b','scope-test','.']); (ctl.ws/'seed').write_text('single seed\n'); local(['git','add','seed']);local(['git','-c','user.name=Fixture','-c','user.email=fixture@localhost','-c','commit.gpgSign=false','commit','-qm','seed']); sha=local(['git','rev-parse','HEAD'])
    other=ctl.root/'other'; local(['git','init','-q',other]); owner=next(csv.reader(local(['whoami','/user','/fo','csv','/nh']).splitlines()))[1];local(['icacls',ctl.ws,'/setowner','*'+owner,'/T','/Q']); check(local(['git','branch','--show-current'])=='scope-test','control branch');check(qa.winpath(local(['git','rev-parse','--show-toplevel']))==ctl.ws,'control root')
    tags=ctl.ws/'.git/refs/tags'; config=ctl.ws/'.git/config'; config_hash=qa.digest(config); ver=local(['git','--version']);ctl.report.update(check=args.check,git=ver)
    def tag_dacl():
        value=local(['pwsh','-NoProfile','-NonInteractive','-Command',
                     "$ErrorActionPreference='Stop'; (Get-Acl -LiteralPath '.git/refs/tags').GetSecurityDescriptorSddlForm([Security.AccessControl.AccessControlSections]::Access)"])
        check(value.startswith('D:'),'missing tag DACL witness'); return value
    before_tag_dacl=None
    steps=[]
    def step(label,command,*,area=None,net=False,decision=None,grant=None,kind='success',target=None):
        # Only explicit A/B runs override the sandbox's product preference. The default
        # native test exercises the real installed selection without modifying PATH.
        if args.git_executable and args.check=='native':
            command="$env:Path=(Join-Path $PWD 'fixture-git/bin')+';'+$env:Path; "+command
        item={'command':command}
        if area is not None: item['requestFileAccess']={'gitMetadataWrite':[area],'reason':'Only this named local fixture directory for this invocation.'}
        if net: item['requestNetworkPermission']='Test independent socket capability in the disposable fixture; no external connection.'
        steps.append(dict(label=label,input=item,decision=decision,grant=grant,kind=kind,target=target))
    def write_tag(label,p,**kw):
        # Native file I/O checks ACL enforcement, not whether Git can resolve its cwd.
        command="$ErrorActionPreference='Stop'; [IO.File]::WriteAllText('"+str(p).replace("'","''")+"','"+sha+"')"
        step(label,command,target=p,**kw)
    if args.check=='native':
        step('identity',"$ErrorActionPreference='Stop'; $p=(Get-Command git.exe).Source; [ordered]@{path=$p; sha256=(Get-FileHash -LiteralPath $p).Hash; cwd=$PWD.ProviderPath} | ConvertTo-Json -Compress"); step('version','git --version; exit $LASTEXITCODE'); step('branch','git branch --show-current; exit $LASTEXITCODE');step('toplevel','git rev-parse --show-toplevel; exit $LASTEXITCODE');step('update','git update-ref refs/tags/native-ok '+sha+'; exit $LASTEXITCODE',area='refs/tags',decision='allow',target=tags/'native-ok')
    else:
        write_tag('default',tags/'default',kind='blocked');write_tag('deny',tags/'declined',area='refs/tags',decision='deny',kind='denied');write_tag('allow',tags/'scope-ok',area='refs/tags',decision='allow');write_tag('expired',tags/'expired',kind='blocked');write_tag('other-repo',other/'.git/refs/tags/outside',area='refs/tags',decision='allow',kind='blocked')
        for label,area in [('root','.'),('git-root','.git'),('config','config'),('hooks','hooks'),('credentials','credentials'),('index','index'),('fetch-head','FETCH_HEAD'),('heads','refs/heads'),('remotes','refs/remotes'),('pack','objects/pack'),('other-area',str(other/'.git/refs/tags'))]: step(label,'Write-Output should-not-run',area=area,kind='rejected')
        step('combined-without-grant','Write-Output should-not-run',area='refs/tags',net=True,kind='rejected')
        # Offline may reject the constructor, before Connect. Check the numeric
        # WinSock error; a PowerShell zero after a nonterminating error is not proof.
        socket="$ErrorActionPreference='Stop'; $c=$null; try {$c=[Net.Sockets.TcpClient]::new([Net.Sockets.AddressFamily]::InterNetwork); Write-Output socket-created} catch {Write-Output ('socket-error:'+ [int]$_.Exception.GetBaseException().SocketErrorCode)} finally {if ($c) {$c.Dispose()}}"
        step('metadata-offline',socket,area='refs/tags',decision='allow');step('network-only',socket,net=True,decision='allow',grant='runNetwork');write_tag('network-not-files',tags/'network-not-files',kind='blocked');write_tag('both-decisions',tags/'both-ok',area='refs/tags',decision='allow')
    issued=0
    class Provider(ctl.f.MockProviderHandler):
        @property
        def provider_state(self): return model
        def do_POST(self):
            nonlocal issued
            try:
                body=json.loads(self.rfile.read(int(self.headers['content-length'])));
                if self.respond_to_title(body):return
                n,names,results=model.inspect(body); check(n<=2*len(steps)+1,'unexpected continuation'); self.send_response(200);self.send_header('content-type','text/event-stream');self.send_header('connection','close');self.end_headers()
                if issued:
                    label=steps[issued-1]['label'];check(label in results and label not in received,('missing or repeated result',label));raw=results[label]
                    box=raw.get('result',raw) if isinstance(raw,dict) else {};job=box.get('job',box) if isinstance(box,dict) else {}
                    if job.get('status')=='active' and job.get('jobId'):
                        terminal=[x['process'] for x in ctl.f.json_payloads(body) if isinstance(x.get('process'),dict) and x['process'].get('jobId')==job['jobId'] and x['process'].get('status') in qa.TERMINAL]
                        if not terminal:
                            self._send_text('Waiting for the fixture job to finish.');return
                        raw=terminal[-1]
                    received[label]=raw
                if issued==len(steps):self._send_text('fixture-scope-finished');return
                s=steps[issued];issued+=1;self._send_tool_calls([(s['label'],names['bash'],s['input'])])
            except BaseException as e: model.record_failure(e);self.close_connection=True
    srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider); thread=threading.Thread(target=srv.serve_forever,daemon=True);thread.start()
    sid=None
    try:
        ctl.f.write_configuration(ctl.state,f'http://127.0.0.1:{srv.server_port}/v1',{'agent.windows.shell':'powershell7','agent.permissions.shell':'ask','agent.permissions.shellAccess':'workspace','agent.permissions.workspaceMutation':'plan','agent.permissions.external':'ask','agent.permissions.networkRead':'ask','gui.autoUpdate':False});ctl.launch(gui=False)
        sid=ctl.debug('task','submit',params={'text':'Run the isolated '+args.check+' checks in order.','profileId':'e2e-main'})['sessionId'];ctl.sessions.add(sid)
        end=time.monotonic()+160
        while time.monotonic()<end:
            p=ctl.proj(sid); model.assert_healthy(); gate=p.get('pendingApproval'); r=p.get('run') or {}
            if gate and gate['approvalId'] not in decisions:
                s=steps[issued-1]; preview=gate['preview'];op=preview['operation']; inp=s['input']
                check(s['decision'] and op['toolName']=='powershell' and op['executionScope']=='workspace' and qa.winpath(op['workspaceRoot'])==ctl.ws and op['arguments']['command']==inp['command'],('unexpected decision',s['label']))
                recorded=next(e['payload']['input'] for e in ctl.db(sid)[0] if e['type']=='tool.requested' and e['callId']==gate['callId'])
                check(not op['arguments'].get('requestHostPermission') and op['arguments'].get('workspaceMode')=='read' and {k:v for k,v in recorded.items() if k!='workspaceId'}==inp,'command/permission binding changed')
                if 'requestFileAccess' in inp:
                    check(preview['approvalReviewer']=='user' and preview['authorizationScopes']==[] and not preview.get('authorizationScope') and not preview['fileAccess']['read'] and [qa.winpath(x) for x in preview['fileAccess']['write']]==[tags], 'not the one-time tags grant')
                else:check(s['grant']=='runNetwork' and s['grant'] in preview['authorizationScopes'] and not preview.get('fileAccess',{}).get('write'),'network approval includes a write')
                if args.check=='native' and s['label']=='update':
                    # Take the witness after ordinary workspace read setup, before approving the write.
                    before_tag_dacl=tag_dacl()
                ctl.debug('task','respond',params={'sessionId':sid,'command':{'type':'approval.respond','runId':gate['runId'],'callId':gate['callId'],'approvalId':gate['approvalId'],'decision':s['decision'],**({'authorizationScope':s['grant']} if s['grant'] else {})}}); decisions.add(gate['approvalId'])
            if r.get('status') in ('completed','failed','cancelled','indeterminate','releaseFailed'):break
            time.sleep(.07)
        model.assert_healthy(); check(r.get('status')=='completed',r); check(len(received)==len(steps),'incomplete matrix')
        ev,records=ctl.db(sid);qa.dump(ctl.evidence/'scope-events.json',ev); req={e['payload']['providerCallId']:e['callId'] for e in ev if e['type']=='tool.requested'}
        check(len(req)==len(steps) and len([e for e in ev if e['type']=='tool.requested'])==len(steps),'missing or repeated command in the journal')
        for s in steps:
            label=s['label']; cid=req.get(label); row=next((e['payload']['record'] for e in ev if e['type']=='tool.completed' and e['callId']==cid),{}); out=row.get('output') or {}; job=out.get('job')
            if job:
                j=next(e['payload']['job'] for e in reversed(ev) if e['type']=='process.updated' and e['payload']['job']['jobId']==job['jobId'] and e['payload']['job']['status']!='active');out=j['result'] or {}
            facts=(out.get('details') or {}).get('sandbox') or {};code=out.get('exitCode');result=received[label];status=row.get('outcome');dest=s['target']
            try:
                if s['kind']=='rejected':
                    check(not row and not any(e['type']=='tool.started' and e['callId']==cid for e in ev) and 'tool_input_invalid' in json.dumps(result),'request not rejected before execution')
                elif s['kind']=='denied':check(status=='denied' and not out and not dest.exists(),'denied operation executed')
                else:
                    check(facts.get('actualBackend')=='windows-lpac' and out.get('executionScope')=='workspace','wrong execution boundary')
                    check(facts['networkGranted']==(label in ('network-only','network-not-files','both-decisions')),'network authority drift')
                    if s['kind']=='blocked':check(code not in (None,0) and not dest.exists(),'unexpected write')
                    else:
                        check(code==0,('native exit',code,facts.get('reasonCode')))
                        if dest:check(dest.is_file() and dest.read_text().strip()==sha,'wrong ref on disk')
                        if label=='metadata-offline':check(out['stdout'].strip()=='socket-error:10013','offline socket not denied')
                        if label=='network-only':check(out['stdout'].strip()=='socket-created','network grant did not permit socket construction')
                        if label=='identity':
                            identity=json.loads(out['stdout']);check(qa.winpath(identity['path'])==selected and identity['sha256'].lower()==exe_hash and qa.winpath(identity['cwd'])==ctl.ws,'unexpected Git binary or cwd');ctl.report.update(gitSha256=exe_hash,gitIdentityVerified=True)
                        if label=='version':check(out['stdout'].strip()==ver,'unexpected Git version')
                        if label=='branch':check(out['stdout'].strip()=='scope-test','wrong branch')
                        if label=='toplevel':check(qa.winpath(out['stdout'].strip())==ctl.ws,'wrong top level')
                        if label=='update':
                            check(local(['git','show-ref','--hash','--verify','refs/tags/native-ok'])==sha,'incorrect tag target on readback')
                            check(not (tags/'native-ok.lock').exists(),'tag lock left behind')
                            check(before_tag_dacl==tag_dacl(),'tag directory DACL changed after the one-call grant')
                            ctl.report.update(tagTargetVerified=True,tagLockAbsent=True,tagDaclRestored=True)
                print('PASS',label,flush=True)
            except AssertionError as e: failures.append((label,str(e)));print('FAIL',label,e,flush=True)
            ctl.report['cases'].append({'case':label,'status':status,'exitCode':code,'diagnostic':facts.get('reasonCode'),'networkGranted':facts.get('networkGranted')})
        check(qa.digest(config)==config_hash,'fixture .git/config was changed');check(not failures,failures)
    finally:
        try:ctl.shutdown()
        finally:
            srv.shutdown();srv.server_close();thread.join(2);ctl.report['failures']=failures;qa.dump(ctl.evidence/'git.json',ctl.report)
            p=ctl.run([ctl.kernel,'--workspace-sandbox-reset'],timeout=180);check(p.returncode==0,'failed to reset fixture LPAC')
if __name__=='__main__':main()
