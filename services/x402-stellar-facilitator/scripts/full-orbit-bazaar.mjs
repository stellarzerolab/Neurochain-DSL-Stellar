import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";
import { OfflineSettlementJournal } from "../dist/src/offline-settlement-journal.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const cargo = (mode) => ["run", "--locked", "--offline", "--quiet", "--example", "full_orbit_bazaar", "--", mode];
const digest = (domain, value) => createHash("sha256").update(domain).update(JSON.stringify(value)).digest("hex");

function prepare(input) {
  const result = spawnSync("cargo", cargo("prepare"), {
    cwd: root, encoding: "utf8", input: JSON.stringify(input) + "\n", windowsHide: true,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

function rejected(input, reason) {
  const result = spawnSync("cargo", cargo("prepare"), {
    cwd: root, encoding: "utf8", input: JSON.stringify(input) + "\n", windowsHide: true,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 1);
  assert.match(result.stderr, reason);
}

// The terms are decoded from the successful SDK transfer's authorization.
// Rust discovery and planning must project the same terms before x402 verify.
export function prepareFullOrbitBazaar(terms, snapshot) {
  const input = { ...terms, otherResource: false };
  const original = prepare(input);
  const otherInput = { ...input, otherResource: true };
  const other = prepare(otherInput);
  assert.deepEqual(original.payment, other.payment);
  assert.equal(original.binding.argumentsDigest, other.binding.argumentsDigest);
  assert.equal(original.binding.requestId, other.binding.requestId);
  assert.notEqual(original.binding.resourceUrl, other.binding.resourceUrl);
  assert.notEqual(original.binding.callDigest, other.binding.callDigest);
  assert.equal(original.proofPlanHash, snapshot.planHash);
  assert.equal(original.policyDecision, "approved");
  assert.equal(original.unpaid, "payment_required");
  // The changed price can pass the deterministic policy, but cannot reuse
  // the proof for five tokens. A different recipient fails the policy itself.
  rejected({ ...input, amount: (BigInt(input.amount) + 10_000_000n).toString() }, /proof binding: action_plan_hash_mismatch/);
  rejected({ ...input, payTo: input.asset }, /deterministic policy blocked/);
  return { input, original, otherInput, other };
}

// Each request gets an independent SQLite connection and execution thread.
function deliverCredit(order) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL("./full-orbit-deliver-credit.mjs", import.meta.url), { workerData: order });
    let delivery;
    worker.once("error", reject);
    worker.once("message", (result) => { delivery = result; });
    worker.once("exit", (code) => {
      if (code === 0 && delivery) resolve(delivery);
      else reject(new Error("Local credit worker exited without a result"));
    });
  });
}

async function consume(path, input, prepared, reservation, observation) {
  const child = spawn("cargo", cargo("consume"), {
    cwd: root, stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
  });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const completion = new Promise((resolve) => {
    child.once("error", (error) => resolve({ error }));
    child.once("close", (status) => resolve({ status }));
  });
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  let calls = 0;
  let result;
  let credit;
  let streamError;
  child.stdin.on("error", (error) => { streamError = error; });
  try {
    child.stdin.write(JSON.stringify(input) + "\n");
    for await (const line of lines) {
      const message = JSON.parse(line);
      if (message.kind === "consume") {
        assert.equal(++calls, 1);
        assert.equal(result, undefined);
        assert.deepEqual(message.binding, prepared.binding);
        const delivery = await deliverCredit({ path, reservation, binding: message.binding, observation });
        credit = delivery.credit;
        child.stdin.write(JSON.stringify(delivery.access) + "\n");
      } else {
        assert.equal(message.kind, "result");
        assert.equal(result, undefined);
        result = message.result;
        child.stdin.end();
      }
    }
  } finally {
    child.stdin.end();
    lines.close();
  }
  const exit = await completion;
  if (exit.error) throw exit.error;
  if (streamError) throw streamError;
  assert.equal(exit.status, 0, stderr);
  assert.equal(calls, 1);
  assert.ok(result);
  assert.equal(result.zkEvidence.proofActionPlanHash, prepared.proofPlanHash);
  assert.equal(result.zkEvidence.policyCommitment, prepared.policyCommitment);
  assert.equal(result.referencePath.evaluation.action_plan_hash, prepared.actionPlanHash);
  assert.ok(Object.values(result.authority).every((value) => value === false));
  const gate = result.referencePath.capabilityGate;
  assert.equal(gate.serviceDispatchAllowed, false);
  assert.ok(Object.entries(gate.paidCallResult.authority).every(([key, value]) =>
    key === "serviceCallAllowed" ? value === gate.serviceCallAllowed : value === false));
  assert.equal(credit !== undefined, gate.serviceCallAllowed);
  return { ...gate, credit };
}

