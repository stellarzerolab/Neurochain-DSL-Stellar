import assert from 'node:assert/strict';
import { createPublicKey, verify } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const fixture = JSON.parse(readFileSync(new URL('./ml-dsa-65-acvp-tc32.json', import.meta.url), 'utf8'));

assert.deepEqual(
  Object.keys(fixture).sort(),
  ['algorithm', 'caseId', 'context', 'groupId', 'message', 'publicKey', 'signature', 'upstreamCommit'],
);
assert.equal(fixture.algorithm, 'ML-DSA-65');
assert.equal(fixture.groupId, 3);
assert.equal(fixture.caseId, 32);
assert.match(fixture.upstreamCommit, /^[0-9a-f]{40}$/);

function fixtureBytes(field, length) {
  const value = fixture[field];
  const bytes = Buffer.from(value, 'base64');
  assert.equal(bytes.length, length, field);
  assert.equal(bytes.toString('base64'), value, field);
  return bytes;
}

const key = createPublicKey({
  key: fixtureBytes('publicKey', 1952),
  format: 'raw-public',
  asymmetricKeyType: 'ml-dsa-65',
});
assert.equal(key.asymmetricKeyType, 'ml-dsa-65');

const message = fixtureBytes('message', 1);
const context = fixtureBytes('context', 217);
const signature = fixtureBytes('signature', 3309);

function changed(bytes) {
  const copy = Buffer.from(bytes);
  copy[0] ^= 1;
  return copy;
}

test('verifies the published NIST ML-DSA-65 signature', () => {
  assert.equal(verify(null, message, { key, context }, signature), true);
});

test('rejects a changed message', () => {
  assert.equal(verify(null, changed(message), { key, context }, signature), false);
});

test('rejects a changed or missing context', () => {
  assert.equal(verify(null, message, { key, context: changed(context) }, signature), false);
  assert.equal(verify(null, message, key, signature), false);
});

test('rejects a changed signature', () => {
  assert.equal(verify(null, message, { key, context }, changed(signature)), false);
});
