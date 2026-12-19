import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import { OfflineStellarExactClient } from "../dist/src/offline-stellar-exact-client.js";
import { assessAttestationTtlMaintenance } from "../dist/src/attestation-ttl-budget.js";

// Use the same CommonJS SDK instance as the pinned verifier so the
// in-process RPC responses replace its own transport methods.
const require = createRequire(import.meta.url);
const { x402Client } = require("@x402/core/client");
const { ExactStellarScheme: ExactClient } = require("@x402/stellar/exact/client");
const { ExactStellarScheme: ExactVerifier } = require("@x402/stellar/exact/facilitator");
const {
  Address, BASE_FEE, Horizon, Networks, SorobanDataBuilder, StrKey, nativeToScVal, rpc, scValToNative, xdr,
} = require("@stellar/stellar-sdk");

const args = process.argv.slice(2);
const wasmTests = new Map([
  ["--wasm", ["direct_token_transfer_through_wasm_measures_resources", "initial verifier state"]],
  ["--wasm-preextended", ["direct_token_transfer_through_wasm_after_ttl_extension_measures_resources", "preextended verifier state"]],
  ["--ttl-baseline", ["direct_token_transfer_ttl_baseline", "aged verifier state, baseline renewal"]],
  ["--ttl-experiment", ["direct_token_transfer_ttl_experiment", "same aged state, half-TTL threshold"]],
  ["--ttl-above-threshold", ["direct_token_transfer_ttl_above_threshold", "one ledger above half-TTL threshold"]],
  ["--ttl-at-threshold", ["direct_token_transfer_ttl_at_threshold", "at half-TTL threshold"]],
  ["--ttl-maintained", ["direct_token_transfer_after_separate_ttl_maintenance", "after separate 60-to-80-percent TTL maintenance"]],
]);
const fullOrbit = args[0] === "--full-orbit";
assert.ok(args.length === 0 || (args.length === 1 && (fullOrbit || wasmTests.has(args[0]))));
const useWasm = wasmTests.has(args[0]);
const [hostTest, ttlScenario] = wasmTests.get(args[0]) ??
  ["direct_token_transfer_checks_proof_and_consumes_owner_approval_atomically", "native host"];
const soroban = new URL("../../../hackathons/stellar-real-world-zk/soroban/", import.meta.url);
const wasmPath = process.env.NEUROCHAIN_SOROBAN_PILOT_WASM_DIR ??
  fileURLToPath(new URL("target/wasm32v1-none/release/", soroban));
const marker = "OFFLINE_EXACT_HOST ";
const host = spawnSync("cargo", [
  "test", "--offline", "--locked", "--quiet", "--test", "groth16_proof", hostTest,
  "--", "--nocapture", ...(useWasm ? ["--ignored"] : []),
], {
  cwd: fileURLToPath(soroban),
  env: { ...process.env, NEUROCHAIN_SOROBAN_PILOT_WASM_DIR: wasmPath },
  encoding: "utf8",
});
if (host.error) throw host.error;
assert.equal(host.status, 0, host.stderr + host.stdout);
const lines = host.stdout.split(/\r?\n/).filter((line) => line.startsWith(marker));
assert.equal(lines.length, 1, "expected exactly one successful Soroban host result");
const snapshot = JSON.parse(lines[0].slice(marker.length));
const wasmCost = snapshot.wasmCost;
if (useWasm) {
  assert.ok(Number.isSafeInteger(wasmCost?.resourceFeeStroops) && wasmCost.resourceFeeStroops > 0);
  assert.ok(Number.isSafeInteger(wasmCost.instructions) && wasmCost.instructions > 0);
}
if (args[0] === "--ttl-maintained") {
  // Historical SDK estimate plus approximately 25% contingency, rounded
  // up for this offline maintenance example. Live budgeting is explicit.
  const budgetStroops = 2_100_000_000n;
  const maintenance = snapshot.maintenanceCost;
  const state = {
    ledger: maintenance.ledger,
    maxTtl: maintenance.maxTtl,
    instanceLiveUntil: maintenance.ledger + maintenance.instanceBefore,
    codeLiveUntil: maintenance.ledger + maintenance.codeBefore,
  };
  const decision = assessAttestationTtlMaintenance(state, budgetStroops, {
    ledger: state.ledger,
    extendTo: maintenance.instanceAfter,
    resourceFeeStroops: BigInt(maintenance.resourceFeeStroops),
  });
  assert.equal(decision.status, "within_budget");
  assert.equal(decision.extendTo, maintenance.instanceAfter);
  assert.equal(decision.extendTo, maintenance.codeAfter);
  assert.equal(decision.maintenanceThreshold, maintenance.instanceBefore);
  assert.equal(assessAttestationTtlMaintenance({
    ...state,
    instanceLiveUntil: state.ledger + maintenance.instanceAfter,
    codeLiveUntil: state.ledger + maintenance.codeAfter,
  }, budgetStroops).status, "not_due");
  console.log("Separate maintenance budget", JSON.stringify({
    ...maintenance,
    estimatedTotalStroops: decision.estimatedFeeStroops.toString(),
    budgetStroops: budgetStroops.toString(),
    budgetDecision: decision.status,
  }, null, 2));
}

