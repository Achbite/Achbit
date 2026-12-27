// Keep the production Settings and approval card, replacing only their HTTP peer.
export async function checkGitHubAccount({ navigate, evaluate, click, until, frame, record }) {
  const install = () => evaluate(`(() => {
    const fetchFixture = window.fetch;
    const peer = window.github = {
      status: { account: 'first', generation: 1, connectionId: 'one:1', pending: false, connected: true },
      calls: [], approvals: [],
    };
    window.fetch = async (input, init) => {
      const path = new URL(input, location.href).pathname;
      if (path.endsWith('/commands')) {
        const command = JSON.parse(init.body);
        peer.approvals.push([command.type, command.approvalId, command.decision]);
        return Response.json({ok:true,data:{schemaVersion:'achbit.command-reply.v3', status:'accepted',
          commandId:command.commandId, sessionId:command.sessionId, revision:3}});
      }
      if (!path.includes('/host/plugins/github/')) return fetchFixture(input, init);
      const method = init.method ?? 'GET';
      peer.calls.push([method, path.split('/').pop(), init.body ? JSON.parse(init.body) : null]);
      if (method === 'DELETE') return Response.json({ok:false,error:'github_login_conflict'});
      if (method === 'POST') Object.assign(peer.status, {pending:true, connected:false, generation:2, connectionId:'one:2'});
      return Response.json({ok:true,data:{...peer.status,started:method==='POST'}});
    };
  })()`);
  const refresh = async changes => {
    await evaluate(`Object.assign(github.status, ${JSON.stringify(changes)}); window.dispatchEvent(new Event('focus'))`);
    await frame();
  };
  const tab = async label => {
    await evaluate(`[...document.querySelectorAll('.settings-nav button')].find(b=>b.textContent.trim()===${JSON.stringify(label)}).click()`);
    await frame();
  };
  const service = '.plugin-manager__service';
  await navigate('settings-layout', {fullSettings:'1'});
  await install();
  await tab('插件');
  await until("document.querySelectorAll('.plugin-manager__summary').length===2");
  await evaluate("[...document.querySelectorAll('.plugin-manager__summary')].find(b=>b.textContent.includes('GitHub')).click()");
  const account = name => until(`document.querySelector('${service} strong')?.innerText === '@${name}'`);
  await account('first');
  await refresh({account:'second', connectionId:'one:2', generation:2});
  await account('second');
  await evaluate("Object.assign(github.status, {account:'third',connectionId:'one:3',generation:3})");
  await click(service + ' .settings-actions button:last-child');
  await account('third');
  const calls = await evaluate('github.calls');
  await record('github-old-disconnect', calls, calls.map(c=>c[0]).join() === 'GET,GET,DELETE,GET'
    && calls[2][1] === 'account' && calls[2][2]?.connectionId === 'one:2' && calls[2][2]?.account === 'second'
    && await evaluate("!!document.querySelector('.plugin-manager__service [role=alert]')"));
  await tab('通用');
  await refresh({account:'fourth', connectionId:'one:4', generation:4});
  const hidden = await evaluate('github.calls.length');
  await tab('插件');
  await account('fourth');
  await record('github-visible-only', {hidden}, hidden === calls.length && await evaluate('github.calls.length') === hidden+1);

  await refresh({pending:true, connected:false, account:null, connectionId:'one:5', generation:5});
  await until(`document.querySelector('${service} [role=status]')`);
  await evaluate("Object.assign(github.status, {pending:false, connected:true, account:'completed'})");
  await click(service + ' .settings-actions button:last-child');
  await account('completed');
  const cancels = await evaluate("github.calls.filter(([method,route])=>method==='DELETE' && route==='login')");
  await record('github-late-cancel', cancels, cancels.length === 1 && cancels[0][2]?.connectionId === 'one:5');

  const card = '.local-agent__github-connection';
  for (const scenario of ['replaced', 'read', 'write']) {
    await navigate('send-echo', {scene:'approval-message', language:'en-US'});
    await install();
    await evaluate(`echoFixture.setApproval('human', '${scenario === 'write' ? 'github-write' : 'github-read'}')`);
    await until(`document.querySelector('${card} strong')?.innerText === '@first'`);
    await refresh({account:'second'});
    await until(`document.querySelector('${card} strong')?.innerText === '@second'`);
    const passive = await evaluate('github.approvals.length');
    await click(card + ' button:first-child');
    await until(`document.querySelector('${card} [role=status]')`);
    await refresh({account:'linked',pending:false,connected:true,connectionId:scenario === 'replaced' ? 'two:2' : 'one:2'});
    await until(`document.querySelector('${card} strong')?.innerText === '@linked'`);
    await refresh({});
    const approvals = await evaluate('github.approvals');
    const expected = scenario === 'read' ? [['approval.respond','approval:fixture-read','allow']] : [];
    await record('github-inline-'+scenario, {passive, approvals}, !passive && JSON.stringify(approvals) === JSON.stringify(expected));
  }
}
