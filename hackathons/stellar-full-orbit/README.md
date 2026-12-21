# Full Orbit · One approval, one transfer

An agent proposes buying credits from Alice for five tokens. How can its
owner limit the agent to that exact payment, even if the agent changes the
recipient or sends the request twice?

On **16 December 2026**, a Soroban gate transferred **5 NCPT** to Alice
on Stellar Testnet. Alice's test account submitted the `purchase_credits`
call. The tokens came from the gate's balance. The gate checked a Groth16 proof of a private policy
decision and a separate, single-use owner approval. One operation moved
the tokens and marked the approval used. The gate needs no SQL reservation
for this transfer.

[Owner approval](https://stellar.expert/explorer/testnet/tx/307c922ae69255022d93f794bdd010b0b8c80e8eb2a1fde6b8c77a2d28afd14f)
· [Transfer in ledger 6,285,295](https://stellar.expert/explorer/testnet/tx/fdb5cafde4515678fb4444cd9026cb6b94b3cc2e3c3422caa0269f97030026f4)

## x402 exact Testnet follow-up

On 18 December 2026, the x402 2.29.0 facilitator settled one direct NCPT
token transfer using the NeuroChain contract-account authorization adapter,
a Groth16 proof and an exact owner approval. The Testnet facilitator paid
the network fee within the approved 75,000-stroop ceiling.

| Confirmed state | Before | After |
| --- | ---: | ---: |
| Contract payer balance | 12 NCPT | 7 NCPT |
| Alice balance | 5 NCPT | 10 NCPT |
| Owner approval | Unused | Used |

The transfer and approval use are recorded in the same Soroban operation
at ledger 6316833. The actual charged fee was 51,396 stroops (0.0051396 XLM).
The x402 facilitator rejected reuse of the settled payload.
[Confirmed x402 settlement](https://stellar.expert/explorer/testnet/tx/b73c3f358b3627ad49939e027df0e6226ea548ca3f2b578df0da09aedcdf0f7e).

The offline report below reproduces the 16 December gate operation and
the local SDK tests. It also walks one Bazaar service request through
the NeuroChain ActionPlan, deterministic policy, Groth16 proof, x402
exact verification and delivery of a local service credit. The 18 December
Testnet receipt is separate evidence of actual payment settlement.

### One Testnet payment delivered one Bazaar credit

On 19 December, the facilitator paid Alice **5 NCPT** for order
`full-orbit-ncpt-credit-20261219-01`. Stellar confirmed the transfer in
ledger **6,334,061** and charged **23,818 stroops**. After confirmation,
the local Bazaar service recorded **one credit** for that order. Another
resource using the same payment received zero credits. Repeating the original
request after reopening the journal left the count at one.
[View the payment on Stellar Testnet](https://stellar.expert/explorer/testnet/tx/ea89bf7901e456ba77a064e966d8d81369cc15ef7d8fe15e5f4c772f7a219792).

The full offline demo rebuilds the [original order binding](testnet-credit-preflight.md)
and checks it against the [captured settlement and local delivery row](testnet-credit-receipt.json).
The explorer shows the token transfer. The service journal records the credit.

On 21 December, a new prospective payer and a newly generated Groth16 proof
completed another 5 NCPT x402 payment using a separate Testnet fee sponsor.
The unique order received one local credit in ledger **6,362,485**, with
**73,905 stroops** charged against the separately approved 90,000-stroop
ceiling. The network operation consumed the owner approval, and replay and
the other order were rejected. See the [new Testnet transaction](https://stellar.expert/explorer/testnet/tx/509e3731d134f6750d4e15ae17cacd3a4fb54d1014433a242eaa2aba6f2a8fe3)
and [its distinct Bazaar credit receipt](testnet-live-run-pilot-receipt.json).
This was a bounded operator-run pilot; the public browser demo uses the
existing offline runner.

## How to run

From the repository root, use Rust with Cargo, Node.js (tested with
Rust 1.93 and Node 24) and pnpm for the facilitator dependencies.
The Rust crates and TypeScript facilitator have their own lockfiles.
On a fresh machine, populate the caches and install the locked dependencies
once with network access.

```sh
cargo fetch --locked
cargo fetch --locked --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml
pnpm --dir services/x402-stellar-facilitator install --frozen-lockfile --ignore-scripts
```

With the dependencies already cached, an untouched checkout can prepare
its own Node dependency tree entirely offline:

```sh
pnpm --dir services/x402-stellar-facilitator install --offline --frozen-lockfile --ignore-scripts
pnpm --dir services/x402-stellar-facilitator run check:supply-chain
```

To check the Cargo cache for the current machine, add `--offline` and
`--target` with the host triple printed by `rustc -vV` to both `cargo fetch`
commands above. For example, on 64-bit Windows with MSVC the triple is
`x86_64-pc-windows-msvc`. The demo builds both Rust crates with
`--offline --locked` for the local host.

Then run this single offline command.

```sh
node hackathons/stellar-full-orbit/demo.mjs
```

Allow several minutes for the first release build. Expect **2 passed**
from the transfer checks and one `FULL_ORBIT_CHAIN` result with `grants: 1`
and `deliveries: 1`. Its `localCredit` identifies the simulated order. The
separate `Recorded Testnet payment` line and the HTML report show the 19 December
payment and the corresponding Bazaar order's one local credit.
Open the file URL printed at the end for an interactive report, or read the
same checks in the terminal. The report is self-contained. Only the optional
explorer links need internet access. A failed or incomplete run exits with an
error and creates no new report.

For the original transfer-only report with just the Soroban Cargo cache
and Node, run `node hackathons/stellar-full-orbit/demo.mjs --transfer-only`.

### The connected offline request

The offline session starts with a scripted agent goal, “Buy one service
credit from Alice at https://offline.invalid/credits for up to 5 test
tokens.” The agent calls the existing
`search_stellar_bazaar` MCP parity handler. The Rust catalog returns two
services. The agent chooses the requested resource, checks the quote
against its budget and asks `proxy_paid_stellar_call` for the order. The
unpaid response is `payment_required`.

The two services have identical payment terms. The successful native
Soroban SDK test supplies the token contract, recipient, amount,
authorization and contract events for the
offline x402 RPC responses. The discovery result supplies those exact terms
to the existing Rust intent slot builder, with a fixed `ContractInvoke`
classification. The canonical typed ActionPlan covers `purchase_credits`.
The deterministic evaluator runs the public synthetic policy for the
bundled Groth16 proof. The plan hash, decision and policy commitment all
match the proof journal. The SDK's real Groth16 verifier checks the proof,
and the account consumes the simulated owner's exact approval with the
direct token transfer, using the Testnet network ID in a local ledger.

The x402 client adapter constructs its unsigned payload for the discovered
resource. The pinned exact verifier checks the byte-identical authorization
and SDK events through in-process RPC responses. The demo then reserves the
verified payment-envelope digest and canonical Rust call digest together in
a temporary SQLite journal before recording a simulated submission and
ledger receipt. The Rust product reference coordinator checks discovery,
policy, proof binding and the actual journal-backed access gate. Each
access attempt opens a new process and SQLite connection. The paid-call MCP
handler returns the resulting code to the agent. On success the local service
returns the credit receipt with the exact request ID, resource key and call
digest. The agent checks those fields and the single credit before reporting
completion.

| Attempt | Observed result |
| --- | --- |
| Raise the price from five to six | Proof plan hash mismatch |
| Substitute a different recipient | Deterministic policy blocked |
| Payment pending | `settlement_pending` |
| Other resource, same price and recipient | `payment_required` |
| Two concurrent original requests with a successful receipt | One service credit delivered to the original order, one replay blocked |
| Replay from a new process | `access_replay_blocked` |

The local `deliver_credits` service sells one service credit for five SDK
test tokens. Before settlement, the demo records the order with its exact
resource, request ID and argument digest. After the simulated receipt, one
SQLite transaction consumes access and credits the order. The demo reopens
the database after the replay and checks the delivered order and credit count.
The SDK uses local `aaa` tokens and simulated owner authorization.

### 1. Inspect the recorded Testnet operation

| Recorded state | Before | After |
| --- | ---: | ---: |
| Gate balance | 12 NCPT | 7 NCPT |
| Alice balance | 0 NCPT | 5 NCPT |
| Approval for operation 1 | Unused | Used |

[The pilot test](pilot.rs) decodes [two public XDR records](pilot.json).
The first is the unsigned Stellar transaction signature payload, including
the network ID and the original call. The test recomputes the transaction
hash, checks the gate, token, amount and recipient, rebuilds the typed plan
and verifies the **original seal and journal** through the RISC Zero router
and Groth16 verifier. Flipping one bit in the journal's plan hash causes
verification to fail.

The second record is the single operation's `OperationMetaV2` from the
recorded v4 transaction metadata. The test checks the transfer event,
the gate balance, Alice's trustline and both versions of the persistent
approval. The approval binds the plan hash, token contract and network.
The separate metadata checksum detects changes to the fixture. The
transaction hash does not authenticate ledger metadata. The explorer links
allow an independent check while Testnet history is available.

| Pilot identifier | Public value |
| --- | --- |
| Transfer gate | `CDKLQCQNW36KNEEV3IBXXOUQXUOVDD2JAOHHWBIQDFHTKECSMSPDZROE` |
| NCPT token | `CC2QTZ7YLGANBZ7PTQVCO2LL2MHXNKCKT2DFC6PIB4CIVRUN5UCYLYHT` |
| Attestation | `CBCG43OAPXIQAO6B2JE6CHXRUJN26H5PALR3SZ26FUCNTXVOCAWL4SZH` |
| Router | `CA5MTUNCXTKOYW2UJXGPZI2552HRDB2US54Q4GOLJCMEGJIMWPTV4MA4` |
| Groth16 verifier | `CBJJCWZWCFPCDPG32CGA7Y5ZVUJY2RESTO6SFOG7USX4BQQYGCFM34FE` |

### 2. Try to break the approval

The [separate SDK test](../stellar-real-world-zk/soroban/tests/groth16_proof/transfer.rs)
uses a local asset (`aaa`), a different proof and simulated owner authorization.
Expand a case in the report to see the observed result and its explanation.

- A proof alone cannot move funds. Changing the amount, recipient, token
  contract or network leaves the original approval available.
- With only four tokens available, the token call fails and the usage
  marker rolls back. After funding, the matching transfer succeeds once.
- A second call fails, even after reloading the SDK ledger or restoring the
  archived approval. Alice keeps five tokens and Bob receives zero.

During the Testnet pilot, the missing approval, wrong network, wrong token,
changed amount or recipient and replay were checked with RPC simulations.
Only the successful transfer moved funds. Network-level archival and
restoration still need a separate check. This demo makes no live RPC call.
These historical and SDK transfer checks cover the transfer step. The
connected offline request above additionally checks x402 verification and
single-use service authorization with simulated settlement.

## What changed for Full Orbit

The public [Full Orbit web demo](https://stellarzerolab.com/full-orbit)
also supports a fixed Testnet purchase. Each successful web run claims its
own prepared Soroban payer, proof and unused owner approval. The service
verifies the proof and exact payment with Testnet RPC, signs only the fixed
five-NCPT transfer as a dedicated Testnet fee sponsor, and checks confirmed
transaction metadata before delivering a single local Bazaar credit.
The receipt contains the new transaction hash, ledger, charged fee, order
ID and credit. It remains inspectable after the run. Pending or uncertain
settlements are reconciled by hash without submitting another payment.

The web runner uses an operator-provisioned, replenishable pool of these
single-use Testnet payers. Visitors can run the demo without wallet keys.
Proofs and approvals are prepared per payer before its first use. The
offline commands above remain available for independent reproduction
without requiring a network, wallet or Testnet funding.

The operator can replenish the pool automatically with the
`services/x402-stellar-facilitator/scripts/full-orbit-refill.mjs` worker.
It checks the public remaining count and prepares another distinct payer
when the configured reserve is low. It generates and verifies the real
proof offline before using the existing local Testnet-only owner and
recipient aliases for the exact approval and funding. The preparation
budget and transaction outcomes are recorded durably before any submit.
An interrupted setup reconciles the recorded hash before progressing.
Only the verified public slot is sent to the server's atomic manifest
append helper. The local synthetic witness, aliases and credentials
stay on the operator's machine.

The Full Orbit competition configuration targets 16 unused payer slots
and replenishes them on a local scheduled worker. It is authorized through
29 December 2026 at 20:00 UTC, with a preparation fee ceiling of 10,000
Testnet XLM and a separate 150,000-stroop transfer cap. Provisioning
throughput depends on the local prover and Testnet availability. Existing
slots remain usable while the prover runs. The web service never creates
new owner approvals itself.

The [earlier ZK work](../stellar-real-world-zk/README.md) provided the DSL,
private policy evaluator, proof verification and a first offline transfer
test before the submission window. The 14–29 December work added token
contract and network checks, SDK recovery tests, verifier routing, a compiled
WASM chain and the deployed pilot gate interface. The December transfer,
its offline proof and ledger checks, and this report are the Full Orbit
demonstration. The earlier July deployment records describe a separate run.

For a regression check of the report, including missing and duplicate
evidence, run `node --test hackathons/stellar-full-orbit/demo.test.mjs`.
The [SDK instructions](../stellar-real-world-zk/soroban/README.md#offline-one-time-transfer-test)
also cover the optional four-contract WASM run.
