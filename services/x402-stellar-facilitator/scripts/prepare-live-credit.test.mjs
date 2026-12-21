import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";
import { Address, StrKey, nativeToScVal, xdr } from "@stellar/stellar-sdk";
import { OfflineStellarExactClient } from "../dist/src/offline-stellar-exact-client.js";
import { OfflineSettlementJournal } from "../dist/src/offline-settlement-journal.js";
import { checkLivePaymentOffer, inspectLiveTestnetCreditOrder, order, prepareLiveCreditOrder, prepareLiveCreditProofInput, withinCap } from "./prepare-testnet-credit.mjs";

async function unsignedPayload(prepared) {
  const { payer, payTo, amount, asset, network } = prepared.order;
  const transfer = new xdr.InvokeContractArgs({
    contractAddress: Address.fromString(asset).toScAddress(),
    functionName: "transfer",
    args: [
      Address.fromString(payer).toScVal(),
      Address.fromString(payTo).toScVal(),
      nativeToScVal(BigInt(amount), { type: "i128" }),
    ],
  });
  const entry = new xdr.SorobanAuthorizationEntry({
    credentials: xdr.SorobanCredentials.sorobanCredentialsAddress(new xdr.SorobanAddressCredentials({
      address: Address.fromString(payer).toScAddress(),
      nonce: xdr.Int64.fromString("1"),
      signatureExpirationLedger: 0,
      signature: xdr.ScVal.scvVoid(),
    })),
    rootInvocation: new xdr.SorobanAuthorizedInvocation({
      function: xdr.SorobanAuthorizedFunction.sorobanAuthorizedFunctionTypeContractFn(transfer),
      subInvocations: [],
    }),
  });
  const adapter = new OfflineStellarExactClient({
    approved: { payer, payTo, amount, asset, network, expiresAtLedger: 70 },
    ledger: 42,
    unsignedAuthEntryXdr: entry.toXDR("base64"),
    // Opaque test bytes exercise payload binding only. This test makes no
    // claim of Groth16 verification for these prospective payer addresses.
    seal: Buffer.from([1]),
    journal: Buffer.from([2]),
  });
  const accepted = prepared.offer.accepts[0];
  return { ...await adapter.createPaymentPayload(2, accepted), accepted, resource: prepared.offer.resource };
}

