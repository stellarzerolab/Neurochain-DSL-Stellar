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
import {
  BAZAAR_MCP_SEARCH_TOOL, BAZAAR_MCP_PAID_CALL_TOOL, PureBazaarMcpParityHandlers,
} from "../dist/src/bazaar-mcp-paid-call.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const cargo = (mode) => ["run", "--locked", "--offline", "--quiet", "--example", "full_orbit_bazaar", "--", mode];
const digest = (domain, value) => createHash("sha256").update(domain).update(JSON.stringify(value)).digest("hex");

function rustRequest(mode, input) {
  const result = spawnSync("cargo", cargo(mode), {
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

const resource = "https://offline.invalid/credits";
const otherResource = "https://offline.invalid/other-credits";
const orderId = "full-orbit-credits-1";
const goal = `Buy one service credit from Alice at ${resource} for up to 5 test tokens.`;

function toolCall(id, name, args) {
  return { jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args, _meta: {} } };
}

function toolResult(response) {
  assert.equal(response.resultType, "complete");
  assert.deepEqual(JSON.parse(response.content[0].text), response.structuredContent);
  assert.equal(response.isError, !response.structuredContent.ok);
  return response.structuredContent;
}

function orderArguments(terms, url, payment) {
  const args = { amount: payment.amount, asset: terms.assetSymbol, recipient: payment.payTo };
  return {
    schemaVersion: 1, requestId: orderId, resourceKey: `mcp:${url}#deliver_credits`,
    arguments: {
      intent_text: `Invoke contract ${terms.payer} function purchase_credits args=${JSON.stringify(args)}`,
      network: payment.network,
    },
  };
}

// Scripted agent: discover with the existing MCP boundary, choose the named
// service, respect the requested budget, and ask for the unpaid call result.
// The provider catalog's terms originate from the successful SDK transfer.
export async function prepareFullOrbitBazaar(terms, snapshot) {
  const discoveryArguments = {
    schemaVersion: 1, query: "credits", type: "mcp", network: "stellar:testnet", extensions: "bazaar", limit: 10,
  };
  const handlers = new PureBazaarMcpParityHandlers({
    async search(args) { return rustRequest("search", { terms, arguments: args }); },
    async paidCall(call) { return rustRequest("unpaid", { terms, discoveryArguments, call }); },
  });
  const search = toolCall("discover", BAZAAR_MCP_SEARCH_TOOL, discoveryArguments);
  const discovery = toolResult(await handlers.handleSearchCall(search));
  assert.equal(discovery.code, "search_completed");
  const offers = discovery.data.resources;
  assert.deepEqual(offers.map(offer => offer.resource).sort(), [resource, otherResource].sort());
  const quote = offers.find(offer => offer.resource === resource);
  assert.equal(quote.accepts.length, 1);
  const [payment] = quote.accepts;
  assert.equal(payment.scheme, "exact");
  assert.equal(payment.network, terms.network);
  assert.equal(payment.asset, terms.asset);
  assert.equal(payment.payTo, terms.payTo);
  assert.ok(BigInt(payment.amount) > 0n && BigInt(payment.amount) <= 50_000_000n);
  const call = orderArguments(terms, quote.resource, payment);
  const unpaidCall = toolCall("unpaid", BAZAAR_MCP_PAID_CALL_TOOL, call);
  const unpaid = toolResult(await handlers.handlePaidCall(unpaidCall));
  assert.equal(unpaid.code, "payment_required");
  const input = { terms, discoveryArguments, call };
  const original = rustRequest("prepare", input);
  const alternative = offers.find(offer => offer.resource === otherResource);
  assert.deepEqual(alternative.accepts, quote.accepts);
  const otherInput = { ...input, call: orderArguments(terms, alternative.resource, alternative.accepts[0]) };
  const other = rustRequest("prepare", otherInput);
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
  for (const [changed, reason] of [
    [{ ...terms, amount: (BigInt(terms.amount) + 10_000_000n).toString() }, /proof binding: action_plan_hash_mismatch/],
    [{ ...terms, payTo: terms.asset }, /deterministic policy blocked/],
  ]) {
    rejected({ ...input, terms: changed, call: orderArguments(changed, resource, changed) }, reason);
  }
  rejected({ ...input, call: orderArguments(terms, resource, { ...payment, amount: "60000000" }) }, /typed ActionPlan differs from discovery/);
  return {
    input, original, otherInput, other,
    agent: {
      goal, searchTool: search.params.name, searchCode: discovery.code,
      discoveredResources: offers.map(offer => offer.resource).sort(), selectedResource: quote.resource,
      paidTool: unpaidCall.params.name, unpaidCode: unpaid.code, orderId: call.requestId,
    },
  };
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

// Carry the agent's exact request through the MCP parity handler. The trusted
// coordinator invokes the existing Rust policy/settled-access path and the
// worker issues the credit in its SQLite transaction.
async function requestCredit(id, path, input, prepared, reservation, observation) {
  let gate;
  const handlers = new PureBazaarMcpParityHandlers({
    async search() { throw new Error("expected a paid call"); },
    async paidCall(call) {
      assert.equal(gate, undefined);
      gate = await consume(path, { ...input, call }, prepared, reservation, observation);
      return gate.paidCallResult;
    },
  });
  const response = toolResult(await handlers.handlePaidCall(toolCall(id, BAZAAR_MCP_PAID_CALL_TOOL, input.call)));
  assert.ok(gate, "paid-call handler did not call the trusted coordinator");
  assert.deepEqual(response, gate.paidCallResult);
  if (response.ok) {
    assert.deepEqual(response.data, prepared.binding);
    assert.deepEqual(gate.credit, {
      requestId: response.data.requestId, resourceKey: response.data.resourceKey,
      callDigest: response.data.callDigest, credits: 1,
    });
  } else {
    assert.equal(gate.credit, undefined);
  }
  return { ...gate, agentResponse: { code: response.code, credit: gate.credit ?? null } };
}

export async function finishFullOrbitBazaar(context, payload, requirements, snapshot) {
  const { original, other, input, otherInput } = context;
  assert.deepEqual(payload.accepted, requirements);
  assert.deepEqual(original.payment, Object.fromEntries(Object.keys(original.payment).map((key) => [key, requirements[key]])));
  assert.equal(payload.resource.url, original.binding.resourceUrl);
  // Bind the exact verified x402 envelope and exact Rust service call before
  // recording a simulated submission. The receipt is explicitly synthetic.
  const reservation = {
    reservationId: original.binding.requestId, network: original.binding.network,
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
    const pending = await requestCredit("pending", path, input, original, reservation, { ...observation, status: "PENDING" });
    const wrong = await requestCredit("other-resource", path, otherInput, other, reservation, observation);
    const attempts = await Promise.allSettled([
      requestCredit("delivery-1", path, input, original, reservation, observation),
      requestCredit("delivery-2", path, input, original, reservation, observation),
    ]);
    const contenders = attempts.map(attempt => {
      if (attempt.status === "rejected") throw attempt.reason;
      return attempt.value;
    });
    assert.deepEqual(contenders.map((gate) => gate.code).sort(), ["access_replay_blocked", "service_call_authorized"]);
    const correct = contenders.find((gate) => gate.serviceCallAllowed);
    const replay = await requestCredit("replay", path, input, original, reservation, observation);
    const wrongAfter = await requestCredit("other-after", path, otherInput, other, reservation, observation);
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
      asset: requirements.asset, assetSymbol: input.terms.assetSymbol, payTo: requirements.payTo, network: requirements.network,
      exactVerify: "accepted", proofVerification: "soroban_sdk_verified", settlement: "simulated_success",
      payerBalanceBefore: snapshot.payerBalanceBefore, payerBalanceAfter: snapshot.payerBalanceAfter,
      recipientBalanceAfter: snapshot.recipientBalanceAfter, approvalUsed: snapshot.approvalUsed,
      changedPrice: "proof_binding_rejected", changedRecipient: "policy_blocked",
      pending: pending.code, wrongResource: wrong.code, correct: correct.code, replay: replay.code,
      wrongResourceAfter: wrongAfter.code, grants: cases.filter((gate) => gate.serviceCallAllowed).length,
      localCredit: correct.credit, deliveries: deliveries.length, networkCalls: 0,
      agent: {
        ...context.agent, result: correct.agentResponse, pending: pending.agentResponse,
        wrongResource: wrong.agentResponse, replay: replay.agentResponse,
        concurrentReplay: contenders.find(gate => !gate.serviceCallAllowed).agentResponse,
      },
    };
  } finally {
    // Both paths were created for this invocation and all journal handles are closed.
    rmSync(path, { force: true });
    rmdirSync(directory);
  }
}
