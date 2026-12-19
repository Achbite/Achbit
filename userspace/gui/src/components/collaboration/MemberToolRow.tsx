import { useState, type ReactNode } from 'react';
import type { CollaborationAttemptActivity } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import type { AttemptIdentity } from '../../services/collaboration';
import { DisclosureSummary, UiIcon, type UiIconName } from '../../ui-components';
import { RecordedTool } from './AttemptActivity';
import { projectText } from './projectView';
import { MemberMail, MemberNativeTools } from './MemberReadingRows';
import type { MemberToolGroupRow } from './memberReadingFlow';


const operations = {
  mailbox: 'collaboration.memberToolRow.useProjectMailbox',
  send: 'collaboration.memberToolRow.sendProjectMessage',
  wait: 'collaboration.memberToolRow.waitForAProjectMessage',
  read: 'collaboration.memberToolRow.readFile',
  write: 'collaboration.memberToolRow.writeFile',
  edit: 'collaboration.memberToolRow.editFile',
  list: 'collaboration.memberToolRow.listFiles',
  search: 'collaboration.memberToolRow.search',
  glob: 'collaboration.memberToolRow.findFiles',
  resources: 'collaboration.memberToolRow.listMCPResources',
  templates: 'collaboration.memberToolRow.listMCPResourceTemplates',
  shell: 'collaboration.memberToolRow.runCommand',
  evidence: 'collaboration.memberToolRow.readEvidence',
  agent: 'collaboration.memberToolRow.callSubagent',
  tool: 'collaboration.memberToolRow.useTool',
} as const;

type Operation = keyof typeof operations;
const toolNames = new Map<string, Operation>([
  ['project_mailbox','mailbox'], ['projectMailbox','mailbox'],
  ['projectSend','send'], ['projectWait','wait'],
  ['fs.read','read'], ['read','read'], ['read_file','read'], ['imageView','read'],
  ['fs.write','write'], ['write','write'], ['write_file','write'],
  ['fs.edit','edit'], ['edit','edit'], ['edit_file','edit'], ['apply_patch','edit'], ['fileChange','edit'],
  ['fs.list','list'], ['list','list'], ['list_directory','list'], ['ls','list'],
  ['fs.search','search'], ['grep','search'], ['search','search'], ['web_search','search'], ['find','search'], ['webSearch','search'],
  ['glob','glob'], ['list_mcp_resources','resources'], ['list_mcp_resource_templates','templates'],
  ['bash','shell'], ['powershell','shell'], ['execute','shell'], ['process.start','shell'], ['commandExecution','shell'], ['exec_command','shell'],
  ['evidence.read','evidence'], ['read_evidence','evidence'], ['collabAgentToolCall','agent'],
]);

const fieldLabels: Record<string, string> = {
  path: 'collaboration.memberToolRow.path', file_path: 'collaboration.memberToolRow.path', filePath: 'collaboration.memberToolRow.path', cwd: 'collaboration.memberToolRow.workingDirectory',
  command: 'collaboration.memberToolRow.command', cmd: 'collaboration.memberToolRow.command', query: 'collaboration.memberToolRow.query', pattern: 'collaboration.memberToolRow.pattern',
  server: 'collaboration.memberToolRow.server', url: 'collaboration.memberToolRow.url', prompt: 'collaboration.memberToolRow.instructions',
  content: 'collaboration.memberToolRow.content', text: 'collaboration.memberToolRow.text', stdout: 'collaboration.memberToolRow.output', stderr: 'collaboration.memberToolRow.errorOutput',
  aggregatedOutput: 'collaboration.memberToolRow.output', exitCode: 'collaboration.memberToolRow.exitCode',
  diff: 'collaboration.memberToolRow.diff', patch: 'collaboration.memberToolRow.patch', oldText: 'collaboration.memberToolRow.original', newText: 'collaboration.memberToolRow.replacement',
  old_string: 'collaboration.memberToolRow.original', new_string: 'collaboration.memberToolRow.replacement',
  message: 'collaboration.memberToolRow.message', error: 'collaboration.memberToolRow.error', reason: 'collaboration.memberToolRow.reason',
};
const wrappers = new Set(['arguments','args','parameters','params','input','output','result','structuredContent','changes','entries','matches','files']);
type Field = {label?: string; text: string};

