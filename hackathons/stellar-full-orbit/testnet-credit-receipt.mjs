import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

export function verifyCreditReceipt(receipt, order, prepared) {
  const { settlement, delivery, storedCredits } = receipt;
  assert.equal(settlement.transactionHash, 'ea89bf7901e456ba77a064e966d8d81369cc15ef7d8fe15e5f4c772f7a219792');
  assert.equal(settlement.ledger, 6334061);
  assert.equal(settlement.status, 'observed');
  assert.equal(settlement.outcome, 'succeeded');
  assert.equal(receipt.network, order.network);
  assert.equal(receipt.payer, order.payer);
  assert.equal(receipt.asset, order.asset);
  assert.equal(receipt.payTo, order.payTo);
  assert.equal(receipt.amount, order.amount);
  assert.equal(receipt.requestDigest, prepared.requestDigest);
  assert.match(receipt.feeChargedStroops, /^[1-9]\d*$/);
  assert.match(receipt.feeBidStroops, /^[1-9]\d*$/);
  assert.ok(BigInt(receipt.feeChargedStroops) <= BigInt(receipt.feeBidStroops));
  assert.ok(BigInt(receipt.feeBidStroops) <= BigInt(order.maxTransactionFeeStroops));

  assert.deepEqual(delivery.access, {
    status: 'authorized', transactionHash: settlement.transactionHash, ledger: settlement.ledger,
  });
  const { requestId, callDigest, resourceKey, argumentsDigest } = prepared.binding;
  assert.deepEqual(delivery.credit, { requestId, callDigest, resourceKey, credits: order.credits });
  assert.deepEqual(storedCredits, [{
    request_id: requestId, call_digest: callDigest, resource_key: resourceKey,
    arguments_digest: argumentsDigest, credits: order.credits,
  }]);
  assert.equal(receipt.wrongResource, 'payment_required');
  assert.equal(receipt.replay, 'access_replay_blocked');
  return receipt;
}

export async function readCreditReceipt() {
  // The full demo has built the facilitator by this point. prepareOrder only runs the offline Rust binding.
  const { order, prepareOrder } = await import('../../services/x402-stellar-facilitator/scripts/prepare-testnet-credit.mjs');
  const receipt = JSON.parse(readFileSync(new URL('testnet-credit-receipt.json', import.meta.url), 'utf8'));
  return verifyCreditReceipt(receipt, order, prepareOrder());
}
