// Production model settings with isolated catalog/settings fixtures. No Provider calls.
import React from 'react';
import { createRoot } from 'react-dom/client';
import { Button, ModalDialog } from '../../src/ui-components';
import { useSettingsHelp } from '../../src/components/settings-center/SettingsHelp';
import LlmSection from '../../src/components/settings-center/sections/LlmSection';
import { useLocalAgentStore } from '../../src/state/localAgentStore';
import { useSettingsStore } from '../../src/state/settingsStore';
import { installPaletteDefaults } from '../../src/theme/palette';
import '../../src/achbit-gui/styles/achbitDesignTokens.css';
import '../../src/theme/paletteBase.css';

installPaletteDefaults();
const connection = { id: 'connection:fixture', name: 'Configured provider', adapterId: 'custom', billingMode: 'metered', baseUrl: 'https://example.invalid', credentialKind: 'apiKey' };
const profiles = ['enabled', 'disabled', 'limited'].map(kind => ({ id: `model:${kind}`, connectionId: connection.id,
  name: `Fixture ${kind}`, kind: 'openaiCompatible', providerFlavor: kind === 'limited' ? 'deepseek' : 'openai',
  model: kind, enabled: true, thinking: kind === 'disabled' ? 'disabled' : 'enabled', reasoningEffort: 'high', contextWindowTokens: 128000, maxOutputTokens: 4096 }));
const originalFetch = window.fetch;
window.fetch = async input => {
  const path = new URL(String(input), location.origin).pathname;
  const data = path.endsWith('/llm/profiles') ? { profiles, connections: [connection], defaultProfileId: 'model:enabled' }
    : path.endsWith('/llm/connections') ? { connections: [{ ...connection, authStatus: 'ready' }], adapters: [{
      id: 'custom', name: 'Fixture adapter', billingModes: ['metered'], authMethods: ['apiKey'],
      protocols: ['openaiCompatible'], defaultBaseUrl: connection.baseUrl, models: [],
    }] }
    : path.endsWith('/llm/usage') ? { connections: [] } : undefined;
  if (!data) throw new Error(`Unexpected fixture request: ${path}`);
  return Response.json({ ok: true, data });
};
useLocalAgentStore.setState({ selectedProfileId: 'model:enabled', refreshProfiles: async () => {} });
useSettingsStore.setState({ patchUserSettingsBatch: async patches => {
  useSettingsStore.setState({ effectiveSettings: { ...useSettingsStore.getState().effectiveSettings, ...patches } });
  return 'nextRun';
} });
// Exercise the shared floating help separately from the model editor's persistent descriptions.
function DialogHelpFixture() {
  const [open, setOpen] = React.useState(false);
  const cancel = React.useRef<HTMLButtonElement>(null);
  const { helpId, helpEvents, help } = useSettingsHelp('发送一次测试请求，计入用量', { compact: true });
  return <>
    <Button id="open-help" onClick={() => setOpen(true)}>打开帮助示例</Button>
    {open && <ModalDialog aria-label="帮助浮层" initialFocusRef={cancel} onClose={() => setOpen(false)}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, margin: '25vh 25vw' }}>
        <button id="dialog-help" aria-label="查看说明" aria-describedby={helpId} {...helpEvents}
          style={{ width: 20, height: 20, padding: 0 }}>?</button>
        {help}
        <Button ref={cancel} onClick={() => setOpen(false)}>取消</Button>
      </div>
    </ModalDialog>}
  </>;
}
function Fixture() {
  const settings = useSettingsStore(state => state.effectiveSettings);
  return <>
    <style>{`*{box-sizing:border-box}body{margin:24px auto;max-width:900px;font:14px var(--ac-font-ui);color:var(--ac-foreground);background:var(--ac-surface)}.fixture-toolbar{display:flex;gap:16px;margin-bottom:24px}main{padding:20px;border:1px solid var(--ac-border);border-radius:12px}output{display:block;margin-top:20px}`}</style>
    <nav className="fixture-toolbar"><label>当前对话模型<select defaultValue="model:enabled" onChange={event => useLocalAgentStore.setState({ selectedProfileId: event.target.value })}>{profiles.map(profile => <option key={profile.id} value={profile.id}>{profile.name}</option>)}</select></label>
      <label>界面语言<select defaultValue="zh-CN" onChange={event => useSettingsStore.setState({ effectiveSettings: { ...settings, 'workbench.language': event.target.value } })}><option value="zh-CN">简体中文</option><option value="en-US">English</option></select></label></nav>
    <main><LlmSection /></main><output aria-label="已保存审批设置">{JSON.stringify({ model: settings['agent.approvalReview.profileId'], effort: settings['agent.approvalReview.reasoningEffort'] })}</output>
  </>;
}
const root = createRoot(document.getElementById('root')!); root.render(new URLSearchParams(location.search).has('dialogHelp') ? <DialogHelpFixture /> : <Fixture />);
window.addEventListener('pagehide', () => { window.fetch = originalFetch; root.unmount(); }, { once: true });
