import { BASE_FEE } from "@stellar/stellar-sdk";

export interface AttestationTtlState {
  readonly ledger: number;
  readonly maxTtl: number;
  readonly instanceLiveUntil: number;
  readonly codeLiveUntil: number;
}

export interface AttestationMaintenanceEstimate {
  readonly ledger: number;
  readonly extendTo: number;
  readonly resourceFeeStroops: bigint;
}

export type AttestationMaintenanceStatus =
  | "not_due"
  | "state_expired"
  | "estimate_required"
  | "within_budget"
  | "over_budget";

/**
 * Assess a dedicated maintenance fee estimate for the attestation instance
 * and its WASM code. The operator supplies a separate per-renewal budget.
 * The estimate must be for that maintenance operation and ledger.
 */
export function assessAttestationTtlMaintenance(
  state: AttestationTtlState,
  maintenanceBudgetStroops: bigint,
  estimate?: AttestationMaintenanceEstimate,
) {
  const maxUint32 = 0xffff_ffff;
  const { ledger, maxTtl, instanceLiveUntil, codeLiveUntil } = state;
  if (
    ![ledger, maxTtl, instanceLiveUntil, codeLiveUntil].every(
      (value) => Number.isInteger(value) && value >= 0 && value <= maxUint32,
    ) ||
    maxTtl < 5 ||
    ledger + maxTtl > maxUint32
  ) {
    throw new Error("Invalid attestation TTL state");
  }
  if (
    typeof maintenanceBudgetStroops !== "bigint" ||
    maintenanceBudgetStroops <= 0n ||
    maintenanceBudgetStroops > BigInt(maxUint32)
  ) {
    throw new Error("Maintenance budget must be a positive uint32 stroop amount");
  }
  if (estimate && (
    typeof estimate.resourceFeeStroops !== "bigint" || estimate.resourceFeeStroops < 0n
  )) {
    throw new Error("Invalid maintenance resource fee");
  }

  const paymentThreshold = Math.floor(maxTtl / 2);
  const maintenanceThreshold = Math.floor(maxTtl * 3 / 5);
  const extendTo = Math.floor(maxTtl * 4 / 5);
  const remainingTtl = Math.min(instanceLiveUntil, codeLiveUntil) - ledger;

  let status: AttestationMaintenanceStatus;
  let estimatedFeeStroops: bigint | null = null;
  if (remainingTtl < 0) {
    status = "state_expired";
  } else if (remainingTtl > maintenanceThreshold) {
    status = "not_due";
  } else if (!estimate || estimate.ledger !== ledger || estimate.extendTo !== extendTo) {
    status = "estimate_required";
  } else {
    estimatedFeeStroops = estimate.resourceFeeStroops + BigInt(BASE_FEE);
    status = estimatedFeeStroops <= maintenanceBudgetStroops ? "within_budget" : "over_budget";
  }

  return {
    status,
    remainingTtl,
    paymentThreshold,
    maintenanceThreshold,
    extendTo,
    estimatedFeeStroops,
    maintenanceBudgetStroops,
  };
}
