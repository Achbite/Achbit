// TCR: .task-artifacts/T-072-Release_0_8_3-20261212/external-source.md
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { loadGuiModule } from './gui-projection-contract.mjs';

const revision = 'a'.repeat(40), root = 'b'.repeat(40);
const github = { kind: 'github', repo: 'example/tools' };
const npm = { kind: 'npm', name: '@team/echo', version: '1.2.3-beta.1' };
const tarball = 'https://registry.npmjs.org/@team/echo/-/echo-1.2.3-beta.1.tgz';
const signal = new AbortController().signal;
const load = async t => (await loadGuiModule(t, '/src/services/externalPluginSource.ts')).downloadPluginSource;

function mock(t, handle) {
  return t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(init.credentials, 'omit');
    assert.equal(init.redirect, 'error');
    assert.equal(init.referrerPolicy, 'no-referrer');
    assert.equal(new Headers(init.headers).has('Authorization'), false);
    assert.equal(init.method ?? 'GET', 'GET');
    return handle(url, init.signal);
  });
}

const blob = (path, size) => ({ path, size, type: 'blob', mode: '100644' });
const commit = () => Response.json({ sha: revision, commit: { tree: { sha: root } } });
const tree = (entries, truncated = false) => Response.json({ sha: root, tree: entries, truncated });

test('GitHub pins one commit, limits the subtree and ignores links, binary content and neighboring plugins', async t => {
  const read = await load(t);
  const files = new Map([['SKILL.md', '测试'], ['src/code a.ts', 'code'], ['broken.js', new Uint8Array([255])], ['bin.py', '\x00']]);
  const api = 'https://api.github.com/repos/example/tools';
  const calls = mock(t, url => {
    if (url === api + '/commits/feature%2Fa') return commit();
    const level = 'c'.repeat(40), sub = 'd'.repeat(40);
    const directory = (path, sha) => ({ path, sha, type: 'tree', mode: '040000' });
    if (url === api + '/git/trees/' + root) return tree([directory('plugins', level)]);
    if (url === api + '/git/trees/' + level) return Response.json({ sha: level, tree: [directory('ten', root), directory('t', sub)] });
    if (url === api + '/git/trees/' + sub + '?recursive=1') return Response.json({ sha: sub, truncated: false, tree: [
      { path: 'src', type: 'tree' }, { ...blob('link.ts', 1), mode: '120000' },
      ...Array.from(files, ([path, data]) => blob(path, Buffer.byteLength(data))),
    ] });
    const prefix = 'https://raw.githubusercontent.com/example/tools/' + revision + '/plugins/t/';
    assert.ok(url.startsWith(prefix));
    const key = decodeURIComponent(url.slice(prefix.length));
    assert.ok(files.has(key));
    return new Response(files.get(key));
  });
  const result = await read({ ...github, path: 'plugins/t', ref: 'feature/a' }, signal);
  assert.deepEqual(result, { revision, partial: true, files: [
    { path: 'SKILL.md', text: '测试' }, { path: 'src/code a.ts', text: 'code' },
  ] });
  assert.equal(calls.mock.callCount(), 8);
});

test('GitHub respects UTF-8 and file count budgets before downloading bodies, and reports tree truncation', async t => {
  const read = await load(t);
  const skill = '中'.repeat(170_666);
  let entries = [blob('b.ts', 3), blob('a.ts', 2), blob('SKILL.md', Buffer.byteLength(skill)), blob('large.md', 512001)];
  let truncated = false;
  const fetch = mock(t, url => {
    if (url.endsWith('/commits/HEAD')) return commit();
    if (url.includes('/git/trees/')) return tree(entries, truncated);
    return new Response(url.endsWith('SKILL.md') ? skill : 'ok');
  });
  const first = await read(github, signal);
  assert.deepEqual(first.files.map(file => file.path), ['SKILL.md', 'a.ts']);
  assert.equal(first.files.reduce((sum, file) => sum + Buffer.byteLength(file.text), 0), 500 * 1024);
  assert.equal(first.partial, true);
  assert.equal(fetch.mock.callCount(), 4);
  entries = Array.from({ length: 50 }, (_, i) => blob(i + '.ts', 2)).concat(blob('package.json', 2), blob('cordis.yml', 2));
  const second = await read(github, signal);
  assert.equal(second.files.length, 32);
  assert.deepEqual(second.files.slice(0, 2).map(file => file.path), ['package.json', 'cordis.yml']);
  assert.equal(second.partial, true);
  entries = [blob('index.ts', 2)];
  assert.equal((await read(github, signal)).partial, false);
  truncated = true;
  assert.equal((await read(github, signal)).partial, true);
});

