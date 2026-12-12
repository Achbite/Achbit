import assert from 'node:assert/strict';
import test from 'node:test';
import { installGuiFetch, loadGuiModelStore, loadGuiModule } from './gui-projection-contract.mjs';
import { waitUntil } from '../../session-core/tests/local-agent-fixtures.mjs';

test('external settings changes serialize their reads and release the stream on disconnect', async t => {
  const { watchUserSettings } = await loadGuiModule(t, '/src/services/pluginManagement.ts');
  let stream, resolveFirst, reads = 0;
  const gate = new Promise(resolve => { resolveFirst = resolve; });
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings/events');
    assert.equal(url.searchParams.get('clientId'), 'window-one');
    const body = new ReadableStream({ start(value) { stream = value; } });
    init.signal.addEventListener('abort', () => stream.error(new DOMException('Aborted','AbortError')), {once:true});
    return new Response(body, { headers:{'Content-Type':'text/event-stream'} });
  });
  const controller = new AbortController(); t.after(() => { resolveFirst(); controller.abort(); });
  const stopped = watchUserSettings('window-one',controller.signal,async () => { reads++; if (reads === 1) await gate; }).catch(error => error);
  await waitUntil(() => stream);
  stream.enqueue(new TextEncoder().encode('event: ready\ndata: {}\n\nevent: change\ndata: {}\n\n'));
  await waitUntil(() => reads === 1); resolveFirst();
  await waitUntil(() => reads === 2);
  controller.abort(); assert.equal((await stopped).name,'AbortError');
});

test('saved plugin registration does not hide a real startup failure', async t => {
  const { manageLocalPlugin, reportUiPlugins } = await loadGuiModule(t, '/src/services/pluginManagement.ts');
  const requests = [];
  installGuiFetch(t,(url,init) => {
    requests.push({path:url.pathname, body:JSON.parse(init.body)});
    return Response.json(url.pathname.endsWith('/manage')
      ? {ok:true,data:{application:{status:'failed',error:'service initialization exited: 7'}}}
      : {ok:true,data:{accepted:true}});
  });
  await assert.rejects(manageLocalPlugin('enable','example'),/service initialization exited: 7/);
  await reportUiPlugins('window-one',[
    {path:'builtin:regions',status:'active',error:null},
    {path:'/installed/ui',status:'error',error:'apply failed'},
  ],new AbortController().signal);
  assert.deepEqual(requests[1].body,{clientId:'window-one',plugins:[{path:'/installed/ui',status:'error',error:'apply failed'}]});
});

test('independent display generations remain responsive while an exclusive slot drains', async t => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const applied = [];
  let finishImport, finishView;
  const runtime = new UiPluginRuntime(async source => {
    if (source === 'slow') await new Promise(resolve => { finishImport = resolve; });
    return { apply(ctx) {
      applied.push(source);
      for (const slot of ctx.slots) if (slot !== 'theme') ctx.register(slot, () => ({ update() {}, dispose() {} }));
    } };
  }, () => () => {});
  t.after(async () => { finishImport?.(); finishView?.(); await runtime.dispose(); });
  const file = (path, slot) => ({ path, enabled: true, manifest: { id: path, name: path, slots: [slot], entry: 'main.js' }, source: path, error: null });
  const slow = file('slow', 'theme'), message = file('message', 'message.plain');
  const first = runtime.replace([slow, message]);
  await waitUntil(() => finishImport && applied.includes('message'));
  await runtime.select([slow]);
  assert.deepEqual(runtime.getSnapshot().map(entry => entry.path), ['slow']);
  const other = file('another', 'message.plain');
  await runtime.replace([slow, other]);
  assert.deepEqual(applied, ['message', 'another']);
  runtime.attachView(runtime.getSnapshot().find(entry => entry.path === other.path), () => new Promise(resolve => { finishView = resolve; }));
  const successor = runtime.replace([slow, message]);
  await waitUntil(() => finishView);
  assert.equal(runtime.getSnapshot().find(entry => entry.path === 'message').status, 'loading');
  assert.equal(applied.filter(id => id === 'message').length, 1);
  finishView(); await successor;
  assert.equal(applied.filter(id => id === 'message').length, 2);
  const disable = runtime.select([message]);
  finishImport(); await Promise.all([first, disable]);
  assert.equal(applied.includes('slow'), false);
  assert.deepEqual(runtime.getSnapshot().map(entry => [entry.path, entry.status]), [['message', 'active']]);
});