test("two prospective live runs use distinct payers, orders and recorded receipts", async () => {
  const first = prepareLiveCreditOrder("00000000-0000-4000-8000-000000000001", "11".repeat(32));
  const second = prepareLiveCreditOrder("00000000-0000-4000-8000-000000000002", "22".repeat(32));
  const duplicateSlot = prepareLiveCreditOrder("00000000-0000-4000-8000-000000000003", "11".repeat(32));
  assert.throws(() => prepareLiveCreditOrder("00000000-0000-4000-8000-000000000004", order.payerSalt), /historical/);
  assert.throws(() => prepareLiveCreditOrder("invalid", "33".repeat(32)));
  assert.notEqual(first.order.payer, second.order.payer);
  assert.notEqual(first.order.requestId, second.order.requestId);
  assert.notEqual(first.binding.callDigest, second.binding.callDigest);
  assert.notEqual(first.requestDigest, second.requestDigest);
  assert.equal(first.reservation.paymentRequestDigest, duplicateSlot.reservation.paymentRequestDigest);
  assert.ok(!("proofJournalDigest" in first.order));
  assert.ok(!("expectedRequestDigest" in first.order));

  const firstInput = prepareLiveCreditProofInput(first, "31".repeat(32), "41".repeat(32));
  const secondInput = prepareLiveCreditProofInput(second, "32".repeat(32), "42".repeat(32));
  assert.equal(firstInput.action_plan.contract_id, first.order.payer);
  assert.deepEqual(firstInput.private_policy.allowed_contracts, [first.order.payer]);
  assert.deepEqual(secondInput.private_policy.allowed_contracts, [second.order.payer]);
  assert.notEqual(firstInput.audit_nonce_hex, secondInput.audit_nonce_hex);

  const firstPayload = await unsignedPayload(first);
  const secondPayload = await unsignedPayload(second);
  checkLivePaymentOffer(firstPayload, first);
  checkLivePaymentOffer(secondPayload, second);
  assert.throws(() => checkLivePaymentOffer(firstPayload, second), /transfer differs/);
  assert.throws(() => checkLivePaymentOffer(secondPayload, first), /transfer differs/);
  assert.throws(() => checkLivePaymentOffer({
    ...firstPayload, accepted: { ...firstPayload.accepted, amount: "60000000" },
  }, first));
  assert.throws(() => checkLivePaymentOffer(firstPayload, {
    ...first, order: { ...first.order, requestId: second.order.requestId },
  }));
  assert.throws(() => checkLivePaymentOffer(firstPayload, {
    ...first, reservation: { ...first.reservation, paymentRequestDigest: second.reservation.paymentRequestDigest },
  }));

  const directory = mkdtempSync(join(tmpdir(), "full-orbit-live-rehearsal-"));
  const path = join(directory, "settlement.sqlite");
  const journal = OfflineSettlementJournal.create(path);
  try {
    const firstReservation = journal.reserveBazaarCredit(first.reservation, first.binding);
    const secondReservation = journal.reserveBazaarCredit(second.reservation, second.binding);
    assert.ok(firstReservation);
    assert.ok(secondReservation);
    // Attempting another order with the same payer and payment terms cannot
    // allocate that single-use slot twice in the shared durable journal.
    assert.equal(journal.reserveBazaarCredit(duplicateSlot.reservation, duplicateSlot.binding), undefined);
    const observation = (name, ledger) => ({
      network: "stellar:testnet",
      status: "SUCCESS",
      transactionHash: createHash("sha256").update("offline-only receipt " + name).digest("hex"),
      ledger,
    });
    const firstReceipt = observation("first", 43);
    const secondReceipt = observation("second", 44);
    assert.ok(firstReservation.recordSubmission({ ...firstReservation.attempt, transactionHash: firstReceipt.transactionHash }));
    assert.ok(secondReservation.recordSubmission({ ...secondReservation.attempt, transactionHash: secondReceipt.transactionHash }));
    assert.equal(journal.deliverBazaarCredit(first.reservation, second.binding, firstReceipt).credit, undefined);
    assert.equal(journal.deliverBazaarCredit(second.reservation, second.binding, firstReceipt).credit, undefined);
    assert.equal(journal.deliverBazaarCredit(second.reservation, second.binding, { ...secondReceipt, status: "PENDING" }).credit, undefined);
    assert.equal(journal.deliverBazaarCredit(first.reservation, first.binding, firstReceipt).credit?.requestId, first.order.requestId);
    assert.equal(journal.deliverBazaarCredit(second.reservation, second.binding, secondReceipt).credit?.requestId, second.order.requestId);

    const reopened = OfflineSettlementJournal.open(path);
    try {
      for (const [prepared, receipt] of [[first, firstReceipt], [second, secondReceipt]]) {
        assert.equal(reopened.deliverBazaarCredit(prepared.reservation, prepared.binding, receipt).access.status, "access_replay_blocked");
        assert.equal(reopened.reserveBazaarCredit(prepared.reservation, prepared.binding), undefined);
      }
    } finally { reopened.close(); }
    const readback = new DatabaseSync(path, { readOnly: true });
    try {
      assert.deepEqual(readback.prepare("SELECT request_id, credits FROM service_credits ORDER BY request_id").all().map(row => [row.request_id, row.credits]), [
        [first.order.requestId, 1],
        [second.order.requestId, 1],
      ]);
    } finally { readback.close(); }
  } finally {
    journal.close();
    rmSync(path, { force: true });
    rmdirSync(directory);
  }
});