test('invalid locations and floating npm tags never reach the network', async t => {
  const read = await load(t);
  const request = mock(t, () => assert.fail('unexpected request'));
  for (const source of [
    { ...github, repo: 'bad/..' }, { ...github, repo: 'evil.example/x?a' }, { ...github, ref: '../branch' },
    ...['../bad', '/plugin', 'a//b', 'x/%2e%2e', 'a\\b', 'a/b\n'].map(path => ({ ...github, path })),
    { ...npm, name: '@team/..' }, { ...npm, name: 'docs%2f..' }, { ...npm, version: 'latest' }, { ...npm, version: '^1.2.3' },
  ]) await assert.rejects(read(source, signal), /Invalid|fixed/);
  assert.equal(request.mock.callCount(), 0);
});

test('tree traversal, duplicate entries, inconsistent revisions, HTTP errors and file size mismatches fail closed', async t => {
  const read = await load(t);
  let answer;
  mock(t, url => url.endsWith('/commits/HEAD') ? commit() : url.includes('/git/trees/') ? answer : new Response('abc'));
  for (const [response, pattern] of [
    [tree([blob('../index.ts', 3)]), /path/], [tree([blob('index.ts', 3), blob('index.ts', 3)]), /Duplicate/],
    [Response.json({ sha: revision, tree: [] }), /tree/], [new Response('', { status: 302 }), /302/],
    [tree([blob('index.ts', 2)]), /exceeds/], [tree([blob('index.ts', 4)]), /length/],
    [tree([blob('logo.png', 3)]), /No supported/],
  ]) {
    answer = response;
    await assert.rejects(read(github, signal), pattern);
  }
});

function member(path, content, type = '0') {
  const data = Buffer.from(content), header = Buffer.alloc(512);
  header.write(path);
  header.write(data.length.toString(8).padStart(11, '0'), 124);
  header.fill(32, 148, 156);
  header.write(type, 156);
  header.write('ustar\0' + '00', 257);
  const sum = header.reduce((total, byte) => total + byte, 0);
  header.write(sum.toString(8).padStart(6, '0') + '\0 ', 148);
  return Buffer.concat([header, data, Buffer.alloc((512 - data.length % 512) % 512)]);
}
const manifest = member('package/package.json', JSON.stringify({ name: npm.name, version: npm.version, pi: { extensions: ['./index.ts'] } }));
const archive = (...entries) => gzipSync(Buffer.concat([...entries, Buffer.alloc(1024)]));
const integrity = data => 'sha512-' + createHash('sha512').update(data).digest('base64');

function registry(t, config) {
  return mock(t, url => {
    if (url === tarball) return new Response(config.bytes);
    assert.equal(url, 'https://registry.npmjs.org/%40team%2Fecho/1.2.3-beta.1');
    return Response.json({ name: npm.name, version: npm.version,
      dist: { tarball, integrity: integrity(config.bytes), ...config.dist }, ...config.pkg });
  });
}

test('one-shot source reads finish and preserve size errors when WebKit cannot unlock a reader', async t => {
  const read = await load(t), config = { bytes: archive(manifest) };
  registry(t, config);
  // A synchronous hang in WebKit cannot be interrupted by the download timeout.
  t.mock.method(ReadableStreamDefaultReader.prototype, 'releaseLock', () => assert.fail('WebKit reader lock re-entry'));
  assert.equal((await read(npm, signal)).revision, npm.version);
  config.bytes = Buffer.alloc(4 * 1024 * 1024 + 1);
  await assert.rejects(read(npm, signal), /exceeds/);
});