test('retiring a pending apply releases known effects while its exclusive successor waits for late cleanup', async t => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  let finishApply, finishCleanup, disposing = false;
  const cleanupGate = new Promise(resolve => { finishCleanup = resolve; });
  const effects = [];
  const runtime = new UiPluginRuntime(async source => ({ async apply(context) {
    if (source !== 'first') { effects.push(source); return; }
    context.addStyle('owned');
    await new Promise(resolve => { finishApply = resolve; });
    return () => { disposing = true; return cleanupGate; };
  } }), name => {
    effects.push(name);
    return () => effects.splice(effects.indexOf(name), 1);
  });
  t.after(async () => { finishApply?.(); finishCleanup?.(); await runtime.dispose(); });
  const file = path => ({ path, enabled: true, manifest: { id: path, name: path, entry: 'index.js', slots: ['theme'] }, source: path, error: null });
  const first = runtime.replace([file('first')]);
  await waitUntil(() => finishApply, 'first module to install its effect');
  assert.deepEqual(effects, ['owned']);
  const successor = runtime.replace([file('second')]);
  await waitUntil(() => effects.length === 0, 'retired style to be released before apply returns');
  assert.equal(runtime.getSnapshot()[0].status, 'loading');
  finishApply(); await waitUntil(() => disposing, 'retired module to return its disposer');
  assert.deepEqual(effects, []);
  finishCleanup(); await Promise.all([first, successor]);
  assert.deepEqual(effects, ['second']);
  assert.equal(runtime.getSnapshot()[0].status, 'active');
});

test('32 and 33 display sources preserve order, unaffected batches and independent reconnects', async t => {
  const { watchUiPlugins } = await loadGuiModule(t, '/src/ui-plugins/source.ts');
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const runtime = new UiPluginRuntime(async () => ({
    apply(context) { context.register('composer.pet', () => ({update() {}, dispose() {}})); },
  }), () => () => {});
  t.after(() => runtime.dispose());
  const watches = [];
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/host/ui-plugins/watch');
    const sources = JSON.parse(init.body).sources;
    const watch = { sources, closed: false, stream: null };
    const body = new ReadableStream({ start(stream) {
      watch.stream = stream;
      init.signal.addEventListener('abort', () => {
        watch.closed = true;
        try { stream.close(); } catch {}
      }, {once: true});
    } });
    watches.push(watch);
    return new Response(body);
  });
  const selections = Array.from({length:33}, (_, i) => ({path:'/installed/' + i, enabled:true}));
  function publish(watch, revision) {
    const files = watch.sources.map(source => ({
      ...source, manifest:{id:source.path, name:source.path, slots:['composer.pet'], entry:'index.js'}, source:revision, error:null,
    }));
    watch.stream.enqueue(new TextEncoder().encode(JSON.stringify(files) + '\n'));
  }
  const first = new AbortController(); t.after(() => first.abort());
  const single = watchUiPlugins(selections.slice(0, 32), first.signal, () => {}, () => {});
  await waitUntil(() => watches.length === 1);
  assert.equal(watches[0].sources.length, 32);
  first.abort(); await single;
  assert.ok(watches[0].closed);
  const controller = new AbortController(), snapshots = [], replacements = [], errors = [];
  t.after(() => controller.abort());
  const done = watchUiPlugins(selections, controller.signal, files => {
    snapshots.push(files); replacements.push(runtime.replace(files));
  }, error => errors.push(error));
  await waitUntil(() => watches.length === 3);
  const [left, right] = watches.slice(1);
  assert.deepEqual([left.sources.length, right.sources.length], [32, 1]);
  publish(right, 'right-1'); await new Promise(resolve => setTimeout(resolve, 0));
  assert.deepEqual(snapshots, []);
  publish(left, 'left-1'); await waitUntil(() => snapshots.length === 1);
  await replacements[0];
  assert.deepEqual(snapshots[0].map(file => file.path), selections.map(source => source.path));
  assert.equal(runtime.getSnapshot().filter(entry => entry.status === 'active').length, 33);
  const rightGeneration = runtime.getSnapshot()[32].generation;
  right.stream.close(); await waitUntil(() => errors.some(error => error?.includes('disconnected')));
  publish(left, 'left-2'); await waitUntil(() => snapshots.length === 2);
  await replacements[1];
  assert.equal(runtime.getSnapshot()[32].generation, rightGeneration);
  const leftGeneration = runtime.getSnapshot()[0].generation;
  assert.equal(snapshots[1][32].source, 'right-1');
  await waitUntil(() => watches.length === 4, 'reconnect failed batch');
  publish(watches[3], 'right-2'); await waitUntil(() => snapshots.length === 3);
  await replacements[2];
  assert.equal(runtime.getSnapshot()[0].generation, leftGeneration);
  assert.notEqual(runtime.getSnapshot()[32].generation, rightGeneration);
  assert.equal(snapshots[2][0].source, 'left-2');
  assert.equal(snapshots[2][32].source, 'right-2');
  assert.equal(errors.at(-1), null);
  controller.abort(); await done;
  assert.equal(left.closed, true);
  assert.equal(watches[3].closed, true);
});

