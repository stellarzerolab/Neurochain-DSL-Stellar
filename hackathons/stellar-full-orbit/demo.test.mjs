import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readChain, readRun, renderReport, runChecks, runFullOrbitChain } from './demo.mjs';

const stdout = runChecks();
const chainStdout = runFullOrbitChain();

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

test('one report includes the actual bound offline Bazaar and x402 chain', () => {
  const chain = readChain(chainStdout);
  assert.equal(chain.proofPlanHash, 'e6cf4033bdaa406df5a74ba0d8c12824b610f5af3a6e24e7d7a72d940108416f');
  assert.equal(chain.policyCommitment, 'af95bec2960530e649456bec8150372f07225ff8a46a0db19464a33fb70a27d6');
  assert.equal(chain.grants, 1);
  assert.equal(chain.deliveries, 1);
  assert.equal(chain.localCredit.callDigest, chain.callDigest);
  assert.equal(chain.correct, 'service_call_authorized');
  assert.equal(chain.replay, 'access_replay_blocked');
  const html = renderReport(stdout, new Date().toISOString(), chainStdout);
  for (const fragment of ['One paid Bazaar request', 'Deterministic policy', 'Groth16 + owner approval', 'x402 exact', 'Delivered once', chain.callDigest, chain.paymentRequestDigest, chain.proofPlanHash]) {
    assert.ok(html.includes(fragment), fragment);
  }
  assert.doesNotMatch(html, /\{\{|<script|<iframe|<link /i);
});

test('chain report rejects missing, duplicate or unsafe evidence', () => {
  const chain = readChain(chainStdout);
  assert.throws(() => readChain(''), /exactly one/);
  assert.throws(() => readChain(chainStdout + '\n' + chainStdout), /exactly one/);
  for (const change of [
    { grants: 2 }, { deliveries: 0 }, { deliveries: 2 }, { localCredit: null },
    { localCredit: { ...chain.localCredit, callDigest: chain.otherCallDigest } },
    { networkCalls: 1 }, { exactVerify: 'rejected' },
    { wrongResource: 'service_call_authorized' }, { replay: 'service_call_authorized' },
    { otherCallDigest: chain.callDigest }, { policyCommitment: '<script>' }, { approvalUsed: false },
  ]) {
    assert.throws(() => readChain('FULL_ORBIT_CHAIN ' + JSON.stringify({ ...chain, ...change })));
  }
});
