import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { isDeepStrictEqual } from 'node:util';

const require = createRequire(new URL('../../services/x402-stellar-facilitator/package.json', import.meta.url));
const { Account, Asset, Networks, Operation, TransactionBuilder, xdr } = require('@stellar/stellar-sdk');

// Public destinations already used by the payment example and ZK fixture.
const recipient = 'GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P';
const source = 'GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX';
const actionPlan = {
  schema_version: 1,
  actions: [{ kind: 'stellar_payment', to: recipient, amount: '5', asset_code: 'XLM' }],
};

const approvalTime = 100;
const currentPolicy = {
  version: 2,
  profiles: new Map([
    ['ml-dsa-65', ['ml-dsa-65']],
    ['hybrid', ['ed25519', 'ml-dsa-65']],
  ]),
};

function buildUnsigned({ amount = '5', destination = recipient, account = source, fee = '100' } = {}) {
  return new TransactionBuilder(new Account(account, '1'), {
    fee,
    networkPassphrase: Networks.TESTNET,
  })
    .addOperation(Operation.payment({ destination, asset: Asset.native(), amount }))
    .setTimebounds(0, 200)
    .build()
    .toXDR();
}

function paymentHash(plan, envelopeBase64, network) {
  let envelope;
  try {
    envelope = xdr.TransactionEnvelope.fromXDR(envelopeBase64, 'base64');
  } catch {
    return null;
  }
  if (envelope.switch() !== xdr.EnvelopeType.envelopeTypeTx() ||
      envelope.toXDR('base64') !== envelopeBase64) return null;
  const transaction = TransactionBuilder.fromXDR(envelope, network);
  const [action] = plan.actions;
  const [operation] = transaction.operations;
  // This fixture only reviews the native-XLM single-payment shape.
  if (transaction.signatures.length !== 0 || transaction.source !== source ||
      plan.actions.length !== 1 || action.kind !== 'stellar_payment' ||
      action.asset_code !== 'XLM' || action.asset_issuer !== undefined ||
      transaction.operations.length !== 1 || operation.type !== 'payment' ||
      operation.source !== undefined || !operation.asset.isNative() ||
      operation.destination !== action.to || operation.amount !== '5.0000000' ||
      action.amount !== '5') return null;
  return transaction.hash().toString('hex');
}

const candidate = {
  plan: actionPlan,
  envelope: buildUnsigned(),
  network: Networks.TESTNET,
  profile: 'ml-dsa-65',
};

function newApproval(profile = candidate.profile, policyVersion = currentPolicy.version) {
  const digest = paymentHash(actionPlan, candidate.envelope, Networks.TESTNET);
  assert.match(digest, /^[0-9a-f]{64}$/);
  return {
    id: 'fixture-approval-' + profile,
    plan: structuredClone(actionPlan),
    digest,
    network: candidate.network,
    profile,
    policyVersion,
    expiresAt: 150,
  };
}

// Test-only operator approval and verifier results. A match is a local check,
// with single-use state scoped to this test. There is no signing interface.
function review(approval, request, verifiedMethods, consumed, now = approvalTime, policy = currentPolicy) {
  if (!approval) return false;
  const requiredMethods = policy.profiles.get(approval.profile);
  if (!requiredMethods || approval.profile !== request.profile || approval.policyVersion !== policy.version ||
      approval.network !== request.network || now >= approval.expiresAt || consumed.has(approval.id) ||
      !requiredMethods.every(method => verifiedMethods.has(method)) ||
      !isDeepStrictEqual(request.plan, approval.plan)) return false;

  if (paymentHash(request.plan, request.envelope, request.network) !== approval.digest) return false;
  consumed.add(approval.id);
  return true;
}

test('the unsigned 5 XLM transaction matches its separate local approval', () => {
  const payload = xdr.TransactionSignaturePayload.fromXDR(
    TransactionBuilder.fromXDR(candidate.envelope, candidate.network).signatureBase(),
  );
  assert.deepEqual(payload.networkId(), createHash('sha256').update(Networks.TESTNET).digest());
  const approval = newApproval();
  assert.equal(approval.digest, createHash('sha256').update(payload.toXDR()).digest('hex'));
  assert.equal(review(approval, candidate, new Set(['ml-dsa-65']), new Set()), true);
});