test('npm validates the exact registry package, digest and embedded identity, and returns text only', async t => {
  const read = await load(t);
  const bytes = archive(member('package/', '', '5'), member('package/index.ts', 'throw new Error("never execute")'), manifest,
    member('package/README.md', 'Hello'), member('package/dependency.patch', 'diff --git'), member('package/LICENSE', 'MIT'));
  registry(t, { bytes });
  const snapshot = await read(npm, signal);
  assert.equal(snapshot.revision, npm.version);
  assert.equal(snapshot.partial, false);
  assert.deepEqual(snapshot.files.map(file => file.path), ['package.json', 'dependency.patch', 'LICENSE', 'README.md', 'index.ts']);
  assert.equal(snapshot.files.at(-1).text, 'throw new Error("never execute")');
});

test('an untrusted tarball location, missing SHA-512 or spoofed metadata cannot start a tarball request', async t => {
  const read = await load(t), config = { bytes: archive(manifest) };
  const request = registry(t, config);
  for (const pkg of [{ name: 'other' }, { version: '1.2.3' }]) {
    config.pkg = pkg;
    await assert.rejects(read(npm, signal), /identity/);
  }
  config.pkg = {};
  for (const dist of [{ tarball: 'https://example.org/p.tgz' }, { tarball: tarball + '?secret' }, { integrity: 'sha1-weak' }]) {
    config.dist = dist;
    await assert.rejects(read(npm, signal), /URL|SHA-512/);
  }
  assert.equal(request.mock.callCount(), 5);
  config.dist = { integrity: integrity(Buffer.from('different')) };
  await assert.rejects(read(npm, signal), /integrity mismatch/);
});

test('npm rejects unsafe archive shapes, mismatched inner package, corruption, compression and expansion over budget', async t => {
  const read = await load(t), config = {};
  registry(t, config);
  const corrupt = Buffer.from(manifest); corrupt[0] ^= 1;
  for (const [bytes, pattern] of [
    [archive(member('package/package.json', '{"name":"other","version":"1.2.3"}')), /identity/],
    [archive(member('package/index.ts', 'code')), /package.json/], [archive(manifest, manifest), /Duplicate/],
    [archive(manifest, member('package/../bad.ts', 'code')), /path/],
    [archive(manifest, member('outside/script.ts', 'code')), /path/],
    ...['1', '2', 'x', 'L'].map(type => [archive(manifest, member('package/link.ts', '', type)), /Unsupported/]),
    [archive(corrupt), /checksum/], [gzipSync(manifest), /trailer/], [gzipSync(Buffer.from('oops')), /Truncated/],
    [Buffer.alloc(4 * 1024 * 1024 + 1), /exceeds/], [gzipSync(Buffer.alloc(16 * 1024 * 1024 + 1)), /exceeds/],
  ]) {
    config.bytes = bytes;
    await assert.rejects(read(npm, signal), pattern);
  }
});

test('owner cancellation stops stalled response bodies and prevents subsequent requests', async t => {
  const read = await load(t), owner = new AbortController();
  let cancelled = false;
  const calls = mock(t, () => new Response(new ReadableStream({ cancel() { cancelled = true; } })));
  const pending = read(github, owner.signal);
  await new Promise(resolve => setImmediate(resolve));
  owner.abort(new DOMException('Closed', 'AbortError'));
  await assert.rejects(pending, error => error === owner.signal.reason);
  await assert.rejects(read(github, owner.signal), error => error === owner.signal.reason);
  assert.equal(cancelled, true);
  assert.equal(calls.mock.callCount(), 1);
});

test('one deadline covers anonymous requests and body reads', async t => {
  const read = await load(t);
  mock(t, () => new Response(new ReadableStream()));
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pending = read(npm, signal);
  await new Promise(resolve => setImmediate(resolve));
  t.mock.timers.runAll();
  await assert.rejects(pending, /timed out/);
});