function structured(text: string): boolean {
  return /^[\s]*[\[{]/.test(text);
}

// Extract the parts of a recorded tool result that a reader can interpret.
// Literal file content and terminal output stay intact, including JSON in a file.
function readableFields(value: unknown, fields: Field[], depth = 0): void {
  if (depth > 7 || value == null) return;
  if (Array.isArray(value)) {
    for (const item of value) readableFields(item, fields, depth + 1);
    return;
  }
  if (typeof value !== 'object') {
    fields.push({text: String(value)});
    return;
  }
  const record = value as Record<string, unknown>;
  if (typeof record.name === 'string' && typeof record.kind === 'string' && ['file','directory','symlink','other'].includes(record.kind)) {
    fields.push({label: fieldLabels.path, text: record.name});
  }
  for (const [key, child] of Object.entries(record)) {
    if (child == null) continue;
    if (wrappers.has(key)) {
      if (typeof child === 'string' && structured(child)) {
        try { readableFields(JSON.parse(child), fields, depth + 1); continue; } catch { /* literal text */ }
      }
      readableFields(child, fields, depth + 1);
      continue;
    }
    if (!Object.hasOwn(fieldLabels, key)) continue;
    if (key === 'text' && record.type === 'text' && typeof child === 'string' && structured(child)) {
      try { readableFields(JSON.parse(child), fields, depth + 1); continue; } catch { /* literal text */ }
    }
    if (typeof child === 'object') {
      readableFields(child, fields, depth + 1);
    } else {
      fields.push({label: fieldLabels[key], text: String(child)});
    }
  }
}

function McpResourceList({text, complete, language, templates}: {
  text: string; complete: boolean; language: UiLanguage; templates: boolean;
}) {
  // DSH prepends the official server name to each JSON listing.
  const sections = text.trim().split(/\n(?=MCP server: )/);
  return <>{sections.map((section, index) => {
    const header = /^MCP server: ([^\r\n]+)\r?\n/.exec(section);
    const body = section.slice(header?.[0].length ?? 0);
    let entries: unknown;
    try {
      const value = JSON.parse(body);
      entries = (value?.result ?? value)?.[templates ? 'resourceTemplates' : 'resources'];
    } catch { /* The original result may be a plain error or an unfinished page. */ }
    const names = Array.isArray(entries) ? entries.flatMap(item => {
      const name = [item?.title,item?.name,item?.uri,item?.uriTemplate].find(value => typeof value === 'string' && value);
      return name ? [name] : [];
    }) : [];
    return <div key={index}>{header && <small>{header[1]}</small>}
      {names.length ? <ul>{names.map((name, i) => <li key={i}>{name}</li>)}</ul>
        : Array.isArray(entries) && !entries.length ? <p>{t(language, templates
          ? 'collaboration.memberToolRow.emptyTemplates' : 'collaboration.memberToolRow.noResourcesAvailable')}</p>
        : <MemberToolBody text={body} complete={complete} language={language}/>}</div>;
  })}</>;
}

function MemberToolBody({text, complete, language}: {text: string; complete: boolean; language: UiLanguage}) {
  if (!structured(text)) return <pre>{text}</pre>;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    if (!complete) return <p>{t(language, 'collaboration.memberToolRow.loadTheNextPartToRead')}</p>;
    return <pre>{text}</pre>;
  }
  const fields: Field[] = [];
  readableFields(value, fields);
  if (!fields.length) return <p>{t(language, 'collaboration.memberToolRow.noReadableText')}</p>;
  return <>{fields.map((field, index) => <div key={index}>{field.label && <small>{t(language, field.label)}</small>}
    <pre>{field.text}</pre></div>)}</>;
}

type ToolDisclosure = {initiallyOpen?: boolean; onDisclosureChange?(open: boolean): void};

function LegacyTool({fact, heading, language, op, initiallyOpen = false, onDisclosureChange}: ToolDisclosure & {
  fact: CollaborationAttemptActivity; heading: ReactNode; language: UiLanguage; op: Operation;
}) {
  const [open, setOpen] = useState(initiallyOpen);
  return <details className="project-recorded-tool" data-tool-item={fact.itemId} open={open} onToggle={event => {
    if (event.target !== event.currentTarget || event.currentTarget.open === open) return;
    setOpen(event.currentTarget.open);
    onDisclosureChange?.(event.currentTarget.open);
  }}>
    <DisclosureSummary>{heading}</DisclosureSummary>
    {open && <>{fact.commandPreview && <pre>{fact.commandPreview}</pre>}
      {fact.text && (op === 'resources' || op === 'templates'
        ? <McpResourceList text={fact.text} complete language={language} templates={op === 'templates'}/>
        : <MemberToolBody text={fact.text} complete language={language}/>)}</>}
  </details>;
}

function operation(fact: CollaborationAttemptActivity): Operation {
  const name = fact.label?.replace(/^mcp__achbit[-_]member__/, '') ?? '';
  return toolNames.get(name) ?? (fact.commandPreview ? 'shell' : 'tool');
}

type Category = Operation | 'sent' | 'received';
const groupActions: Partial<Record<Category, string>> = {
  sent: 'collaboration.memberToolRow.sendMessages', received: 'collaboration.memberToolRow.receiveMessages',
  shell: 'collaboration.memberToolRow.shellCommand',
  edit: 'collaboration.memberToolRow.editFiles', write: 'collaboration.memberToolRow.writeFiles',
  read: 'collaboration.memberToolRow.readFiles', resources: 'collaboration.memberToolRow.lookUpResources',
  templates: 'collaboration.memberToolRow.lookUpResources',
};
const isFile = (op: Operation) => op === 'read' || op === 'write' || op === 'edit';
const fileName = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
const icons: Partial<Record<Operation, UiIconName>> = {
  read:'file',write:'newFile',edit:'compose',list:'folderOpen',search:'search',glob:'search',resources:'folderOpen',templates:'folderOpen',shell:'terminal',
  mailbox:'session',send:'session',wait:'session',agent:'subagents',
};

export function MemberToolGroup({row,projectId,scopeSessionId,memberId,language,active,expanded,onExpanded,openItems,onItemExpanded}: {
  row:MemberToolGroupRow; projectId:string; scopeSessionId:string; memberId:string; language:UiLanguage; active:boolean;
  expanded:boolean; onExpanded(open:boolean):void;
  openItems?: ReadonlySet<string>; onItemExpanded?(key:string,open:boolean):void;
}) {
  const single = row.items.length === 1;
  const renderItem = (item: MemberToolGroupRow['items'][number]) => {
    const onDisclosureChange = (open: boolean) => {
      onItemExpanded?.(item.key,open);
      if (single) onExpanded(open);
    };
    const initiallyOpen = openItems?.has(item.key);
    if (item.kind === 'sessionTool') return <MemberNativeTools key={item.key} item={item.item} projection={item.projection} language={language}/>;
    if (item.kind === 'mail') return <MemberMail key={item.key} row={item} language={language}
      initiallyOpen={initiallyOpen} onDisclosureChange={onDisclosureChange}/>;
    return <MemberToolRow key={item.key} fact={item.fact} target={{projectId,scopeSessionId,memberId,taskId:item.task.id,attemptId:item.attempt.id}}
      language={language} active={active} initiallyOpen={initiallyOpen} onDisclosureChange={onDisclosureChange}/>;
  };
  if (single) return renderItem(row.items[0]!);
  const labels = new Set<string>();
  const issues = new Map<string, number>();
  let activeCalls = 0;
  for (const item of row.items) {
    if (item.kind === 'mail') {
      const direction = item.mail.direction;
      labels.add(t(language, groupActions[direction]!));
      continue;
    }
    const native = item.kind === 'sessionTool' ? item.item.values[0] : undefined;
    const op = item.kind === 'tool' ? operation(item.fact)
      : toolNames.get(native?.tool?.operation ?? native?.label ?? '') ?? 'tool';
    const state = item.kind === 'tool' ? item.fact.state : native?.status;
    labels.add(t(language, groupActions[op] ?? operations[op]));
    if (state === 'running' || state === 'requested' || state === 'active' || state === 'waiting') activeCalls++;
    else if (state && state !== 'completed') {
      const status=state === 'rejected' ? 'denied' : state;
      issues.set(status,(issues.get(status) ?? 0)+1);
    }
  }
  const tr = projectText(language);
  const title = Array.from(labels).join(language === 'zh-CN' ? '、' : ', ');
  return <details className="member-tool-group" data-member-tool-group open={expanded} onToggle={event => {
    if (event.target === event.currentTarget && event.currentTarget.open !== expanded) onExpanded(event.currentTarget.open);
  }}>
    <DisclosureSummary><UiIcon name="tool" size={15}/><span className="member-tool-group__summary">{title}</span>
      {!!activeCalls && <small className="member-tool-group__status">{t(language, 'collaboration.memberToolRow.inProgress', { count: activeCalls })}</small>}
      {Array.from(issues, ([state, n]) => <small key={state} data-status={state} className="member-tool-group__status">{n}{t(language, 'collaboration.memberToolRow.label')} {tr('activity.'+state)}</small>)}
    </DisclosureSummary>
    {expanded && <ul className="member-tool-group__items">{row.items.map(item =>
      <li key={item.key}>{renderItem(item)}</li>)}</ul>}
  </details>;
}

export function MemberToolRow({fact, target, language, active, initiallyOpen, onDisclosureChange}: ToolDisclosure & {
  fact: CollaborationAttemptActivity; target: AttemptIdentity; language: UiLanguage; active: boolean;
}) {
  const op = operation(fact);
  const mailbox = op === 'mailbox' || op === 'send' || op === 'wait';
  const preview = op === 'shell' ? fact.commandPreview : ['read','write','edit','list','search','glob'].includes(op) ? fact.inputPreview : undefined;
  const completedFile: Partial<Record<Operation, string>> = {
    read: 'collaboration.memberToolRow.read', write: 'collaboration.memberToolRow.wrote', edit: 'collaboration.memberToolRow.edited',
  };
  const caption = t(language, (fact.state === 'completed' && preview && completedFile[op]) || operations[op]);
  const heading = <span className="project-activity-line member-tool-line" data-member-tool={mailbox ? 'mailbox' : op}>
    <UiIcon name={icons[op] ?? 'tool'} size={15}/>
    {!(op === 'shell' && preview) && <span className="member-tool-line__verb">{caption}</span>}
    {preview && <span className={'member-tool-line__target'+(isFile(op) ? ' member-tool-line__file' : '')} title={preview}>
      {isFile(op) ? fileName(preview) : preview}</span>}
    {fact.state !== 'completed' && <small data-status={fact.state}>{projectText(language)('activity.' + fact.state)}</small>}
  </span>;
  if (!mailbox && fact.itemId && target.scopeSessionId && target.memberId) {
    const address = {...target, scopeSessionId:target.scopeSessionId, memberId:target.memberId, itemId:fact.itemId};
    return <RecordedTool key={JSON.stringify(address)} target={address} active={active} language={language}
      stage={fact.state} heading={heading} initiallyOpen={initiallyOpen} onDisclosureChange={onDisclosureChange} renderText={(text, complete, part) =>
        part === 'output' && (op === 'resources' || op === 'templates')
          ? <McpResourceList text={text} complete={complete} language={language} templates={op === 'templates'}/>
          : <MemberToolBody text={text} complete={complete} language={language}/>}/>;
  }
  if (!mailbox && (fact.text || fact.commandPreview)) {
    return <LegacyTool key={fact.itemId ?? fact.sequence} fact={fact} heading={heading} language={language} op={op} initiallyOpen={initiallyOpen} onDisclosureChange={onDisclosureChange}/>;
  }
  return <div data-tool-item={fact.itemId}>{heading}</div>;
}