test("the new Testnet preflight rejects altered proof metadata before any RPC call", async () => {
  const pinned = JSON.parse(readFileSync(new URL("../../../hackathons/stellar-real-world-zk/fixtures/groth16_approved.json", import.meta.url)));
  const runId = "00000000-0000-4000-8000-000000000005";
  const payerSalt = "55".repeat(32);
  const sponsor = StrKey.encodeEd25519PublicKey(Buffer.alloc(32, 5));
  const originalFetch = globalThis.fetch;
  let calls = 0;
  globalThis.fetch = () => { calls++; throw Error("offline test forbids network"); };
  try {
    await assert.rejects(inspectLiveTestnetCreditOrder(runId, payerSalt, pinned, order.owner), /owner's key/);
    await assert.rejects(inspectLiveTestnetCreditOrder(runId, payerSalt, { ...pinned, image_id_hex: "00".repeat(32) }, sponsor), { code: "ERR_ASSERTION" });
    await assert.rejects(inspectLiveTestnetCreditOrder(runId, payerSalt, { ...pinned, journal_digest_hex: "00".repeat(32) }, sponsor), { code: "ERR_ASSERTION" });
    assert.equal(calls, 0);
  } finally { globalThis.fetch = originalFetch; }
});

test("an explicitly authorized fee cap is bound to the order and is never the default", async () => {
  const runId = "00000000-0000-4000-8000-000000000006";
  const salt = "66".repeat(32);
  const standard = prepareLiveCreditOrder(runId, salt);
  const approved = prepareLiveCreditOrder(runId, salt, 90000);
  assert.equal(standard.order.maxTransactionFeeStroops, 75000);
  assert.equal(approved.order.maxTransactionFeeStroops, 90000);
  assert.equal(standard.binding.callDigest, approved.binding.callDigest);
  assert.notEqual(standard.reservation.paymentRequestDigest, approved.reservation.paymentRequestDigest);
  assert.notEqual(standard.requestDigest, approved.requestDigest);
  const payment = await unsignedPayload(approved);
  assert.throws(() => checkLivePaymentOffer(payment, approved));
  checkLivePaymentOffer(payment, approved, 90000);
  assert.equal(withinCap("76315", "77315"), false);
  assert.equal(withinCap("76315", "77315", 90000), true);
  assert.equal(withinCap("90000", "91000", 90000), false);
});

test("the new Testnet pilot receipt binds one confirmed transfer to its distinct order", () => {
  const receipt = JSON.parse(readFileSync(new URL("../../../hackathons/stellar-full-orbit/testnet-live-run-pilot-receipt.json", import.meta.url)));
  const runId = receipt.delivery.credit.requestId.replace(/^full-orbit-run-/, "");
  const prepared = prepareLiveCreditOrder(runId, receipt.payerSalt, receipt.approvedFeeCapStroops);
  assert.equal(receipt.network, "stellar:testnet");
  assert.equal(receipt.payer, prepared.order.payer);
  assert.equal(receipt.asset, prepared.order.asset);
  assert.equal(receipt.payTo, prepared.order.payTo);
  assert.equal(receipt.amount, prepared.order.amount);
  assert.equal(receipt.requestDigest, prepared.requestDigest);
  assert.equal(receipt.paymentRequestDigest, prepared.reservation.paymentRequestDigest);
  assert.equal(receipt.approvedFeeCapStroops, 90000);
  assert.ok(BigInt(receipt.feeChargedStroops) <= BigInt(receipt.feeBidStroops));
  assert.ok(BigInt(receipt.feeBidStroops) <= BigInt(receipt.approvedFeeCapStroops));
  assert.equal(receipt.settlement.outcome, "succeeded");
  assert.equal(receipt.delivery.access.status, "authorized");
  assert.equal(receipt.settlement.transactionHash, receipt.delivery.access.transactionHash);
  assert.equal(receipt.settlement.ledger, receipt.delivery.access.ledger);
  assert.match(receipt.settlement.transactionHash, /^[0-9a-f]{64}$/);
  assert.equal(receipt.delivery.credit.callDigest, prepared.binding.callDigest);
  assert.equal(receipt.delivery.credit.credits, 1);
  assert.deepEqual(receipt.storedCredits, [{
    call_digest: prepared.binding.callDigest,
    request_id: prepared.order.requestId,
    resource_key: prepared.binding.resourceKey,
    arguments_digest: prepared.binding.argumentsDigest,
    credits: 1,
  }]);
  assert.equal(receipt.before.permitUsed, false);
  assert.equal(receipt.after.permitUsed, true);
  assert.equal(BigInt(receipt.before.payer) - BigInt(receipt.after.payer), BigInt(receipt.amount));
  assert.equal(BigInt(receipt.after.alice) - BigInt(receipt.before.alice), BigInt(receipt.amount));
  assert.equal(receipt.submissions, 1);
  assert.equal(receipt.wrongOrder, "payment_required");
  assert.equal(receipt.replay, "access_replay_blocked");
  assert.equal(receipt.paymentReplayRejected, true);
});
