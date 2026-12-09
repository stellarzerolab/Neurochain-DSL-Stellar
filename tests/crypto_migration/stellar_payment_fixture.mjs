import { createRequire } from 'node:module';

const require = createRequire(new URL('../../services/x402-stellar-facilitator/package.json', import.meta.url));
const sdk = require('@stellar/stellar-sdk');
const { Account, Asset, Operation } = sdk;
export const { Networks, TransactionBuilder, xdr } = sdk;

// Public destinations already used by the payment example and ZK fixture.
export const recipient = 'GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P';
export const source = 'GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX';
export const actionPlan = {
  schema_version: 1,
  actions: [{ kind: 'stellar_payment', to: recipient, amount: '5', asset_code: 'XLM' }],
};

export function buildUnsigned({
  amount = '5', destination = recipient, account = source, fee = '100', sourceSequence = '1',
} = {}) {
  return new TransactionBuilder(new Account(account, sourceSequence), {
    fee,
    networkPassphrase: Networks.TESTNET,
  })
    .addOperation(Operation.payment({ destination, asset: Asset.native(), amount }))
    .setTimebounds(0, 200)
    .build()
    .toXDR();
}

export function paymentHash(plan, envelopeBase64, network) {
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

export const candidate = {
  plan: actionPlan,
  envelope: buildUnsigned(),
  network: Networks.TESTNET,
  profile: 'ml-dsa-65',
};

// The passphrase and results model reads from an operator-configured RPC.
// The caller authenticates the source. This test harness has no transport.
export function paymentOutcome({ network, transactionId }, passphrase, results) {
  const unknown = 'outcome_unknown';
  if (passphrase !== network ||
      !Array.isArray(results) || results.length !== 1) return unknown;
  const [record] = results;
  if (!record || (record.status !== 'SUCCESS' && record.status !== 'FAILED') ||
      record.txHash !== transactionId || record.feeBump !== false ||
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
        TransactionBuilder.fromXDR(envelope, network).hash().toString('hex') !== transactionId) return unknown;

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

export function paymentResultXdr(succeeded) {
  const result = succeeded ? xdr.PaymentResult.paymentSuccess() : xdr.PaymentResult.paymentUnderfunded();
  const operation = xdr.OperationResult.opInner(xdr.OperationResultTr.payment(result));
  return new xdr.TransactionResult({
    feeCharged: xdr.Int64.fromString('100'),
    result: succeeded ? xdr.TransactionResultResult.txSuccess([operation]) : xdr.TransactionResultResult.txFailed([operation]),
    ext: new xdr.TransactionResultExt(0),
  }).toXDR('base64');
}
