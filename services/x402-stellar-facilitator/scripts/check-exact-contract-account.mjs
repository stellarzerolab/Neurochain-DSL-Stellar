import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

// Use the same CommonJS SDK instance as the pinned verifier so the
// in-process RPC responses replace its own transport methods.
const require = createRequire(import.meta.url);
const { ExactStellarScheme } = require("@x402/stellar/exact/facilitator");
const {
  Account, Address, Horizon, Networks, Operation, SorobanDataBuilder, StrKey,
  TransactionBuilder, rpc, scValToNative, xdr,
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

// Synthetic source and facilitator addresses consist of fixed public bytes.
// The envelope is unsigned. The address authorization came from the local
// Soroban host and carries public Groth16 evidence in its signature field.
const source = StrKey.encodeEd25519PublicKey(Buffer.alloc(32, 4));
const facilitator = StrKey.encodeEd25519PublicKey(Buffer.alloc(32, 5));
const transaction = new TransactionBuilder(new Account(source, "0"), {
  fee: "100", networkPassphrase: Networks.TESTNET,
}).addOperation(Operation.invokeHostFunction({
  func: xdr.HostFunction.hostFunctionTypeInvokeContract(transfer),
  auth: [authorization],
})).setTimeout(60).build();
assert.equal(transaction.signatures.length, 0);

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

let simulations = 0;
try {
  replace(http, "request", reject("HTTP"));
  replace(https, "request", reject("HTTPS"));
  replace(globalThis, "fetch", reject("fetch"));
  replace(rpc.Server.prototype, "simulateTransaction", async (input) => {
    simulations += 1;
    assert.equal(input.toXDR(), transaction.toXDR());
    // Contract events are from the successful host call. Fee, result
    // envelope and ledger timing stand in for the live RPC/Horizon response.
    return {
      _parsed: true, events, minResourceFee: "100",
      transactionData: new SorobanDataBuilder(),
      result: { auth: [authorization], retval: xdr.ScVal.scvVoid() },
    };
  });
  replace(rpc.Server.prototype, "getLatestLedger", async () => ({ sequence: snapshot.ledger }));
  replace(Horizon.Server.prototype, "ledgers", () => ({
    limit() { return this; },
    order() { return this; },
    async call() { return { records: [] }; },
  }));
  const verifier = new ExactStellarScheme([{
    address: facilitator,
    signAuthEntry: reject("auth signing"),
    signTransaction: reject("transaction signing"),
  }]);
  const payload = {
    x402Version: 2, accepted: requirements,
    payload: { transaction: transaction.toXDR() },
  };
  const result = await verifier.verify(payload, requirements);
  assert.deepEqual(blocked, []);
  assert.equal(simulations, 1);
  assert.equal(result.isValid, true, JSON.stringify(result));
  assert.equal(result.payer, payer);
  console.log("Soroban SDK: direct transfer atomically consumed the owner's approval");
  console.log("Stellar exact verify: accepted contract-account authorization and local host events");
} finally {
  for (const reset of restore.reverse()) reset();
}
