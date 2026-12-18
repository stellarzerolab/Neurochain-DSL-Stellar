import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

import { xdr } from "@stellar/stellar-sdk";
import { ExactStellarScheme } from "@x402/stellar/exact/facilitator";

import { inspectOfflineUpstreamApi } from "../src/upstream-api-smoke.js";

test("imports canonical upstream facilitator APIs without network authority", () => {
  const originalFetch = globalThis.fetch;
  let fetchCalls = 0;
  globalThis.fetch = (() => {
    fetchCalls += 1;
    throw new Error("offline_smoke_network_forbidden");
  }) as typeof fetch;

  try {
    const snapshot = inspectOfflineUpstreamApi();
    assert.equal(snapshot.coreConstructor, "x402Facilitator");
    assert.equal(snapshot.stellarConstructor, "ExactStellarScheme");
    assert.deepEqual(snapshot.coreMethods, ["register", "getSupported", "verify", "settle"]);
    assert.deepEqual(snapshot.stellarMethods, ["getExtra", "getSigners", "verify", "settle"]);
    assert.equal(snapshot.emptySupportedKinds, 0);
    assert.equal(snapshot.emptySupportedExtensions, 0);
    assert.equal(snapshot.emptySupportedSignerNetworks, 0);
    assert.equal(snapshot.networkAccessAllowed, false);
    assert.equal(snapshot.credentialUseAllowed, false);
    assert.equal(snapshot.signingAllowed, false);
    assert.equal(snapshot.settlementAllowed, false);
    assert.equal(snapshot.transactionSubmitAllowed, false);
    assert.equal(snapshot.actionPlanSubmitAllowed, false);
  } finally {
    globalThis.fetch = originalFetch;
  }

  assert.equal(fetchCalls, 0);
});

test("upstream Stellar scheme refuses an empty signer set", () => {
  assert.throws(() => new ExactStellarScheme([]), /At least one signer is required/);
});

test("the pinned SDK decodes a Protocol 30 Testnet ledger header", () => {
  // Public Testnet ledger 6316330, captured from getLatestLedger.
  // SDK 16.2.0 could not decode the StellarValue extension (discriminant 3).
  const encoded = [
    "AAAAHruEzLpb74yyZBEx3KbKNbVm2KOU9HKHvx1+RiHughEjtRd3UPQMOITLWqLFt5R6fGOZ",
    "l+f8rb9c7oRta6c859IAAAAAayVHuQAAAAAAAAADAAABoomgK/0AAAAAtV0Qsrt9KE7VwDp",
    "HpeG1kMkPV4NVRxzEUHu+ggTSPIsAAABARLkUm/hBBc4NUGecd9dTHDazPzssaui1hZb2Cg",
    "QxL+eYkNduMr1ugyitcz1jUqud7W/zBuyWqVS1+Bp3GgipCo2TPqnHvtnnIiqH6q/GCr5",
    "glFl7lA0QuOwf05Ay+t0Kw6kX1fmbpnX9VJ2aq4MZFJ990mBG+uO1sgNobcwjEcQAYGEq",
    "DeC2s6dkAAAAADB2o1DdxAAAAAAAAAAAABTGNwAAAGQATEtAAAAAyPfrY076rfGsH7/qSYvs",
    "VgHI4NsiMJjInL66j+DaG4s2DVQzwSXUyPopJm/mlX9lJjBVkcWpktOHolv5+PPXEESz7",
    "RgoBNorTLTE5T1Ni+9hEiRr7VMjcgQXmUQ3THnp89agLr30gwHyZqrZeJzjR4hxJnYj1fq",
    "pC48clitFun9VAAAAAA==",
  ].join("");
  const header = xdr.LedgerHeader.fromXDR(encoded, "base64");
  assert.equal(header.ledgerVersion(), 30);
  assert.equal(header.ledgerSeq(), 6316330);
  assert.equal(header.scpValue().ext().switch().name, "stellarValueSignedMs");
  assert.equal(header.toXDR("base64"), encoded);
});

test("exact facilitator uses the same pinned Stellar SDK resolution", () => {
  const localRequire = createRequire(import.meta.url);
  const facilitatorRequire = createRequire(
    localRequire.resolve("@x402/stellar/exact/facilitator"),
  );
  assert.equal(
    facilitatorRequire.resolve("@stellar/stellar-sdk"),
    localRequire.resolve("@stellar/stellar-sdk"),
  );
});
