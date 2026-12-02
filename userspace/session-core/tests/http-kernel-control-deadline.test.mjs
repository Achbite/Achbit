import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import test from 'node:test';
import { HttpKernelPort } from '../dist/local-agent/httpPorts.js';

for (const [label,health] of [['stalled headers',true],['stalled body and health',false]]) {
  test(`a bounded control read probes once without replay (${label})`,{timeout:5000},async t=>{
    const paths=[];
    const server=createServer((req,res)=>{
      assert.equal(req.headers['x-achbit-session-service-token'],'test-only');
      paths.push(req.url);
      if(req.url==='/api/host/identity' && health){res.writeHead(200);res.end('{}');}
      else if(req.url==='/api/local-agent/kernel/processes' && !health){res.writeHead(200,{'content-type':'application/json'});res.write('{');}
    });
    server.listen(0,'127.0.0.1');await once(server,'listening');
    t.after(async()=>{server.closeAllConnections();await new Promise(resolve=>server.close(resolve));});
    const port=new HttpKernelPort({apiBase:`http://127.0.0.1:${server.address().port}`,serviceToken:'test-only',controlTimeoutMs:350});
    await assert.rejects(port.readProcesses({sessionId:'s',runId:'r',cancel:true}),e=>e.code===(health?'kernel_control_timeout':'kernel_unresponsive') && e.diagnostics.retryable);
    assert.deepEqual(paths,['/api/local-agent/kernel/processes','/api/host/identity']);
  });
}
