// macOS local builds use the same PKCS#8 and SPKI formats as OpenSSL.
const { generateKeyPairSync, sign, verify } = require('node:crypto')
const { readFileSync, writeFileSync } = require('node:fs')
const [, , operation, key, message, signature] = process.argv
if (operation === 'keypair') {
  const pair = generateKeyPairSync('ed25519')
  writeFileSync(key, pair.privateKey.export({ type: 'pkcs8', format: 'pem' }), { mode: 0o600, flag: 'wx' })
  process.stdout.write(pair.publicKey.export({ type: 'spki', format: 'der' }))
} else if (operation === 'sign') {
  process.stdout.write(sign(null, readFileSync(message), readFileSync(key)))
} else if (operation === 'verify') {
  const publicKey = { key: readFileSync(key), type: 'spki', format: 'der' }
  const valid = verify(null, readFileSync(message), publicKey, readFileSync(signature))
  process.stdout.write(valid ? 'valid' : 'invalid')
} else {
  throw new Error('Unknown Ed25519 operation')
}
