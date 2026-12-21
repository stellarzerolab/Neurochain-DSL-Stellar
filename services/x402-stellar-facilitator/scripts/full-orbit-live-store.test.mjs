import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { FullOrbitLiveStore } from "./full-orbit-live-store.mjs";
import { discoverLiveCreditService, prepareLiveCreditOrder, prepareOtherLiveCreditOrder } from "./prepare-testnet-credit.mjs";

test("the public run store claims distinct payers, persists receipts and quarantines an uncertain payment", () => {
  const first = prepareLiveCreditOrder("00000000-0000-4000-8000-000000000001", "11".repeat(32), 150000);
  const second = prepareLiveCreditOrder("00000000-0000-4000-8000-000000000002", "22".repeat(32), 150000);
  const slots = [first, second].map(({ order }) => ({ payer: order.payer, payerSalt: order.payerSalt, validUntil: 1000 }));
  const directory = mkdtempSync(join(tmpdir(), "full-orbit-live-store-"));
  const path = join(directory, "journal.sqlite");
  let store = new FullOrbitLiveStore(path);
  try {
    const firstClaim = store.claim(slots, 20);
    const secondClaim = store.claim(slots, 20);
    assert.notEqual(firstClaim.runId, secondClaim.runId);
    assert.notEqual(firstClaim.slot.payer, secondClaim.slot.payer);
    assert.equal(store.claim(slots, 20), null);
    // A definite failure before the journal reservation is safe to release.
    store.fail(secondClaim.runId, "preflight_unavailable", true);
    const secondRetry = store.claim(slots, 20);
    assert.equal(secondRetry.slot.payer, secondClaim.slot.payer);
    assert.notEqual(secondRetry.runId, secondClaim.runId);
    const order = prepareLiveCreditOrder(firstClaim.runId, firstClaim.slot.payerSalt, 150000);
    const discovery = discoverLiveCreditService(order);
    assert.equal(discovery.code, "search_completed");
    const other = prepareOtherLiveCreditOrder(order);
    assert.equal(discovery.selected, order.order.resourceUrl);
    assert.equal(other.binding.argumentsDigest, order.binding.argumentsDigest);
    assert.notEqual(other.binding.callDigest, order.binding.callDigest);
    store.recordPrepared(firstClaim.runId, order, { test: true });
    const reservation = store.reserve(firstClaim.runId, order);
    const hash = createHash("sha256").update("offline receipt one").digest("hex");
    assert.ok(reservation.recordSubmission({ ...reservation.attempt, transactionHash: hash }));
    store.recordSigned(firstClaim.runId, hash, "80000", "inert-sponsor");
    assert.equal(store.receipt(firstClaim.runId).transactionHash, hash);
    assert.equal(store.journal.deliverBazaarCredit(order.reservation, order.binding,
      { network: "stellar:testnet", transactionHash: hash, status: "PENDING" }).access.status, "settlement_pending");
    const observation = { network: "stellar:testnet", transactionHash: hash, status: "SUCCESS", ledger: 42 };
    const delivered = store.journal.deliverBazaarCredit(order.reservation, order.binding, observation);
    assert.equal(delivered.credit.credits, 1);
    const receipt = { runId: firstClaim.runId, receipt: { hash, credits: 1, credit: delivered.credit } };
    store.complete(firstClaim.runId, receipt);
    assert.deepEqual(store.receipt(firstClaim.runId), receipt);

    const uncertain = prepareLiveCreditOrder(secondRetry.runId, secondRetry.slot.payerSalt, 150000);
    store.recordPrepared(secondRetry.runId, uncertain, {});
    const reserved = store.reserve(secondRetry.runId, uncertain);
    const unknownHash = createHash("sha256").update("offline unknown receipt").digest("hex");
    assert.ok(reserved.recordSubmission({ ...reserved.attempt, transactionHash: unknownHash }));
    store.recordSigned(secondRetry.runId, unknownHash, "80000", "inert-sponsor");
    store.fail(secondRetry.runId, "unknown", true);
    store.close();
    store = new FullOrbitLiveStore(path);
    assert.equal(store.claim(slots, 20), null);
    assert.deepEqual(store.receipt(firstClaim.runId), receipt);
    assert.ok(store.existingCredit(order, observation));
    assert.equal(store.receipt(secondRetry.runId).status, "quarantined");
    assert.equal(store.pending(secondRetry.runId).hash, unknownHash);
    assert.deepEqual(store.pendingRunIds(), [secondRetry.runId]);
  } finally {
    store.close();
    rmSync(path, { force: true });
    rmdirSync(directory);
  }
});
