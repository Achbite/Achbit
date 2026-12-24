import AchbitShellIcon from '../shared/AchbitShellIcon';
import { Button, IconButton, CloseButton, ModalDialog, PanelHeader } from '../../ui-components';
import React, { useEffect, useMemo, useRef, useState } from 'react';
import type { BrowseEntry, BrowsePathResult, InitialLocation } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { browsePath, getInitialLocations, hasNativePathPicker, type NativePathOptions, type NativePathSelection } from '../../services/runtimeAdapter';
import NativePathDialog from './NativePathDialog';
import './workspaceOpenDialog.css';

interface ProjectFolderDialogProps {
  language: UiLanguage;
  onCancel: () => void;
  onSelect: (absolutePath: string, type: BrowseEntry['type']) => void;
  onSelectMany?: (paths: NativePathSelection[]) => void;
  selectionMode?: 'directory' | 'file' | 'path' | 'messageAttachment';
  title?: string;
  filters?: NativePathOptions['filters'];
}

const BrowserProjectFolderDialog: React.FC<ProjectFolderDialogProps> = ({
  language,
  onCancel,
  onSelect,
  onSelectMany,
  selectionMode = 'directory',
  title,
  filters,
}) => {
  const [locations, setLocations] = useState<InitialLocation[]>([]);
  const [browseResult, setBrowseResult] = useState<BrowsePathResult | null>(null);
  const [addressInput, setAddressInput] = useState('');
  const [selectedEntries, setSelectedEntries] = useState<BrowseEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showHidden, setShowHidden] = useState(false);
  const navigation = useRef(0);

  const navigateTo = async (absolutePath: string, initial = false): Promise<void> => {
    const request = ++navigation.current;
    setLoading(true);
    setError(null);
    setBrowseResult(null);
    setAddressInput(current => initial && current ? current : absolutePath);
    setSelectedEntries([]);
    try {
      const result = await browsePath(absolutePath);
      if (request !== navigation.current) return;
      if (result.ok && result.data) {
        const directory = result.data;
        setBrowseResult(directory);
        // An address typed while loading is a draft until the user navigates.
        setAddressInput(current => current === absolutePath ? directory.absolutePath : current);
      } else {
        setError(result.message ?? t(language, 'workspaceDialog.error.browse'));
      }
    } catch (cause) {
      if (request === navigation.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (request === navigation.current) setLoading(false);
    }
  };

  useEffect(() => {
    let cancelled = false;
    const initialNavigation = navigation.current;
    void (async () => {
      setLoading(true);
      const result = await getInitialLocations();
      if (cancelled) return;
      if (!result.ok || !result.data) {
        if (navigation.current !== initialNavigation) return;
        setError(result.message ?? t(language, 'workspaceDialog.error.initialLocations'));
        setLoading(false);
        return;
      }
      setLocations(result.data.locations);
      if (navigation.current !== initialNavigation) return;
      const first = result.data.locations[0];
      if (first) await navigateTo(first.absolutePath, true);
      else setLoading(false);
    })();
    return () => {
      cancelled = true;
      navigation.current++;
    };
    // navigateTo deliberately remains local to this modal instance.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const isAttachmentSelection = selectionMode === 'messageAttachment';
  const allowsFiles = selectionMode !== 'directory';
  const entries = useMemo(
    () => (browseResult?.entries ?? []).filter((entry) => (
      (showHidden || !entry.hidden)
      && (allowsFiles || entry.type === 'directory')
      && (entry.type === 'directory' || !filters?.length || filters.some((filter) => (
        filter.extensions.some((extension) => entry.name.toLowerCase().endsWith(`.${extension.toLowerCase()}`))
      )))
    )),
    [browseResult, allowsFiles, showHidden, filters],
  );
  const dirty = Boolean(browseResult && addressInput !== browseResult.absolutePath);
  const dialogTitle = title ?? t(language, isAttachmentSelection ? 'agent.attachment.pickerTitle' : 'achbitGui.project.folderDialogTitle');
  const selectedPath = selectedEntries[0]?.absolutePath ?? (isAttachmentSelection || selectionMode === 'file' ? '' : browseResult?.absolutePath ?? '');
  const selectedType = selectedEntries[0]?.type ?? 'directory';
  const selectionLabel = dirty ? (t(language, 'workspaceDialog.openAddress'))
    : !selectedPath && browseResult ? (t(language, 'workspaceDialog.noneSelected'))
    : selectedEntries.length > 1
    ? t(language, 'agent.attachment.selectionCount', { count: selectedEntries.length }) : selectedPath;
  const isSelected = (entry: BrowseEntry) => selectedEntries.some(item => item.absolutePath === entry.absolutePath);
  const canConfirm = !loading && !error && !dirty && Boolean(selectedPath)
    && (selectionMode !== 'file' || selectedType === 'file');
  const selectEntry = (entry: BrowseEntry, additive = false) => {
    setSelectedEntries(current => {
      if (!isAttachmentSelection || !onSelectMany || !additive || current[0]?.type !== entry.type || current[0]?.absolutePath === browseResult?.absolutePath) return [entry];
      return current.some(item => item.absolutePath === entry.absolutePath)
        ? current.filter(item => item.absolutePath !== entry.absolutePath) : [...current, entry];
    });
  };
  const submit = () => {
    if (!canConfirm) return;
    if (selectedEntries.length && onSelectMany) onSelectMany(selectedEntries.map(entry => ({ path: entry.absolutePath, kind: entry.type })));
    else onSelect(selectedPath, selectedType);
  };
  const openEntry = (entry: BrowseEntry) => {
    if (dirty) return;
    if (entry.type === 'directory') void navigateTo(entry.absolutePath);
    else if (isAttachmentSelection && selectedEntries.length > 1) {
      if (isSelected(entry)) submit();
      else selectEntry(entry, true);
    } else if (allowsFiles) {
      onSelectMany ? onSelectMany([{ path: entry.absolutePath, kind: entry.type }]) : onSelect(entry.absolutePath, entry.type);
    }
  };

  return (
    <ModalDialog className="ws-open-dialog__backdrop" onClose={onCancel} aria-label={dialogTitle}>
      <div
        className={`ws-open-dialog${isAttachmentSelection ? ' ws-open-dialog--message-attachment' : ''}`}
        aria-label={dialogTitle}
        onClick={(event) => event.stopPropagation()}
      >
        <PanelHeader className="ws-open-dialog__header">
          <span>
            <strong>{dialogTitle}</strong>
            {isAttachmentSelection && <small>{t(language, 'agent.attachment.pickerDescription')}</small>}
          </span>
          <CloseButton aria-label={t(language, 'workspaceDialog.cancel')} onClick={onCancel} />
        </PanelHeader>
        <div className="ws-open-dialog__addressbar">
          <IconButton icon="arrowUp" aria-label={t(language, 'workspaceDialog.up')}
            disabled={!browseResult?.parentPath}
            onClick={() => browseResult?.parentPath && void navigateTo(browseResult.parentPath)} />
          <input
            className="ws-open-dialog__address"
            aria-label={t(language, 'workspaceDialog.address')}
            value={addressInput}
            onChange={(event) => setAddressInput(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && !event.nativeEvent.isComposing && addressInput.trim()) {
                event.preventDefault();
                void navigateTo(addressInput.trim());
              }
            }}
          />
          <Button size="compact" disabled={!addressInput.trim() || loading}
            onClick={() => void navigateTo(addressInput.trim())}>
            {t(language, 'workspaceDialog.go')}
          </Button>
          <label className="ws-open-dialog__toggle">
            <input
              type="checkbox"
              checked={showHidden}
              onChange={(event) => {
                setShowHidden(event.target.checked);
                if (!event.target.checked) setSelectedEntries(entries => entries.filter(entry => !entry.hidden));
              }}
            />
            <span>{t(language, 'workspaceDialog.hidden')}</span>
          </label>
        </div>
        <div className="ws-open-dialog__body">
          <aside className="ws-open-dialog__sidebar">
            <div className="ws-open-dialog__sidebar-title">
              {t(language, 'workspaceDialog.quickLocations')}
            </div>
            {locations.map((location) => (
              <Button size="compact" aria-current={location.absolutePath === browseResult?.absolutePath ? 'location' : undefined}
                key={`${location.kind}:${location.absolutePath}`}
                className="ws-open-dialog__sidebar-item"
                onClick={() => void navigateTo(location.absolutePath)}
                title={location.absolutePath}
              >
                <span className="ws-open-dialog__sidebar-icon">
                  <AchbitShellIcon name={location.kind === 'home' ? 'account' : 'folder'} size={16} />
                </span>
                <span>{location.label}</span>
              </Button>
            ))}
          </aside>
          <main className="ws-open-dialog__main">
            {isAttachmentSelection && <div className="ws-open-dialog__selection-help">

              {browseResult && !selectedEntries.length && <Button size="compact" disabled={dirty} onClick={() =>
                setSelectedEntries([{ absolutePath: browseResult.absolutePath, type: 'directory', hidden: false,
                  isCodeWorkspace: false, name: browseResult.absolutePath }])}>
                {t(language, 'workspaceDialog.selectCurrent')}
              </Button>}
              {browseResult && selectedEntries[0]?.absolutePath === browseResult.absolutePath &&
                <Button size="compact" onClick={() => setSelectedEntries([])}>{t(language, 'workspaceDialog.deselect')}</Button>}
            </div>}
            {loading && <div role="status" className="ws-open-dialog__placeholder">{t(language, 'workspaceDialog.loading')}</div>}
            {error && <div role="alert" className="ws-open-dialog__error">{error}</div>}
            {!loading && !error && entries.length === 0 && (
              <div className="ws-open-dialog__placeholder">{t(language, 'workspaceDialog.empty')}</div>
            )}
            {!loading && !error && entries.length > 0 && (
              <ul className="ws-open-dialog__entries">
                {entries.map((entry) => (
                  <li
                    key={entry.absolutePath}
                    className={`ws-open-dialog__entry${isSelected(entry) ? ' ws-open-dialog__entry--selected' : ''}`}
                    title={entry.absolutePath}
                  >
                    {isAttachmentSelection && onSelectMany && <input type="checkbox"
                      aria-label={entry.name} checked={isSelected(entry)} disabled={dirty}
                      onChange={() => selectEntry(entry, true)} />}
                    <Button size="compact" className="ws-open-dialog__entry-action"
                      aria-pressed={isSelected(entry)} disabled={dirty}
                      onClick={event => {
                        if (isAttachmentSelection && onSelectMany && selectedEntries.length > 1 && isSelected(entry) && !event.metaKey && !event.ctrlKey) return;
                        selectEntry(entry, event.metaKey || event.ctrlKey);
                      }}
                      onDoubleClick={() => openEntry(entry)}
                      onKeyDown={event => {
                        if (event.nativeEvent.isComposing || event.repeat) return;
                        if (event.key === 'Enter') {
                          event.preventDefault(); event.stopPropagation(); openEntry(entry); return;
                        }
                        if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
                        const rows = [...(event.currentTarget.closest('ul')?.querySelectorAll<HTMLButtonElement>('.ws-open-dialog__entry-action') ?? [])];
                        const index = rows.indexOf(event.currentTarget);
                        const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
                          : Math.max(0, Math.min(rows.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)));
                        event.preventDefault(); rows[next]?.focus();
                      }}>
                      <span className="ws-open-dialog__entry-icon">
                        <AchbitShellIcon name={entry.type === 'directory' ? 'folder' : 'file'} size={16} />
                      </span>
                      <span className="ws-open-dialog__entry-name">{entry.name}</span>
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </main>
        </div>
        <div className="ws-open-dialog__footer">
          {selectedEntries.length > 1 && !dirty ? <details className="ws-open-dialog__selection-list">
            <summary>{selectionLabel}</summary>
            <ul>{selectedEntries.map(entry => <li key={entry.absolutePath}>{entry.absolutePath}</li>)}</ul>
          </details> : <div role="status" className="ws-open-dialog__footer-info" title={selectionLabel}>{selectionLabel}</div>}
          <div className="ws-open-dialog__footer-actions">
            <Button onClick={onCancel}>{t(language, 'workspaceDialog.cancel')}</Button>
            <Button variant="primary" disabled={!canConfirm} onClick={submit}>
              {t(language, selectionMode === 'file' ? 'reader.open' : isAttachmentSelection
                ? 'agent.attachment.attachSelected' : selectionMode === 'path' ? 'conversation.projectFolderDialog.select'
                : 'workspaceDialog.openSelectedFolder')}
            </Button>
          </div>
        </div>
      </div>
    </ModalDialog>
  );
};

export default function ProjectFolderDialog(props: ProjectFolderDialogProps) {
  if (!hasNativePathPicker()) return <BrowserProjectFolderDialog {...props} />;
  const kind = props.selectionMode === 'messageAttachment' ? 'path' : props.selectionMode ?? 'directory';
  return <NativePathDialog language={props.language} kind={kind} filters={props.filters} multiple={props.selectionMode === 'messageAttachment'}
    selectLabel={props.selectionMode === 'messageAttachment'
      ? t(props.language, 'agent.attachment.attachSelected') : (t(props.language, 'conversation.projectFolderDialog.select'))}
    cancelLabel={t(props.language, 'workspaceDialog.cancel')}
    title={props.title ?? t(props.language, kind === 'directory'
      ? 'achbitGui.project.folderDialogTitle' : 'agent.attachment.pickerTitle')}
    onSelect={props.onSelect} onSelectMany={props.onSelectMany} onCancel={props.onCancel} />;
}