for (const [field, changed] of [
  ['amount', { envelope: buildUnsigned({ amount: '50' }) }],
  ['recipient', { envelope: buildUnsigned({ destination: source }) }],
  ['source account', { envelope: buildUnsigned({ account: recipient }) }],
  ['network', { network: Networks.FUTURENET }],
  ['fee', { envelope: buildUnsigned({ fee: '200' }) }],
  ['ActionPlan', { plan: { ...actionPlan, actions: [{ ...actionPlan.actions[0], amount: '50' }] } }],
  ['XDR encoding', { envelope: 'invalid-xdr' }],
]) {
  test('a change to the ' + field + ' cannot use the original approval', () => {
    const approval = newApproval();
    const consumed = new Set();
    assert.equal(review(approval, { ...candidate, ...changed }, new Set(['ml-dsa-65']), consumed), false);
    assert.equal(consumed.size, 0);
  });
}

test('a matching payment and verifier result still require a separate approval', () => {
  assert.equal(review(null, candidate, new Set(['ml-dsa-65']), new Set()), false);
});

test('a successfully reviewed approval is consumed once', () => {
  const approval = newApproval();
  const consumed = new Set();
  assert.equal(review(approval, candidate, new Set(['ml-dsa-65']), consumed), true);
  assert.equal(review(structuredClone(approval), candidate, new Set(['ml-dsa-65']), consumed), false);
});

test('expired approvals and past policy versions are rejected', () => {
  const approval = newApproval();
  assert.equal(review(approval, candidate, new Set(['ml-dsa-65']), new Set(), approval.expiresAt), false);
  assert.equal(review({ ...approval, policyVersion: 1 }, candidate, new Set(['ml-dsa-65']), new Set()), false);
});

test('the legacy standalone Ed25519 profile is denied after retirement', () => {
  const legacyPolicy = { version: 1, profiles: new Map([['ed25519', ['ed25519']]]) };
  const request = { ...candidate, profile: 'ed25519' };
  const methods = new Set(['ed25519']);
  assert.equal(review(newApproval('ed25519', 1), request, methods, new Set(), approvalTime, legacyPolicy), true);
  assert.equal(review(newApproval('ed25519', 1), request, methods, new Set()), false);
  assert.equal(review(newApproval('ed25519'), request, methods, new Set()), false);
});

test('an unrecognized protection profile cannot be approved', () => {
  const approval = newApproval('unknown');
  assert.equal(review(approval, { ...candidate, profile: 'unknown' }, new Set(['unknown']), new Set()), false);
});

test('the agent cannot change the approved protection profile', () => {
  assert.equal(review(newApproval('hybrid'), candidate, new Set(['ml-dsa-65']), new Set()), false);
});

test('the hybrid profile requires both trusted verification results', () => {
  const hybrid = { ...candidate, profile: 'hybrid' };
  const approval = newApproval('hybrid');
  const consumed = new Set();
  assert.equal(review(approval, hybrid, new Set(['ed25519']), consumed), false);
  assert.equal(review(approval, hybrid, new Set(['ml-dsa-65']), consumed), false);
  assert.equal(review(approval, hybrid, new Set(['ed25519', 'ml-dsa-65']), consumed), true);
});

