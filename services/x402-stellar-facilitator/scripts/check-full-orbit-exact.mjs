// Optional cross-check of the recorded pilot against the pinned x402 verifier.
// The signed envelope is unnecessary. Only the original unsigned call is tested.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { Networks, scValToNative, xdr } from "@stellar/stellar-sdk";
import { ExactStellarScheme } from "@x402/stellar/exact/facilitator";

const fixture = new URL("../../../hackathons/stellar-full-orbit/pilot.json", import.meta.url);
const { transaction_signature_payload: base64 } = JSON.parse(readFileSync(fixture, "utf8"));
const bytes = Buffer.from(base64, "base64");
assert.equal(
  createHash("sha256").update(bytes).digest("hex"),
  "fdb5cafde4515678fb4444cd9026cb6b94b3cc2e3c3422caa0269f97030026f4",
);
const payload = xdr.TransactionSignaturePayload.fromXDR(bytes);
assert.deepEqual(payload.networkId(), createHash("sha256").update(Networks.TESTNET).digest());
const tx = payload.taggedTransaction().tx();
assert.equal(tx.operations().length, 1);
const operation = tx.operations()[0].body().invokeHostFunctionOp();
assert.equal(operation.auth().length, 0);
const call = operation.hostFunction().invokeContract();
const gate = scValToNative(xdr.ScVal.scvAddress(call.contractAddress()));
const [id, token, amount, payTo] = call.args().map(scValToNative);
assert.equal(call.functionName().toString(), "purchase_credits");
assert.equal(id, 1n);
assert.equal(amount, 50_000_000n);
assert.notEqual(token, gate);
const transaction = xdr.TransactionEnvelope.envelopeTypeTx(
  new xdr.TransactionV1Envelope({ tx, signatures: [] }),
).toXDR("base64");

let forbiddenCalls = 0;
const deny = async () => {
  forbiddenCalls++;
  throw new Error("offline check cannot use a signer or network");
};
const verifier = new ExactStellarScheme([{
  address: "GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF",
  signAuthEntry: deny,
  signTransaction: deny,
}], { rpcConfig: { url: "http://127.0.0.1:9" } });

const originalFetch = globalThis.fetch;
globalThis.fetch = deny;
try {
  // The gate address is a negative control to isolate the function check.
  // It is never offered as a token or used to construct a payment.
  for (const [asset, reason] of [[token, "wrong_asset"], [gate, "wrong_function_name"]]) {
    const requirements = {
      scheme: "exact", network: "stellar:testnet", asset, amount: amount.toString(),
      payTo, maxTimeoutSeconds: 60, extra: { areFeesSponsored: true },
    };
    const result = await verifier.verify(
      { x402Version: 2, accepted: requirements, payload: { transaction } },
      requirements,
    );
    assert.equal(forbiddenCalls, 0);
    assert.equal(result.isValid, false);
    assert.equal(result.invalidReason, "invalid_exact_stellar_payload_" + reason);
    console.log(asset === token ? "NCPT contract" : "Gate control", result.invalidReason);
  }
} finally {
  globalThis.fetch = originalFetch;
}