export async function finishFullOrbitBazaar(context, payload, requirements, snapshot) {
  const { original, other, input, otherInput } = context;
  assert.deepEqual(payload.accepted, requirements);
  assert.deepEqual(original.payment, Object.fromEntries(Object.keys(original.payment).map((key) => [key, requirements[key]])));
  assert.equal(payload.resource.url, original.binding.resourceUrl);
  // Bind the exact verified x402 envelope and exact Rust service call before
  // recording a simulated submission. The receipt is explicitly synthetic.
  const reservation = {
    reservationId: "full-orbit-credits-1", network: original.binding.network,
    callDigest: original.binding.callDigest,
    paymentRequestDigest: digest("full-orbit-x402-request-v1\0", { payload, requirements }),
  };
  const transactionHash = digest("full-orbit-simulated-submission-v1\0", { payload, requirements });
  const observation = { network: reservation.network, transactionHash, status: "SUCCESS", ledger: snapshot.ledger };
  const directory = mkdtempSync(join(tmpdir(), "full-orbit-bazaar-"));
  const path = join(directory, "settlement.sqlite");
  try {
    const journal = OfflineSettlementJournal.create(path);
    try {
      const reserved = journal.reserveBazaarCredit(reservation, original.binding);
      assert.ok(reserved);
      assert.equal(reserved.recordSubmission({ ...reserved.attempt, transactionHash }), true);
    } finally {
      journal.close();
    }
    const pending = await consume(path, input, original, reservation, { ...observation, status: "PENDING" });
    const wrong = await consume(path, otherInput, other, reservation, observation);
    const attempts = await Promise.allSettled([
      consume(path, input, original, reservation, observation),
      consume(path, input, original, reservation, observation),
    ]);
    const contenders = attempts.map(attempt => {
      if (attempt.status === "rejected") throw attempt.reason;
      return attempt.value;
    });
    assert.deepEqual(contenders.map((gate) => gate.code).sort(), ["access_replay_blocked", "service_call_authorized"]);
    const correct = contenders.find((gate) => gate.serviceCallAllowed);
    const replay = await consume(path, input, original, reservation, observation);
    const wrongAfter = await consume(path, otherInput, other, reservation, observation);
    const cases = [pending, wrong, correct, replay, wrongAfter];
    assert.deepEqual(cases.map((gate) => gate.code), [
      "settlement_pending", "payment_required", "service_call_authorized", "access_replay_blocked", "payment_required",
    ]);
    assert.deepEqual(cases.map((gate) => gate.accessConsumed), [false, false, true, false, false]);
    assert.equal(correct.paidCallResult.data.callDigest, original.binding.callDigest);
    const db = new DatabaseSync(path, { readOnly: true });
    let deliveries;
    try {
      deliveries = db.prepare(`
        SELECT request_id AS requestId, resource_key AS resourceKey, call_digest AS callDigest, credits
        FROM service_credits WHERE credits > 0
      `).all().map(row => ({ ...row }));
    } finally {
      db.close();
    }
    assert.deepEqual(deliveries, [correct.credit]);
    assert.deepEqual(correct.credit, {
      requestId: original.binding.requestId, resourceKey: original.binding.resourceKey,
      callDigest: original.binding.callDigest, credits: 1,
    });
    return {
      resource: original.binding.resourceUrl, callDigest: original.binding.callDigest,
      otherCallDigest: other.binding.callDigest, actionPlanHash: original.actionPlanHash,
      proofPlanHash: original.proofPlanHash, policyCommitment: original.policyCommitment,
      policyVersion: original.policyVersion, policyDecision: original.policyDecision,
      paymentRequestDigest: reservation.paymentRequestDigest, amount: requirements.amount,
      asset: requirements.asset, assetSymbol: input.assetSymbol, payTo: requirements.payTo, network: requirements.network,
      exactVerify: "accepted", proofVerification: "soroban_sdk_verified", settlement: "simulated_success",
      payerBalanceBefore: snapshot.payerBalanceBefore, payerBalanceAfter: snapshot.payerBalanceAfter,
      recipientBalanceAfter: snapshot.recipientBalanceAfter, approvalUsed: snapshot.approvalUsed,
      changedPrice: "proof_binding_rejected", changedRecipient: "policy_blocked",
      pending: pending.code, wrongResource: wrong.code, correct: correct.code, replay: replay.code,
      wrongResourceAfter: wrongAfter.code, grants: cases.filter((gate) => gate.serviceCallAllowed).length,
      localCredit: correct.credit, deliveries: deliveries.length, networkCalls: 0,
    };
  } finally {
    // Both paths were created for this invocation and all journal handles are closed.
    rmSync(path, { force: true });
    rmdirSync(directory);
  }
}
