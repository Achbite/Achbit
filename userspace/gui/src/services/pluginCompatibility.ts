import type { ExternalListing } from './externalPluginMarketplace';
import { downloadPluginSource } from './externalPluginSource';
import { objectRecord } from './pluginMarketplace';

type SourceFile = { path: string; text: string };
export interface PluginAssessment {
  level: 'portable' | 'adapt' | 'rewrite' | 'unknown';
  reasons: string[];
  revision: string;
  files: number;
  partial: boolean;
  portableSkills: SourceFile[];
  snapshot: string;
}

// These are structural hints for a human reviewing the download. Only the
// existing Achbit importer can authorize and validate an installation.
interface CompatibilityAdapter {
  inspect(manifest: Record<string, unknown>, paths: string[]): { runtime?: string; convert?: string };
}
const pi: CompatibilityAdapter = {
  inspect(manifest, paths) {
    const declared = objectRecord(manifest.pi) ? manifest.pi : {};
    const uses = (key: string) => (Array.isArray(declared[key]) && declared[key].length > 0)
      || paths.some(path => path.startsWith(key + '/'));
    if (uses('extensions')) return { runtime: 'pi.extensions' };
    if (uses('themes')) return { convert: 'pi.themes' };
    if (uses('prompts')) return { convert: 'pi.prompts' };
    return {};
  },
};
const harness: CompatibilityAdapter = {
  inspect(manifest, paths) {
    const dsh = manifest.dsh;
    if (objectRecord(dsh) && objectRecord(dsh.bundle) && dsh.bundle.patch) return { runtime: 'dsh.bundle.patch' };
    if (paths.includes('cordis.patch.yml')) return { runtime: 'cordis.patch.yml' };
    if (objectRecord(dsh) && dsh.bundle) return { convert: 'dsh.bundle' };
    return {};
  },
};

function standaloneSkill(file: SourceFile, files: SourceFile[]) {
  if (!file.text.trim()) return false;
  // A single-file export cannot bring along scripts, linked references or assets.
  const folder = file.path.slice(0, -'SKILL.md'.length);
  if (folder && files.some(other => other !== file && other.path.startsWith(folder))) return false;
  if (/(?:\]\((?!https?:|#)|\b(?:scripts|assets|references)\/|\.\.\/|(?:^|\n)(?:hooks|allowed-tools|context|agent):)/im.test(file.text)) return false;
  const body = file.text.trim();
  return !body.startsWith('---') || /^---\r?\n[\s\S]*?\r?\n---\r?\n\s*\S/.test(body);
}

export function assessPluginFiles(files: SourceFile[], partial: boolean): Pick<PluginAssessment, 'level' | 'reasons' | 'portableSkills'> {
  const paths = files.map(file => file.path);
  const pkg = files.find(file => file.path === 'package.json');
  let manifest: unknown = {};
  if (pkg) {
    try { manifest = JSON.parse(pkg.text); } catch { manifest = null; }
  }
  if (!objectRecord(manifest)) return { level: 'unknown', reasons: ['package.json'], portableSkills: [] };
  const evidence = [pi, harness].map(adapter => adapter.inspect(manifest, paths));
  const runtime = evidence.flatMap(hit => hit.runtime ?? []);
  const convert = evidence.flatMap(hit => hit.convert ?? []);
  const skills = files.filter(file => /(^|\/)SKILL\.md$/.test(file.path));
  const portableSkills = partial ? [] : skills.filter(file => standaloneSkill(file, files));
  const reasons = [...runtime, ...convert];
  if (skills.length) reasons.push('SKILL.md');
  const code = paths.find(path => /\.(?:[cm]?[jt]sx?|sh|py|wasm)$/i.test(path));
  if (!runtime.length && code) reasons.push(code);
  const onlyGuidance = paths.every(path => /(^|\/)(?:SKILL\.md|package\.json|(?:readme|notice|license|licence|copying)(?:\..*)?)$/i.test(path))
    && !manifest.main && !manifest.exports && !manifest.bin && !manifest.scripts && !manifest.dependencies;
  const level = runtime.length ? 'rewrite'
    : portableSkills.length && portableSkills.length === skills.length && onlyGuidance && !convert.length ? 'portable'
    : skills.length || convert.length || code ? 'adapt' : 'unknown';
  return { level, reasons, portableSkills };
}

export async function inspectExternalPlugin(entry: ExternalListing, signal: AbortSignal): Promise<PluginAssessment> {
  if (!entry.download) throw new Error('Plugin source unavailable.');
  const { revision, files, partial } = await downloadPluginSource(entry.download, signal);
  const result = assessPluginFiles(files, partial);
  const snapshot = JSON.stringify({
    catalog: entry.source, id: entry.id, source: entry.download, revision, license: entry.license,
    partial, level: result.level, reasons: result.reasons, files,
  }, null, 2);
  return { ...result, snapshot, revision, files: files.length, partial };
}
