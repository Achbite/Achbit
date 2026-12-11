import controlsSource from '../../../../ui-plugins/workbench-controls/index.mjs?raw';
import { useEffect } from 'react';
import { useUiPlugins } from '../../src/ui-plugins/UiPlugins';
import type { UiPluginFile } from '../../src/ui-plugins/types';
import { useSettingsStore } from '../../src/state/settingsStore';
import { useLocalAgentStore } from '../../src/state/localAgentStore';
import { createDebugUiRegistry } from '../../src/debug/registry';

const diagnostic = createDebugUiRegistry();
const example = (id: string, slot: 'theme' | 'message.plain' | 'workbench.layout' | 'composer.actions', source: string): UiPluginFile => ({
  path: '/fixture/' + id, enabled: true, manifest: { id, name: id, entry: 'main.js', slots: [slot] }, source, error: null,
});
const layout = example('layout', 'workbench.layout', `export default { apply(c) {
  const test = window.displayFixture;
  if (test.stage === 'apply') throw Error('controlled apply failure');
  c.register('workbench.layout', (root, input, scope) => {
    if (test.stage === 'mount') throw Error('controlled mount failure');
    if (test.stage === 'invalid') return {update() {}};
    for (const name of input.regionNames) scope.regions.mount(name, root);
    return {update(){ if (test.stage === 'update') throw Error('controlled update failure'); }, dispose() {}};
  });
} }`);
const theme = example('theme', 'theme', "export default {apply(c){c.addStyle('.fixture-display {color:blue}')}}");
const message = example('text', 'message.plain', `export default { apply(c) {c.register('message.plain', (root,input)=>{
  const text=document.createElement('p');text.dataset.exampleMessage='';root.append(text);
  const update=next=>text.textContent=next.text;update(input);return {update,dispose(){text.remove()}};
})} }`);