const authorization = xdr.SorobanAuthorizationEntry.fromXDR(snapshot.auth, "base64");
const invocation = authorization.rootInvocation();
assert.equal(invocation.subInvocations().length, 0);
const transfer = invocation.function().contractFn();
assert.equal(transfer.functionName().toString(), "transfer");
const asset = Address.fromScAddress(transfer.contractAddress()).toString();
const [payer, payTo, amount] = transfer.args().map(scValToNative);
assert.ok(StrKey.isValidContract(payer));
assert.equal(Address.fromScAddress(authorization.credentials().address().address()).toString(), payer);
assert.equal(amount, 50_000_000n);

const credentials = authorization.credentials().address();
const proofEvidence = credentials.signature();
const unsignedAuthorization = xdr.SorobanAuthorizationEntry.fromXDR(authorization.toXDR());
unsignedAuthorization.credentials().address().signature(xdr.ScVal.scvVoid());
unsignedAuthorization.credentials().address().signatureExpirationLedger(0);

// The facilitator address is inert and the Groth16 evidence is public.
const facilitator = StrKey.encodeEd25519PublicKey(Buffer.alloc(32, 5));
const events = snapshot.events.map((event) => xdr.DiagnosticEvent.fromXDR(event, "base64"));
let requirements = {
  scheme: "exact", network: "stellar:testnet", asset, amount: amount.toString(),
  payTo, maxTimeoutSeconds: 60, extra: { areFeesSponsored: true },
};

let fullOrbitContext;
let fullOrbitBridge;
if (fullOrbit) {
  assert.equal(snapshot.networkId, createHash("sha256").update(Networks.TESTNET).digest("hex"));
  assert.equal(snapshot.approvalUsed, true);
  assert.equal(snapshot.payerBalanceBefore, "120000000");
  assert.equal(snapshot.payerBalanceAfter, "70000000");
  assert.equal(snapshot.recipientBalanceAfter, amount.toString());
  fullOrbitBridge = await import("./full-orbit-bazaar.mjs");
}

const http = require("node:http");
const https = require("node:https");
const blocked = [];
const reject = (kind) => () => {
  blocked.push(kind);
  throw new Error(`offline probe cannot use ${kind}`);
};
const restore = [];
function replace(object, key, value) {
  const original = object[key];
  restore.push(() => { object[key] = original; });
  object[key] = value;
}

