import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

// Use the same CommonJS SDK instance as the pinned verifier so the
// in-process RPC responses replace its own transport methods.
const require = createRequire(import.meta.url);
const { ExactStellarScheme: ExactClient } = require("@x402/stellar/exact/client");
const { ExactStellarScheme: ExactVerifier } = require("@x402/stellar/exact/facilitator");
const {
  Address, Horizon, Networks, SorobanDataBuilder, StrKey, authorizeEntry,
  contract, rpc, scValToNative, xdr,
} = require("@stellar/stellar-sdk");

const soroban = fileURLToPath(new URL(
  "../../../hackathons/stellar-real-world-zk/soroban/",
  import.meta.url,
));
const marker = "OFFLINE_EXACT_HOST ";
const host = spawnSync("cargo", [
  "test", "--offline", "--locked", "--quiet", "--test", "groth16_proof",
  "direct_token_transfer_checks_proof_and_consumes_owner_approval_atomically", "--", "--nocapture",
], { cwd: soroban, encoding: "utf8" });
if (host.error) throw host.error;
assert.equal(host.status, 0, host.stderr + host.stdout);
const lines = host.stdout.split(/\r?\n/).filter((line) => line.startsWith(marker));
assert.equal(lines.length, 1, "expected exactly one successful Soroban host result");
const snapshot = JSON.parse(lines[0].slice(marker.length));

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
const requirements = {
  scheme: "exact", network: "stellar:testnet", asset, amount: amount.toString(),
  payTo, maxTimeoutSeconds: 60, extra: { areFeesSponsored: true },
};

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
      _parsed: true, events: hasAuthorization ? events : [], minResourceFee: "100",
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

  // The SDK exposes a custom authorization hook separately. Use it as a
  // positive control with the same contract account, proof and invocation.
  const assembled = await contract.AssembledTransaction.build({
    contractId: asset,
    method: "transfer",
    args: transfer.args(),
    networkPassphrase: Networks.TESTNET,
    rpcUrl: "https://offline.invalid",
    parseResultXdr: (value) => value,
  });
  assert.deepEqual(assembled.needsNonInvokerSigningBy(), [payer]);
  await assembled.signAuthEntries({
    address: payer,
    expiration: credentials.signatureExpirationLedger(),
    authorizeEntry: (entry, _, expiration, passphrase) =>
      authorizeEntry(entry, () => ({ signatureScVal: proofEvidence }), expiration, passphrase),
  });
  await assembled.simulate();
  assert.deepEqual(assembled.needsNonInvokerSigningBy(), []);

  const verifier = new ExactVerifier([{
    address: facilitator,
    signAuthEntry: reject("auth signing"),
    signTransaction: reject("transaction signing"),
  }]);
  const payload = {
    x402Version: 2, accepted: requirements,
    payload: { transaction: assembled.built.toXDR() },
  };
  const result = await verifier.verify(payload, requirements);
  assert.deepEqual(blocked, []);
  assert.deepEqual(simulations, ["recording", "recording", "authorized", "authorized"]);
  assert.equal(result.isValid, true, JSON.stringify(result));
  assert.equal(result.payer, payer);
  console.log("Soroban SDK: direct transfer atomically consumed the owner's approval");
  console.log("Stellar exact verify: accepted the SDK custom authorization and local host events");
} finally {
  for (const reset of restore.reverse()) reset();
}
