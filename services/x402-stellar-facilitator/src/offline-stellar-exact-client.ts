import type { PaymentRequirements, SchemeNetworkClient } from "@x402/core/types";
import {
  Account,
  Address,
  BASE_FEE,
  Networks,
  Operation,
  StrKey,
  TransactionBuilder,
  authorizeEntry,
  contract,
  nativeToScVal,
  xdr,
} from "@stellar/stellar-sdk";

export type OfflineExactApproval = Readonly<Pick<PaymentRequirements, "asset" | "amount" | "payTo">> & {
  readonly network: "stellar:testnet";
  readonly payer: string;
  readonly expiresAtLedger: number;
};

export interface OfflineExactInput {
  readonly approved: OfflineExactApproval;
  readonly ledger: number;
  readonly unsignedAuthEntryXdr: string;
  readonly seal: Uint8Array;
  readonly journal: Uint8Array;
}

/**
 * Assemble x402 v2 exact payloads from local, trusted approval and recorded
 * invocation data. The Soroban payer contract checks the proof and spends
 * its stored approval during execution.
 */
export class OfflineStellarExactClient implements SchemeNetworkClient {
  readonly scheme = "exact";
  readonly #approved: OfflineExactApproval;
  readonly #unsignedAuthEntryXdr: string;
  readonly #proof: xdr.ScVal;

  constructor({ approved, ledger, unsignedAuthEntryXdr, seal, journal }: OfflineExactInput) {
    if (
      approved.network !== "stellar:testnet" ||
      !StrKey.isValidContract(approved.payer) ||
      !StrKey.isValidContract(approved.asset) ||
      !(StrKey.isValidEd25519PublicKey(approved.payTo) || StrKey.isValidContract(approved.payTo))
    ) {
      throw new Error("Offline Stellar exact requires a testnet contract payer, token and recipient");
    }
    if (
      !/^[1-9][0-9]{0,38}$/.test(approved.amount) ||
      BigInt(approved.amount) > (1n << 127n) - 1n
    ) {
      throw new Error("Approved amount must be a positive i128 string");
    }
    if (
      !Number.isInteger(ledger) || ledger < 0 ||
      !Number.isInteger(approved.expiresAtLedger) ||
      approved.expiresAtLedger <= ledger || approved.expiresAtLedger > 0xffff_ffff
    ) {
      throw new Error("Owner approval must expire at a future ledger");
    }
    if (seal.length === 0 || journal.length === 0) {
      throw new Error("Owner-approved transfer requires proof evidence");
    }
    this.#approved = { ...approved };
    this.#unsignedAuthEntryXdr = unsignedAuthEntryXdr;
    this.#proof = xdr.ScVal.scvMap([
      new xdr.ScMapEntry({
        key: xdr.ScVal.scvSymbol("journal"),
        val: xdr.ScVal.scvBytes(Buffer.from(journal)),
      }),
      new xdr.ScMapEntry({
        key: xdr.ScVal.scvSymbol("seal"),
        val: xdr.ScVal.scvBytes(Buffer.from(seal)),
      }),
    ]);
  }

  async createPaymentPayload(x402Version: number, requirements: PaymentRequirements) {
    const approved = this.#approved;
    if (
      x402Version !== 2 ||
      requirements.scheme !== this.scheme ||
      requirements.network !== approved.network ||
      requirements.asset !== approved.asset ||
      requirements.amount !== approved.amount ||
      requirements.payTo !== approved.payTo ||
      requirements.extra.areFeesSponsored !== true
    ) {
      throw new Error("Payment terms do not match the approved Stellar exact transfer");
    }
    if (
      !Number.isInteger(requirements.maxTimeoutSeconds) ||
      requirements.maxTimeoutSeconds < 1 || requirements.maxTimeoutSeconds > 0xffff_ffff
    ) {
      throw new Error("Stellar exact requires a positive transaction timeout");
    }

    const transfer = new xdr.InvokeContractArgs({
      contractAddress: Address.fromString(approved.asset).toScAddress(),
      functionName: "transfer",
      args: [
        Address.fromString(approved.payer).toScVal(),
        Address.fromString(approved.payTo).toScVal(),
        nativeToScVal(BigInt(approved.amount), { type: "i128" }),
      ],
    });
    const entry = xdr.SorobanAuthorizationEntry.fromXDR(this.#unsignedAuthEntryXdr, "base64");
    const credentials = entry.credentials();
    const invocation = entry.rootInvocation();
    const fn = invocation.function();
    if (
      credentials.switch().name !== "sorobanCredentialsAddress" ||
      invocation.subInvocations().length !== 0 ||
      fn.switch().name !== "sorobanAuthorizedFunctionTypeContractFn" ||
      !fn.contractFn().toXDR().equals(transfer.toXDR())
    ) {
      throw new Error("Recorded authorization must bind the single approved token transfer");
    }
    const address = credentials.address();
    if (
      Address.fromScAddress(address.address()).toString() !== approved.payer ||
      address.signature().switch().name !== "scvVoid"
    ) {
      throw new Error("Recorded authorization must be unsigned and belong to the approved payer");
    }

    const authorizedEntry = await authorizeEntry(
      entry,
      async () => ({ signatureScVal: this.#proof }),
      approved.expiresAtLedger,
      Networks.TESTNET,
    );
    const transaction = new TransactionBuilder(new Account(contract.NULL_ACCOUNT, "0"), {
      fee: BASE_FEE,
      networkPassphrase: Networks.TESTNET,
    }).addOperation(Operation.invokeHostFunction({
      func: xdr.HostFunction.hostFunctionTypeInvokeContract(transfer),
      auth: [authorizedEntry],
    })).setTimeout(requirements.maxTimeoutSeconds).build();
    return { x402Version, payload: { transaction: transaction.toXDR() } };
  }
}