const lifecycleTheme = example('lifecycle-theme', 'theme', `export default { apply(scope) {
  window.displayFixture.events.push('theme.apply');
  scope.onDispose(() => window.displayFixture.events.push('theme.dispose'));
} }`);
const lifecycleComposer = example('lifecycle-composer', 'composer.actions', `export default { apply(context) {
  const fixture=window.displayFixture;
  fixture.events.push('composer.apply');
  context.register('composer.actions',(root,input,scope) => {
    fixture.events.push('composer.mount');
    for (const name of input.regionNames) scope.regions.mount(name,root);
    return {update(){},dispose() {
      fixture.events.push('composer.dispose');
      if (fixture.failDisposal) { fixture.failDisposal=false; throw Error('retiring composer failed'); }
    }};
  });
} }`);
let holdFiles = false;
let publishFiles = () => {};
export const displayScenario = new URLSearchParams(location.search).get('displayPlugins');
const storageKey = 'fixture-display-theme-enabled';
const sharedSkillPath = '/fixture/shared-skills';
const candidatePath = '/fixture/new-skill';
const mounts = ['a','b'].map(key => ({key, id:'mount:'+key+'/team', path:sharedSkillPath, enabled:true}));
let installed: UiPluginFile[] = [];
let closeSettings = () => {};
let notifySettings = () => {};
const control = {
  stage: '', leases: 0, fileWatches: 0, reads: 0, runtimeStatus: '', error: null as string | null,
  browserErrors: [] as string[], controlsSource, reports: [] as {status:string; error:string | null}[],
  management: [] as {action:string; target:string; path?:string}[],
  marketIdentity: 'registered',
  events: [] as string[], failDisposal: false, statuses: {} as Record<string,string>,
  lifecycle(theme: boolean, composer: boolean, hold = false) {
    holdFiles = hold;
    installed = [...(theme ? [lifecycleTheme] : []), ...(composer ? [lifecycleComposer] : [])];
    syncSources();
  },
  releaseFiles() { holdFiles=false; publishFiles(); },
  refresh(_path?:string) {}, closeSettings: () => closeSettings(), measurements: () => diagnostic.measurements().records,
  enable(stage: string) {
    control.stage = stage;
    installed = stage ? [layout] : [];
    syncSources();
  },
  changeInput() {
    control.stage = 'update';
    useSettingsStore.setState(({ effectiveSettings }) => ({ effectiveSettings: { ...effectiveSettings,
      'workbench.language': effectiveSettings['workbench.language'] === 'en-US' ? 'zh-CN' : 'en-US' } }));
  },
  setShared(enabled: boolean) { localStorage.setItem(storageKey, String(enabled)); notifySettings(); },
};
function syncSources() {
  useSettingsStore.setState(({ effectiveSettings }) => ({ effectiveSettings: { ...effectiveSettings,
    ...(displayScenario === 'registration' ? {'skills.mounts':JSON.stringify(mounts.map(({id,path,enabled})=>({id,path,enabled})))} : {}),
    'gui.usageWidget.enabled': false,
    'workbench.uiPlugins': JSON.stringify(installed.map(({path,enabled}) => ({path,enabled}))),
  } }));
}
export function installDisplayFixture() {
  if (!displayScenario) return;
  Object.assign(window, {displayFixture: control, __ACHBIT_DEBUG_UI__: diagnostic});
  window.addEventListener('error', (event) => control.browserErrors.push(event.message));
  if (displayScenario === 'fault' || displayScenario === 'lifecycle') {
    useSettingsStore.setState({loadUserSettings: async () => {}});
    useLocalAgentStore.setState({refreshPluginCatalog: async () => {}});
  }
  if (displayScenario === 'preview' || displayScenario === 'registration') {
    installed = displayScenario === 'preview' ? [theme, message] : [theme];
    useSettingsStore.setState(({effectiveSettings}) => ({
      effectiveSettings: {...effectiveSettings, 'workbench.language': 'en-US'},
      loadUserSettings: async () => { syncSources(); },
    }));
  }
  if (displayScenario === 'lease') {
    useSettingsStore.setState({loadUserSettings: async () => {
      control.reads++;
      installed = [{ ...theme, enabled: localStorage.getItem(storageKey) !== 'false' }];
      syncSources();
    }});
    useLocalAgentStore.setState({refreshPluginCatalog: async () => {}});
  }
  syncSources();
  const previous = window.fetch;
  window.fetch = async (url, init) => {
    const address = new URL(url instanceof Request ? url.url : String(url), location.href);
    const path = address.pathname;
    if (displayScenario === 'registration' && address.hostname === 'raw.githubusercontent.com') {
      const repo = 'https://github.com/example/skill-fixture', commit = 'a'.repeat(40);
      return Response.json({schemaVersion:1,plugins:[{id:'example',kind:'guidance',author:'Fixture',name:'Example Skill',version:'1.0.0',
        description:'Shared registered folder.',repositoryUrl:repo,sourceCommit:commit,sourceUrl:repo+'/tree/'+commit,
        licenseUrl:repo+'/blob/'+commit+'/LICENSE',licenseName:'MIT',licenseKind:'open-source',downloadUrl:repo+'/releases/download/1.0.0/example.zip',
        install:{sha256:'b'.repeat(64),manifestId:'example-skill'}}]});
    }
    if (displayScenario === 'registration' && path.endsWith('/host/plugins')) {
      const plugin = {id:'example-skill',kind:'guidance',path:sharedSkillPath};
      const ids = control.marketIdentity === 'duplicates' ? mounts : mounts.filter(mount=>mount.key === 'b');
      return Response.json({ok:true,data:{plugins:ids.map(mount=>control.marketIdentity === 'legacy' ? plugin
        : {...plugin,registrationId:'guidance:'+mount.id})}});
    }
    if (path.endsWith('/conversation/plugins')) return Response.json({ok:true,data:{revision:'fixture',plugins:
      displayScenario === 'registration' ? mounts.map(mount=>({
        uri:'plugin://mount.'+mount.key+'@skill', displayName:'Mount '+mount.key.toUpperCase(),shortDescription:'A mounted Skill.',
        enabled:mount.enabled,available:true,source:'mounted',category:'reference',contributionKind:'skill',discovery:'searchOnly',activationMediaTypes:[],
        management:{key:'skills.mounts',id:mount.id,path:mount.path},
      })) : []}});
    if (displayScenario === 'registration' && path.endsWith('/host/plugins/manage')) {
      const request = JSON.parse(String(init?.body)) as {action:string;target:string;path?:string};
      control.management.push(request);
      const index = mounts.findIndex(m => 'guidance:'+m.id === request.target);
      if (index >= 0) {
        if (request.action === 'remove') mounts.splice(index,1);
        else if (request.action !== 'update') mounts[index]!.enabled = request.action === 'enable';
      } else if (request.target === theme.path) installed = [{...theme,enabled:request.action === 'enable'}];
      else return Response.json({ok:false,error:'plugin_target_invalid'},{status:400});
      return Response.json({ok:true,data:{}});
    }
    if (displayScenario === 'registration' && path.endsWith('/fs/initial-locations'))
      return Response.json({ok:true,data:{locations:[{absolutePath:candidatePath,label:'Candidate'}]}});
    if (displayScenario === 'registration' && path.endsWith('/fs/browse'))
      return Response.json({ok:true,data:{absolutePath:candidatePath,parentPath:null,entries:[]}});
    if (path.endsWith('/host/plugins/inspect')) {
      const directory = JSON.parse(String(init?.body)).path;
      if (displayScenario === 'registration' && directory === candidatePath) return Response.json({ok:true,data:{
        kind:'guidance',id:'candidate',name:'Updated Skill',path:candidatePath,description:'Fixture.',manifestPath:candidatePath+'/SKILL.md',
      }});
      const file = installed.find(source => source.path === directory);
      if (file?.manifest) return Response.json({ok:true,data:{
        kind:'ui', ...file.manifest, path:directory, description:'', manifestPath:directory + '/achbit-ui.json',
      }});
    }
    if (path.endsWith('/plugin-services/events')) return new Response(new ReadableStream({ start(stream) {
      init?.signal?.addEventListener('abort', () => stream.close(), {once:true});
    }}), {headers:{'Content-Type':'text/event-stream'}});
    if (path.endsWith('/host/plugins/ui-runtime')) {
      const { plugins } = JSON.parse(String(init?.body)) as {plugins:{path:string;status:string;error:string | null}[]};
      const report = plugins.find(item => item.path === layout.path);
      if (report) control.reports.push({status:report.status, error:report.error});
      return Response.json({ok:true,data:{accepted:true}});
    }
    if (path.endsWith('/user-settings/events')) {
      control.leases++;
      return new Response(new ReadableStream({ start(stream) {
        let open = true;
        const send = (name: string) => { if (open) stream.enqueue(new TextEncoder().encode('event: '+name+'\ndata: {}\n\n')); };
        notifySettings = () => send('change');
        const storage = (event: StorageEvent) => { if (event.key === storageKey) notifySettings(); };
        window.addEventListener('storage', storage);
        closeSettings = () => { if (open) { open=false; window.removeEventListener('storage',storage); stream.close(); } };
        init?.signal?.addEventListener('abort', closeSettings, {once:true});
        send('ready');
      }}));
    }
    if (path.endsWith('/host/ui-plugins/watch')) {
      control.fileWatches++;
      const sources = JSON.parse(String(init?.body)).sources as {path:string; enabled:boolean}[];
      const files = sources.map(source => source.enabled ? [layout,theme,message,lifecycleTheme,lifecycleComposer].find(f => f.path === source.path)
        : {...source,manifest:null,source:null,error:null});
      return new Response(new ReadableStream({ start(stream) {
        publishFiles=()=>{if (!init?.signal?.aborted) stream.enqueue(new TextEncoder().encode(JSON.stringify(files) + '\n'));};
        if (!holdFiles) publishFiles();
        init?.signal?.addEventListener('abort', () => stream.close(), {once:true});
      }}));
    }
    return previous(url,init);
  };
}
export function DisplayFixtureProbe() {
  const { entries, watchHost, connectionError, refresh } = useUiPlugins();
  useEffect(() => {
    if ((displayScenario !== 'lease' && displayScenario !== 'fault') || !watchHost) return;
    const controller = new AbortController();
    void watchHost(controller.signal);
    return () => controller.abort();
  }, [watchHost]);
  control.refresh = path => refresh?.(path);
  control.statuses = Object.fromEntries(entries.map(entry => [entry.path,entry.status]));
  control.error = connectionError;
  control.runtimeStatus = entries.find(e => !e.path.startsWith('builtin:'))?.status ?? '';
  return null;
}