const simulations = [];
try {
  replace(http, "request", reject("HTTP"));
  replace(https, "request", reject("HTTPS"));
  replace(globalThis, "fetch", reject("fetch"));
  replace(rpc.Server.prototype, "sendTransaction", reject("submission"));
  if (fullOrbit) {
    fullOrbitContext = await fullOrbitBridge.prepareFullOrbitBazaar({
      payer, asset, assetSymbol: snapshot.assetSymbol, amount: requirements.amount, payTo, network: requirements.network,
    }, snapshot);
    assert.deepEqual({ ...fullOrbitContext.original.payment, extra: requirements.extra }, requirements);
    requirements = { ...fullOrbitContext.original.payment, extra: requirements.extra };
  }
  replace(rpc.Server.prototype, "simulateTransaction", async (input) => {
    assert.equal(input.signatures.length, 0);
    assert.equal(input.operations.length, 1);
    const operation = input.operations[0];
    assert.equal(operation.type, "invokeHostFunction");
    assert.deepEqual(operation.func.invokeContract().toXDR(), transfer.toXDR());
    const hasAuthorization = operation.auth.length > 0;
    if (hasAuthorization) {
      assert.equal(operation.auth.length, 1);
      assert.equal(operation.auth[0].toXDR("base64"), snapshot.auth);
    }
    simulations.push(hasAuthorization ? "authorized" : "recording");
    // Recording supplies the invocation without proof. An enforcing response
    // uses events from the local host only for its byte-identical authorization.
    return {
      _parsed: true, events: hasAuthorization ? events : [],
      minResourceFee: String(hasAuthorization && useWasm ? wasmCost.resourceFeeStroops : 100),
      transactionData: new SorobanDataBuilder(),
      result: {
        auth: [hasAuthorization ? authorization : unsignedAuthorization],
        retval: xdr.ScVal.scvVoid(),
      },
    };
  });
  replace(rpc.Server.prototype, "getLatestLedger", async () => ({ sequence: snapshot.ledger }));
  replace(Horizon.Server.prototype, "ledgers", () => ({
    limit() { return this; },
    order() { return this; },
    async call() { return { records: [] }; },
  }));
  let proofCallbacks = 0;
  const client = new ExactClient({
    address: payer,
    async signAuthEntry(preimageXdr, options) {
      proofCallbacks += 1;
      assert.equal(options.address, payer);
      const preimage = xdr.HashIdPreimage.fromXDR(preimageXdr, "base64").sorobanAuthorization();
      assert.deepEqual(preimage.invocation().toXDR(), invocation.toXDR());
      assert.equal(preimage.nonce().toString(), credentials.nonce().toString());
      assert.deepEqual(preimage.networkId(), createHash("sha256").update(Networks.TESTNET).digest());
      // Try the existing proof value through the stock client's callback.
      // It does not create an Ed25519 signature or use a key.
      return { signedAuthEntry: proofEvidence.toXDR("base64") };
    },
    signTransaction: reject("transaction signing"),
  });
  let clientError;
  await assert.rejects(client.createPaymentPayload(2, requirements), (error) => {
    clientError = error.message;
    return /invalid version byte/i.test(clientError);
  });
  assert.equal(proofCallbacks, 1);
  assert.deepEqual(simulations, ["recording"]);
  console.log(`Stock Stellar exact client: ${clientError}`);

  const { seal, journal } = scValToNative(proofEvidence);
  const input = {
    approved: {
      payer,
      network: requirements.network,
      asset,
      amount: requirements.amount,
      payTo,
      expiresAtLedger: credentials.signatureExpirationLedger(),
    },
    ledger: snapshot.ledger,
    unsignedAuthEntryXdr: unsignedAuthorization.toXDR("base64"),
    seal,
    journal,
  };
  const adapter = new OfflineStellarExactClient(input);
  for (const changed of [
    { amount: (amount + 1n).toString() },
    { payTo: facilitator },
    { asset: payer },
    { network: "stellar:pubnet" },
  ]) {
    await assert.rejects(adapter.createPaymentPayload(2, { ...requirements, ...changed }),
      /Payment terms do not match/);
  }
  const wrongInvocation = xdr.SorobanAuthorizationEntry.fromXDR(unsignedAuthorization.toXDR());
  wrongInvocation.rootInvocation().function().contractFn().args([
    ...transfer.args().slice(0, 2),
    nativeToScVal(amount + 1n, { type: "i128" }),
  ]);
  const wrongEntry = new OfflineStellarExactClient({
    ...input, unsignedAuthEntryXdr: wrongInvocation.toXDR("base64"),
  });
  await assert.rejects(wrongEntry.createPaymentPayload(2, requirements),
    /authorization must bind the single approved token transfer/);
  const wrongPayer = xdr.SorobanAuthorizationEntry.fromXDR(unsignedAuthorization.toXDR());
  wrongPayer.credentials().address().address(Address.fromString(asset).toScAddress());
  await assert.rejects(new OfflineStellarExactClient({
    ...input, unsignedAuthEntryXdr: wrongPayer.toXDR("base64"),
  }).createPaymentPayload(2, requirements), /belong to the approved payer/);
  assert.throws(() => new OfflineStellarExactClient({
    ...input, ledger: input.approved.expiresAtLedger,
  }), /expire at a future ledger/);
  assert.throws(() => new OfflineStellarExactClient({
    ...input, seal: new Uint8Array(),
  }), /requires proof evidence/);
  const resource = { url: fullOrbitContext?.original.binding.resourceUrl ?? "https://offline.invalid/stellar-transfer-check" };
  const challenge = {
    x402Version: 2,
    resource,
    accepts: [requirements],
  };
  await assert.rejects(
    new x402Client().register("stellar:testnet", adapter).createPaymentPayload(challenge),
    /rejected by spendControls/,
  );
  const configuredClient = x402Client.fromConfig({
    schemes: [{ network: "stellar:testnet", client: adapter }],
    spendControls: {
      allowedAssets: [{
        network: "stellar:testnet",
        asset,
        maxAmountPerPayment: input.approved.amount,
      }],
    },
  });
  const payload = await configuredClient.createPaymentPayload(challenge);
  assert.deepEqual(payload.resource, resource);
  assert.deepEqual(payload.accepted, requirements);

  const verifier = new ExactVerifier([{
    address: facilitator,
    signAuthEntry: reject("auth signing"),
    signTransaction: reject("transaction signing"),
  }]);
  const result = await verifier.verify(payload, requirements);
  assert.deepEqual(blocked, []);
  assert.deepEqual(simulations, ["recording", "authorized"]);
  const feeWithBase = (useWasm ? wasmCost.resourceFeeStroops : 100) + Number(BASE_FEE);
  const withinExactCeiling = feeWithBase <= verifier.maxTransactionFeeStroops;
  assert.equal(result.isValid, withinExactCeiling, JSON.stringify(result));
  assert.equal(result.payer, payer);
  console.log("Soroban SDK: direct transfer atomically consumed the owner's approval");
  if (useWasm) {
    if (!withinExactCeiling) {
      assert.equal(result.invalidReason, "invalid_exact_stellar_payload_fee_exceeds_maximum");
    }
    console.log(JSON.stringify({
      feeSchedule: "Soroban SDK 25.1.0 built-in historical Pubnet estimate",
      ttlScenario,
      ...wasmCost,
      baseFeeStroops: Number(BASE_FEE),
      estimatedTotalStroops: feeWithBase,
      exactCeilingStroops: verifier.maxTransactionFeeStroops,
      exactVerify: result.isValid ? "accepted" : result.invalidReason,
    }, null, 2));
  } else {
    assert.ok(withinExactCeiling);
    console.log("Stellar exact verify: accepted the adapter payload and local host events");
  }
  if (fullOrbit) {
    assert.equal(result.isValid, true);
    const chain = await fullOrbitBridge.finishFullOrbitBazaar(fullOrbitContext, payload, requirements, snapshot);
    assert.deepEqual(blocked, []);
    console.log("FULL_ORBIT_CHAIN " + JSON.stringify(chain));
  }
} finally {
  for (const reset of restore.reverse()) reset();
}
