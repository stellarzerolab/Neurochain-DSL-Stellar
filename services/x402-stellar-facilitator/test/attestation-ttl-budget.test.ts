import assert from "node:assert/strict";
import test from "node:test";

import { assessAttestationTtlMaintenance } from "../src/attestation-ttl-budget.js";

const ledger = 10_000;
const state = {
  ledger,
  maxTtl: 3_110_400,
  instanceLiveUntil: ledger + 1_866_240,
  codeLiveUntil: ledger + 1_866_240,
};
const budget = 2_100_000_000n;
const estimate = { ledger, extendTo: 2_488_320, resourceFeeStroops: 1_657_911_303n };

test("the maintenance clock precedes payment renewal and uses the shorter TTL", () => {
  const planned = assessAttestationTtlMaintenance(state, budget, estimate);
  assert.equal(planned.status, "within_budget");
  assert.equal(planned.paymentThreshold, 1_555_200);
  assert.equal(planned.maintenanceThreshold, 1_866_240);
  assert.equal(planned.extendTo, 2_488_320);
  assert.equal(planned.estimatedFeeStroops, 1_657_911_403n);
  const oneShorter = { ...state, instanceLiveUntil: ledger + planned.extendTo };
  assert.equal(assessAttestationTtlMaintenance(oneShorter, budget, estimate).status, "within_budget");
  const bothExtended = { ...oneShorter, codeLiveUntil: ledger + planned.extendTo };
  assert.equal(assessAttestationTtlMaintenance(bothExtended, budget).status, "not_due");
});

test("the separate budget includes the base fee and rejects an excess of one stroop", () => {
  const exactly = { ...estimate, resourceFeeStroops: budget - 100n };
  assert.equal(assessAttestationTtlMaintenance(state, budget, exactly).status, "within_budget");
  const excess = { ...estimate, resourceFeeStroops: budget - 99n };
  assert.equal(assessAttestationTtlMaintenance(state, budget, excess).status, "over_budget");
});

test("missing and stale estimates require a fresh maintenance estimate", () => {
  assert.equal(assessAttestationTtlMaintenance(state, budget).status, "estimate_required");
  for (const changed of [{ ledger: ledger - 1 }, { extendTo: 1_866_240 }]) {
    assert.equal(
      assessAttestationTtlMaintenance(state, budget, { ...estimate, ...changed }).status,
      "estimate_required",
    );
  }
});

test("expired state and invalid amounts have no renewal budget decision", () => {
  assert.equal(
    assessAttestationTtlMaintenance({ ...state, codeLiveUntil: ledger - 1 }, budget, estimate).status,
    "state_expired",
  );
  assert.throws(() => assessAttestationTtlMaintenance(state, 0n), /budget/);
  assert.throws(() => assessAttestationTtlMaintenance(state, budget, {
    ...estimate, resourceFeeStroops: -1n,
  }), /resource fee/);
  assert.throws(() => assessAttestationTtlMaintenance({ ...state, maxTtl: -1 }, budget), /TTL/);
});
