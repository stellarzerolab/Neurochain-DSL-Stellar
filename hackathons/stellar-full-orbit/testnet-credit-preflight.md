# Prepare one Testnet payment for one Bazaar credit

The [pinned order](testnet-credit-order.json) buys one local service credit for 5 NCPT (50,000,000 minor units). Its resource is `https://offline.invalid/credits` and its tool is `deliver_credits`. The order pins the prospective contract payer derived from the issuer's public address and deployment salt, Alice's address, the NCPT contract and the Testnet network.

## Reproduce the preparation

Run these commands from the facilitator directory with its locked dependencies installed.

```sh
node node_modules/typescript/bin/tsc -p tsconfig.json
node scripts/prepare-testnet-credit.mjs
node --test scripts/prepare-testnet-credit.test.mjs
```

The Rust catalog produces the exact call digest. The x402 v2 offer, payer, credit count and fee limits produce the payment request digest. The journal binds both digests to the network. The output must match the order's pinned `expectedRequestDigest`. The rehearsal uses a disposable SQLite database, two resources with identical payment terms, and a synthetic receipt. It reads back one credit for the original order after replay.

## Read the Testnet state

The operator's local `public-proof.json` for the pinned journal digest belongs in `hackathons/stellar-real-world-zk/soroban/target/testnet-bazaar-order-20261219/`. It was generated and verified offline for the prospective payer. The following command reads it and queries Testnet.

```sh
node scripts/prepare-testnet-credit.mjs --inspect-testnet
```

Exit 2 lists missing on-chain prerequisites and leaves the fee unmeasured. Once the prerequisites hold, the command simulates the unsigned direct transfer with authorization enforced, checks the permit transition, and runs the pinned x402 exact verifier. The total ceiling is **75,000 stroops**, including a 1,000-stroop inclusion bid. The maximum resource fee is **74,000 stroops**. An error in simulation, a restore requirement, an underfunded envelope or an over-budget result stops the check.

## Conditions for a separately approved payment

1. Prepare the pinned test account, its NCPT balance, authorized policy, unused permit for 5 NCPT to Alice, and at least 5 NCPT of receivable trustline capacity. Re-run the read-only check.
2. Before any settlement attempt, compare the actual x402 payload's resource and accepted terms with the pinned offer. Verify the direct transfer, source, proof and permit. Require the exact order digest. Reserve that order with `reserveBazaarCredit` in the operator's durable journal and retain the original one-shot submission recorder.
3. Recheck the unsigned facilitator envelope, its fresh simulation and total fee against the cap before signing. Record its transaction hash before a single submission. An uncertain outcome requires reconciliation using that hash.
4. Confirm the recorded transaction independently on Testnet. Check its successful result, exact token movement and permit use. Pass the matching observation and original binding to `deliverBazaarCredit`. Verify one stored credit for the paid order. The other resource and replay must receive zero.

The preparation command ends at the unsigned check. This order settled on
19 December and its permit was consumed. The [recorded payment and delivery](testnet-credit-receipt.json)
can be inspected offline with the [Full Orbit demo](README.md#how-to-run).

## Preparation for distinct demo runs

The published web demo currently runs in isolation. A Testnet-enabled version
needs a distinct, unused contract payer for each purchase. The existing
single-approval account cannot issue a second approval, even after expiry.

`prepareLiveCreditOrder` takes a server-generated UUID and an operator-selected
deployment salt. It derives the prospective Testnet payer, binds the new
Bazaar order using the existing Rust coordinator and retains the 5 NCPT
amount, Alice's recipient address and the 75,000-stroop transfer fee ceiling.
`prepareLiveCreditProofInput` constructs a synthetic policy witness for the
new payer and the existing RISC Zero host. The owner still must authorize
the new policy commitment and separately approve the exact transfer.

`checkLivePaymentOffer` checks the unsigned x402 payload against the prepared
order, including the direct token transfer and the payer's authorization
context. It is an additional binding check before the existing canonical
facilitator verification and does not provide authorization to submit.

Run the local rehearsal with locked, installed dependencies:

```sh
node node_modules/typescript/bin/tsc -p tsconfig.json
node --test scripts/prepare-testnet-credit.test.mjs scripts/prepare-live-credit.test.mjs
```

The new test prepares two prospective payers and orders using the SDK client
and the existing Rust call binding. Simulated ledger observations yield one
credit for each matching order in the same journal. The test rejects a
reused payer slot, a swapped payload or receipt, pending settlement and replay
after reopening the journal. The payload-binding test uses deliberately
opaque proof bytes and does not verify a new Groth16 proof.

After generating a proof for a prospective payer with the existing RISC Zero
host, verify it in the local Soroban SDK against the pinned evaluator, the
exact `purchase_credits` plan and the genuine Groth16 verifier. Set
`NC_FULL_ORBIT_PROOF_PATH` to the local public proof file and
`NC_FULL_ORBIT_TEST_PAYER` and `NC_FULL_ORBIT_TEST_RECIPIENT` to the expected
public addresses. From the repository root, run:

```sh
cargo test --offline --locked --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml --test groth16_proof generated_live_credit_proof_matches_the_prospective_payer -- --ignored --exact
```

This verifies the proof against the exact expected plan, checks the current
router selector and rejects tampering. It does not create owner approval or
submit a transaction.

The `inspectLiveTestnetCreditOrder` entry point accepts the new run UUID,
selected deployment salt, generated public proof and a separate public
fee-sponsor address. It uses the same
read-only RPC simulation and exact facilitator checks as the recorded order
and requires separate authorization for network access. The old proof digest
and malformed proof metadata are rejected before contacting RPC.

The default transfer ceiling is 75,000 stroops. A separately authorized
operator override must be passed explicitly to preparation, validation and
the read-only preflight. It changes the payment request digest and thus the
settlement reservation. A higher ceiling cannot be accepted by the default
validation call.

Before any public live run, the selected payer needs deployed code, a genuine
matching proof, an authorized policy, a valid unused owner approval and
sufficient balance. The recipient needs sufficient trustline capacity. The
operator must use a bounded Testnet-only fee sponsor and the persistent
journal. A run must display its own independently confirmed transaction
hash and matching delivered credit. An unavailable slot or unknown settlement
must stop the run, and the previous recorded receipt remains historical.
