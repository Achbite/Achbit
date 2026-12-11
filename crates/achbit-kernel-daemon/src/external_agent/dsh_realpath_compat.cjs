'use strict';
// The installed DSH bundle calls realpath during boot. The Host pins and
// supplies this installation root. Windows may deny its DOS volume name in
// LPAC even though each ordinary entry is readable.
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const path = require('node:path');
const { fileURLToPath } = require('node:url');
const { syncBuiltinESMExports } = require('node:module');
const packageRoot = process.env.ACHBIT_DSH_PACKAGE_ROOT;
const configRoots = [packageRoot, process.env.DSH_HOME, process.env.TEMP].filter(Boolean);

function fallback(input, options, error) {
  if (error.code !== 'EPERM' && error.code !== 'EACCES') throw error;
  const name = input instanceof URL ? fileURLToPath(input)
    : Buffer.isBuffer(input) ? input.toString('utf8') : input;
  if (typeof name !== 'string' || !path.isAbsolute(name) || name.split(/[\\/]/).includes('..')) throw error;
  const absolute = path.resolve(name);
  const root = configRoots.find(dir => {
    const relative = path.relative(dir, absolute);
    return !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith('..' + path.sep);
  });
  if (!root) throw error;
  let current = absolute;
  for (;;) {
    const entry = fs.lstatSync(current);
    if (entry.isSymbolicLink() || !(entry.isFile() || entry.isDirectory())) throw error;
    if (path.relative(root, current) === '') break;
    current = path.dirname(current);
  }
  const encoding = typeof options === 'string' ? options : options?.encoding;
  const bytes = Buffer.from(absolute);
  return encoding === 'buffer' ? bytes : bytes.toString(encoding || 'utf8');
}

function wrap(original) {
  return function (input, options) {
    try { return original(input, options); }
    catch (error) { return fallback(input, options, error); }
  };
}

const original = fs.realpathSync;
fs.realpathSync = wrap(original);
fs.realpathSync.native = wrap(original.native);
const realpath = fsp.realpath;
fsp.realpath = async function (input, options) {
  try { return await realpath(input, options); }
  catch (error) { return fallback(input, options, error); }
};
syncBuiltinESMExports();
