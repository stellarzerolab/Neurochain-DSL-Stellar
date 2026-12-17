import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readRun, renderReport, runChecks } from './demo.mjs';

const stdout = runChecks();

test('the real Rust output renders eight cases and one successful SDK transfer', () => {
  const { tx, plan } = readRun(stdout);
  assert.equal(tx, 'fdb5cafde4515678fb4444cd9026cb6b94b3cc2e3c3422caa0269f97030026f4');
  assert.equal(plan, 'e1ea89fdda4a435f0d0dd21b730ed409685d91e4974eb26962f83512c83cd285');
  const html = renderReport(stdout.replace(/\r?\n/g, '\r\n'), new Date().toISOString());
  assert.equal(html.match(/<details class="case">/g)?.length, 8);
  assert.equal(html.match(/class="paid"/g)?.length, 1);
  assert.ok(html.includes('https://stellar.expert/explorer/testnet/tx/' + tx));
  assert.ok(html.includes(plan));
  assert.doesNotMatch(html, /\{\{|<script|<iframe|<link /i);
});

test('the report requires both tests, the tamper check, rollback, replay and exact balances', () => {
  for (const fragment of [
    'full_orbit::recorded_transfer_and_approval_share_one_operation stdout',
    'transfer::exact_owner_approval_transfers_once_and_rolls_back_on_token_failure stdout',
    '2 passed', 'InvalidAttestation', 'Only 4 tokens available', 'Reuse approval',
    'After SDK restoration', 'Alice 0 -> 5', 'Testnet capture', 'Groth16 verified',
  ]) {
    assert.throws(() => readRun(stdout.replace(fragment, 'missing')), Error, fragment);
  }
  assert.throws(() => readRun('test result: ok. 0 passed; 0 failed; 0 ignored;'));
});

test('a repeated success line cannot stand in for a single transfer', () => {
  const success = stdout.split(/\r?\n/).find(line => line.includes('transferred 5 to Alice once'));
  assert.ok(success);
  assert.throws(() => readRun(success + '\n' + stdout), /duplicate/);
});