// The passphrase and results model reads from an operator-configured RPC.
// The caller authenticates the source. This test harness has no transport.
function paymentOutcome(approval, consumed, passphrase, results) {
  const unknown = 'outcome_unknown';
  if (!consumed.has(approval.id) || passphrase !== approval.network ||
      !Array.isArray(results) || results.length !== 1) return unknown;
  const [record] = results;
  if (!record || (record.status !== 'SUCCESS' && record.status !== 'FAILED') ||
      record.txHash !== approval.digest || record.feeBump !== false ||
      ![record.oldestLedger, record.ledger, record.latestLedger].every(
        ledger => Number.isInteger(ledger) && ledger > 0 && ledger <= 0xffffffff,
      ) || record.ledger < record.oldestLedger || record.ledger > record.latestLedger ||
      typeof record.envelopeXdr !== 'string' || typeof record.resultXdr !== 'string') return unknown;

  try {
    const envelope = xdr.TransactionEnvelope.fromXDR(record.envelopeXdr, 'base64');
    const result = xdr.TransactionResult.fromXDR(record.resultXdr, 'base64');
    if (envelope.switch() !== xdr.EnvelopeType.envelopeTypeTx() ||
        envelope.toXDR('base64') !== record.envelopeXdr ||
        result.toXDR('base64') !== record.resultXdr ||
        TransactionBuilder.fromXDR(envelope, approval.network).hash().toString('hex') !== approval.digest) return unknown;

    const transactionResult = result.result();
    const expectedCode = record.status === 'SUCCESS' ? 'txSuccess' : 'txFailed';
    if (transactionResult.switch().name !== expectedCode) return unknown;
    const operations = transactionResult.results();
    if (operations.length !== 1 || operations[0].switch().name !== 'opInner' ||
        operations[0].tr().switch().name !== 'payment') return unknown;
    const paymentSucceeded = operations[0].tr().paymentResult().switch().name === 'paymentSuccess';
    if (paymentSucceeded !== (record.status === 'SUCCESS')) return unknown;
    return paymentSucceeded ? 'succeeded' : 'failed';
  } catch {
    return unknown;
  }
}

function paymentResultXdr(succeeded) {
  const result = succeeded ? xdr.PaymentResult.paymentSuccess() : xdr.PaymentResult.paymentUnderfunded();
  const operation = xdr.OperationResult.opInner(xdr.OperationResultTr.payment(result));
  return new xdr.TransactionResult({
    feeCharged: xdr.Int64.fromString('100'),
    result: succeeded ? xdr.TransactionResultResult.txSuccess([operation]) : xdr.TransactionResultResult.txFailed([operation]),
    ext: new xdr.TransactionResultExt(0),
  }).toXDR('base64');
}

test('the reserved Stellar hash resolves matching ledger evidence without reopening approval', async t => {
  const approval = newApproval();
  const fixture = {
    status: 'SUCCESS',
    txHash: approval.digest,
    feeBump: false,
    oldestLedger: 10,
    ledger: 11,
    latestLedger: 12,
    envelopeXdr: candidate.envelope,
    resultXdr: paymentResultXdr(true),
  };
  const failure = { ...fixture, status: 'FAILED', resultXdr: paymentResultXdr(false) };
  const methods = new Set(['ml-dsa-65']);
  assert.equal(paymentOutcome(approval, new Set(), approval.network, [fixture]), 'outcome_unknown');
  const cases = [
    { name: 'confirmed success', results: [fixture], expected: 'succeeded' },
    { name: 'confirmed failure', results: [failure], expected: 'failed' },
    { name: 'not found in retained history', results: [{ status: 'NOT_FOUND' }] },
    { name: 'wrong network', passphrase: Networks.FUTURENET, results: [fixture] },
    { name: 'wrong returned hash', results: [{ ...fixture, txHash: '0'.repeat(64) }] },
    { name: 'different envelope with the right claimed hash', results: [{ ...fixture, envelopeXdr: buildUnsigned({ fee: '200' }) }] },
    { name: 'result code contradicts status', results: [{ ...failure, resultXdr: fixture.resultXdr }] },
    { name: 'missing ledger number', results: [{ ...fixture, ledger: undefined }] },
    { name: 'ledger outside reported history', results: [{ ...fixture, ledger: 13 }] },
    { name: 'fee-bump status outside the fixture scope', results: [{ ...fixture, feeBump: true }] },
    { name: 'malformed result XDR', results: [{ ...fixture, resultXdr: 'invalid' }] },
    { name: 'conflicting source results', results: [fixture, failure] },
  ];
  for (const { name, passphrase = approval.network, results, expected = 'outcome_unknown' } of cases) {
    await t.test(name, () => {
      const consumed = new Set();
      assert.equal(review(approval, candidate, methods, consumed), true);
      assert.equal(paymentOutcome(approval, consumed, passphrase, results), expected);
      assert.equal(review(approval, candidate, methods, consumed), false);
      assert.deepEqual([...consumed], [approval.id]);
    });
  }
});
