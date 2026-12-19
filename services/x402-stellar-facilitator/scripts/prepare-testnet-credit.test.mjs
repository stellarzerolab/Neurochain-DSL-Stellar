import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";
import { OfflineSettlementJournal } from "../dist/src/offline-settlement-journal.js";
import { checkPaymentOffer, order, prepareOrder, withinCap } from "./prepare-testnet-credit.mjs";

test("the total ceiling includes the 1,000-stroop inclusion fee", () => {
  assert.ok(withinCap("74000", "75000"));
  assert.ok(!withinCap("74001", "75001"));
  assert.ok(!withinCap("74001", "75000"));
  assert.ok(!withinCap("73999", "75001"));
  assert.ok(!withinCap("-1", "999"));
});

test("the pinned Testnet order delivers one local credit against a synthetic receipt", () => {
  const prepared = prepareOrder();
  const { reservation, binding, offer, requestDigest } = prepared;
  const other = prepareOrder("https://offline.invalid/other-credits");
  assert.equal(requestDigest, order.expectedRequestDigest);
  assert.deepEqual(offer.accepts, other.offer.accepts);
  assert.equal(binding.argumentsDigest, other.binding.argumentsDigest);
  assert.notEqual(binding.callDigest, other.binding.callDigest);
  const payment = { x402Version: 2, accepted: offer.accepts[0], resource: offer.resource };
  checkPaymentOffer(payment, prepared);
  assert.throws(() => checkPaymentOffer({ ...payment, resource: other.offer.resource }, prepared));
  assert.throws(() => checkPaymentOffer({ ...payment, accepted: { ...payment.accepted, amount: "50000001" } }, prepared));
  const directory = mkdtempSync(join(tmpdir(), "ncpt-order-test-"));
  const path = join(directory, "rehearsal.sqlite");
  const journal = OfflineSettlementJournal.create(path);
  try {
    const pending = journal.reserveBazaarCredit(reservation, binding);
    assert.ok(pending);
    assert.equal(journal.reserveBazaarCredit(reservation, binding), undefined);
    const transactionHash = createHash("sha256").update("offline Testnet order rehearsal only").digest("hex");
    const observation = { network: order.network, status: "SUCCESS", transactionHash, ledger: 42 };
    assert.notEqual(journal.deliverBazaarCredit(reservation, binding, observation).access.status, "authorized");
    assert.ok(pending.recordSubmission({ ...pending.attempt, transactionHash }));
    assert.equal(journal.deliverBazaarCredit(reservation, other.binding, observation).credit, undefined);
    assert.equal(journal.deliverBazaarCredit(reservation, binding, { ...observation, status: "PENDING" }).credit, undefined);
    assert.equal(journal.deliverBazaarCredit(reservation, binding, observation).credit?.credits, 1);
    const reopened = OfflineSettlementJournal.open(path);
    try {
      assert.equal(reopened.deliverBazaarCredit(reservation, binding, observation).access.status, "access_replay_blocked");
    } finally { reopened.close(); }
    const readback = new DatabaseSync(path, { readOnly: true });
    try {
      const rows = readback.prepare("SELECT request_id, call_digest, credits FROM service_credits").all();
      assert.deepEqual(rows.map(row => [row.request_id, row.call_digest, row.credits]), [[order.requestId, binding.callDigest, 1]]);
    } finally { readback.close(); }
  } finally {
    journal.close();
    rmSync(path, { force: true });
    rmdirSync(directory);
  }
});
