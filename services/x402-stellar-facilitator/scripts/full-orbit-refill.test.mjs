import assert from "node:assert/strict";
import test from "node:test";
import { setupBudgetUsed, trustlineTarget } from "./full-orbit-refill.mjs";

test("the setup budget includes every submitted transaction, even a failed or uncertain one", () => {
  const first = { name: "mint", stage: "submitted", hash: "a".repeat(64), feeBid: "1000" };
  const second = { name: "approve", stage: "submitted", hash: "b".repeat(64), feeBid: "2000" };
  const records = [first, { ...first, stage: "confirmed" }, second, { ...second, stage: "failed" }];
  assert.equal(setupBudgetUsed(records), 3000n);
  assert.throws(() => setupBudgetUsed([...records, first]));
  assert.throws(() => setupBudgetUsed([{ ...first, feeBid: "-1" }]));
});

test("Alice's trustline grows only to cover a rolling pool and in-flight payments", () => {
  const line = { is_authorized: true, balance: "30.0000000", buying_liabilities: "0.0000000", limit: "50.0000000" };
  assert.equal(trustlineTarget(line, 16, 4), "120.0000000");
  assert.equal(trustlineTarget({ ...line, limit: "120.0000000" }, 16, 4), null);
  assert.equal(trustlineTarget({ ...line, buying_liabilities: "1.0000001" }, 16, 4), "121.0000001");
  assert.throws(() => trustlineTarget({ ...line, is_authorized: false }, 16, 4));
});