// TCR: .task-artifacts/T-069-GUI_Design_Audit-20261210/plugin-architecture/三层复审-20261211/release-stabilization/GUI-TCR.md
test('retry revalidates remaining raw registrations when a competing source was removed', async t => {
  const {UiPluginRuntime}=await loadGuiModule(t,'/src/ui-plugins/runtime.ts');
  const applied=[];
  const runtime=new UiPluginRuntime(async id=>({apply(context){
    applied.push(id);context.register('composer.actions',()=>({update(){},dispose(){}}));
  }}),()=>()=>{});
  t.after(()=>runtime.dispose());
  const file=path=>({path,enabled:true,manifest:{id:path,name:path,entry:'main.js',slots:['composer.actions']},source:path,error:null});
  const a=file('first'),b=file('second');
  await runtime.replace([a,b]);
  assert.ok(runtime.getSnapshot().every(entry=>entry.error?.includes('slot already selected')));
  await runtime.select([b]);
  await runtime.retry('first');
  assert.deepEqual(applied,[]);
  await runtime.retry('second');
  assert.deepEqual(applied,['second']);assert.deepEqual(runtime.getSnapshot().map(entry=>[entry.path,entry.status]),[['second','active']]);
  await runtime.replace([a,{...b,manifest:{...b.manifest,id:a.manifest.id}}]);
  assert.ok(runtime.getSnapshot().every(entry=>entry.error?.includes('Duplicate UI plugin id')));
});

test('built-in descriptions follow the window language while stable identities and custom copy survive', async t => {
  const { localizePlugin, pluginSearchTerms } = await loadGuiModule(t, '/src/pluginLocalization.ts');
  for (const name of ['achbit-frontend-design', 'achbit-backend-design', 'achbit-code-simplification',
    'achbit-skill-creator', 'achbit-documents', 'documents', 'computer-use', 'chrome-devtools',
    'session-diagnostics', 'containers', 'github', 'pdf', 'arxiv']) {
    const uri = 'plugin://' + name + (['github', 'pdf', 'arxiv'].includes(name) ? '@first-party' : '@builtin');
    const raw = { uri, displayName: name, shortDescription: 'Untranslated', enabled: false };
    const zh = localizePlugin(raw, 'zh-CN'), en = localizePlugin(raw, 'en-US');
    assert.match(zh.shortDescription, /\p{Script=Han}/u);
    assert.doesNotMatch(en.shortDescription, /\p{Script=Han}|Untranslated|plugins\.builtin/u);
    assert.equal(en.uri, zh.uri);
    assert.equal(zh.enabled, false);
    assert.equal(raw.shortDescription, 'Untranslated');
  }
  assert.match(pluginSearchTerms('plugin://achbit-frontend-design@builtin'), /tooltip toast/);
  assert.match(pluginSearchTerms('plugin://achbit-backend-design@builtin'), /singleflight/);
  const copy = { uri: 'plugin://custom@skill', management: { key: 'skills.mounts' },
    displayName: 'Skill Creator', shortDescription: 'Our internal steps' };
  assert.strictEqual(localizePlugin(copy, 'zh-CN'), copy);
  const previous = { ...copy, shortDescription: "Create a Skill only when the user explicitly requests it. Use the requested language and provide a full bilingual comparison when it differs from the user's usual language. Includes experience, design and workflow templates." };
  assert.match(localizePlugin(previous,'zh-CN').shortDescription,/模板/);
  assert.equal(localizePlugin(previous,'en-US').uri, copy.uri);
  assert.match(localizePlugin(previous,'zh-CN').displayName, /本地安装/);
});

test('late catalog replies cannot undo a newer toggle or replace its diagnostic', async t => {
  const store = await loadGuiModelStore(t);
  const replies = [];
  installGuiFetch(t, url => {
    assert.equal(url.pathname, '/api/conversation/plugins');
    return new Promise(resolve => replies.push(resolve));
  });
  const refresh = store.getState().refreshPluginCatalog;
  const catalog = revision => Response.json({ ok: true, data: { revision, plugins: [] } });
  const first = refresh(), second = refresh(), latest = refresh();
  await waitUntil(() => replies.length === 3);
  replies[2](catalog('plugin-catalog:latest'));
  await latest;
  replies[0](catalog('plugin-catalog:old'));
  replies[1](new Response('stale', {status: 500}));
  await Promise.all([first, second]);
  assert.equal(store.getState().pluginCatalog.revision, 'plugin-catalog:latest');
  assert.equal(store.getState().error, null);
  const failed = refresh();
  await waitUntil(() => replies.length === 4);
  replies[3](new Response('current', {status: 500}));
  await failed;
  assert.equal(store.getState().errorSource, 'pluginCatalog');
});
