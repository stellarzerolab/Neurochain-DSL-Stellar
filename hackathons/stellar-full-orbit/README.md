# Full Orbit · One approval. One payment. One service credit.

An agent proposes buying credits from Alice for five tokens. How can its
owner limit the agent to that exact payment, even if the agent changes the
recipient or sends the request twice?

## Live Testnet demo

[Run Full Orbit](https://stellarzerolab.com/full-orbit) in your browser.
The fixed, scripted purchase uses the real Stellar ONNX model, the local
Bazaar-style service catalog, a typed ActionPlan, Groth16 proof of a
synthetic private policy and a separate one-time owner approval. The x402
exact facilitator settles the five-NCPT transfer on Stellar Testnet using
NeuroChain's contract-account authorization adapter. The
local service delivers one order-bound credit after the confirmed payment.

Every successful run has its own prepared contract payer, proof, approval,
transaction hash and service order. Select **Verify it yourself** to inspect
the current evidence, explorer transaction and matching credit receipt.
The test-token payment is sponsored by the demo.

Two public browser runs were confirmed on 21 December 2026:

| Testnet ledger | Charged fee (stroops) | Payment | Local credit evidence |
| ---: | ---: | --- | --- |
| 6362931 | 23,868 | [Transaction aa8cba3e…](https://stellar.expert/explorer/testnet/tx/aa8cba3e206b52614091897f9c24bfbed41b27c7b738de98e0d6dcd4d3a18cca) | [Run receipt](https://stellarzerolab.com/api/full-orbit/live/receipt/b9d0e16a-e49b-4af0-9d1f-27a30fba964b) |
| 6362935 | 23,869 | [Transaction d061a119…](https://stellar.expert/explorer/testnet/tx/d061a119c2aff64d7949b99b0df943149e2a4ea014bc1cc5e9e3324c66947447) | [Run receipt](https://stellarzerolab.com/api/full-orbit/live/receipt/9cfec200-b376-4f02-98c5-e233de406797) |

Both received one credit for their own order, and both demonstrated
replay rejection. The on-chain record shows the payment and approval
consumption. The separate JSON record shows the service credit.
The [website and runner source](https://github.com/stellarzerolab/Neurochain-DSL-Website/tree/171b0c53ffd61c1c4518461712e17654ff76b8f2/full-orbit-server)
and the product source are public. The [offline route](#how-to-run) provides
a reproducible alternative with cached dependencies and bundled proofs.

## Competition scope and dated contribution log

**Stellar Hacks: Full Orbit, 14 December 2026 – 1 January 2027.** This submission is
the new working path from a tightly scoped agent purchase to verified
private policy, exact Soroban authorization, x402 Testnet payment and
one matching service credit, built on the existing NeuroChain project.
The official competition period begins on 14 December 2026 at 16:00 UTC and
ends on 1 January 2027 at 17:00 UTC. [Official rules](https://dorahacks.io/hackathon/stellar-hacks-full-orbit/rules).

### Pre-competition foundation

| Component | Evidence before the window |
| --- | --- |
| NeuroChain DSL for Stellar | The Rust CLI, REPL, API, local ONNX intent classification, typed ActionPlan and deterministic guardrails were already present. Public main before the submission window: [b40e1c2](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/b40e1c2437ff924d452648b2d95dccc69b4b3977) (10 Dec). |
| Earlier ZK and transfer groundwork | RISC Zero evaluator and Groth16 Soroban verification from [Real-World ZK](../stellar-real-world-zk/README.md), plus the initial offline one-time transfer test [c7a2370](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/c7a2370a1e9b76c633c42f080c7578b35e8666a0) (11 Dec). The existing x402/Bazaar groundwork and engine are also part of the foundation. |
| Existing project website | Website main before the submission window: [a9b76f0](https://github.com/stellarzerolab/Neurochain-DSL-Website/commit/a9b76f0c7f5f19da50e6a9269c6c2ec157809f43) (7 Dec). |

The [c03cc27 merge](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/c03cc27d786c63b23c76e7abd9519248a3360834)
on 14 December contains pre-existing branch work as well as the new
walkthrough in [43ff802](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/43ff80233fd83b166eaafbdad0e4667166c58025).
The original 11 December transfer test remains attributed to the
pre-competition work.

### Competition work and evidence (14–21 December checkpoint)

| Period | What was implemented during Full Orbit | Key commits | Demonstrated result |
| --- | --- | --- | --- |
| 14–16 Dec | New walkthrough, exact token and network binding, approval recovery checks, verifier routing, four-contract locked WASM build and gate interface. | [43ff802](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/43ff802), [fd63b25](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/fd63b25), [c389545](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/c389545), [7b97387](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/7b97387), [22a4b92](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/22a4b92), [14ed17a](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/14ed17a) | 16 Dec [Testnet transfer](https://stellar.expert/explorer/testnet/tx/fdb5cafde4515678fb4444cd9026cb6b94b3cc2e3c3422caa0269f97030026f4) moved 5 NCPT and consumed the approval in the same operation. SDK tests covered token, network, rollback and replay. |
| 17–18 Dec | Recorded-proof verification, custom x402 exact client authorization adapter, TTL-cost management, Protocol 30 SDK compatibility and dependency audit fixes. | [9cac559](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/9cac559), [4f7790c](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/4f7790c), [1991c34](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/1991c34), [ffcd6f8](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/ffcd6f8), [767c224](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/767c224), [e7ac325](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/e7ac325) | 18 Dec [confirmed x402 exact settlement](https://stellar.expert/explorer/testnet/tx/b73c3f358b3627ad49939e027df0e6226ea548ca3f2b578df0da09aedcdf0f7e) using NeuroChain's contract-account proof authorization adapter. |
| 18 Dec | Bound verified settlement evidence to the exact original service request, connected the Rust access gate with SQLite durability and built the complete offline workflow. | [50ae0b7](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/50ae0b7), [2a32718](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/2a32718), [c59e177](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/c59e177), [cd2f7ad](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/cd2f7ad) | The locked [offline demo](#the-connected-offline-request) verifies the proof, exact scope and a single service access, with concurrent/repeated access blocked. |
| 19–20 Dec | Delivered one local Bazaar service credit to a pre-bound order after real Testnet settlement. Connected the scripted agent flow and made the Soroban build path explicit. | [247c65d](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/247c65d), [f0f121e](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/f0f121e), [1dec10b](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/1dec10b), [aa52962](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/aa52962) | [19 Dec payment](https://stellar.expert/explorer/testnet/tx/ea89bf7901e456ba77a064e966d8d81369cc15ef7d8fe15e5f4c772f7a219792) and the [matching local credit receipt](testnet-credit-receipt.json). |
| 20–21 Dec | Published the full browser experience, then connected it to individual real Testnet payments with separate prepared proof and owner approval, durable live receipts and automatic pool replenishment. | [6fe00d2](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/6fe00d2), [9fb2084](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/9fb2084), [47b555e](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commit/47b555e), [website 85b4c3f](https://github.com/stellarzerolab/Neurochain-DSL-Website/commit/85b4c3f), [website 171b0c5](https://github.com/stellarzerolab/Neurochain-DSL-Website/commit/171b0c5) | [Two distinct verified public browser runs](#live-testnet-demo) created different transaction hashes and different one-credit orders. [Public status](https://stellarzerolab.com/api/full-orbit/live/status) reports the available payer pool. [CI 5/5](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/actions/runs/50756438969). |

The selected commits identify the concrete new contributions. The public
repositories retain the full [product](https://github.com/stellarzerolab/Neurochain-DSL-Stellar/commits/main/)
and [website](https://github.com/stellarzerolab/Neurochain-DSL-Website/commits/main/)
history. A time-window log is a useful index for further review:

```sh
git log --since-as-filter="2026-12-14T16:00:00Z" --until="2027-01-01T17:00:00Z" --format="%h author=%aI committed=%cI %s" main
```

Individual commit diffs and the dated evidence above identify what was
new during the submission window, including the distinction between the
earlier transfer test and its subsequent competition-period extension.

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
This was a bounded operator-run pilot. The separately verified public
browser runs above use the live Testnet runner.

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
the end of 15 January 2027, Finland time (15 January at 22:00 UTC), with a preparation fee ceiling of 10,000
Testnet XLM and a separate 150,000-stroop transfer cap. Provisioning
throughput depends on the local prover and Testnet availability. Existing
slots remain usable while the prover runs. The web service never creates
new owner approvals itself.

See the [competition scope and dated contribution log](#competition-scope-and-dated-contribution-log)
for the pre-competition foundation and the new Full Orbit work.

The live demo targets developers building agent payment workflows and
fixed-price digital services. A buyer can only use an exact owner permit;
the service checks that the confirmed payment belongs to the correct
order. The service catalog and credits are demonstration services. A
production service integration, independent user validation, and network
archival/restoration validation remain future work.

For a regression check of the report, including missing and duplicate
evidence, run `node --test hackathons/stellar-full-orbit/demo.test.mjs`.
The [SDK instructions](../stellar-real-world-zk/soroban/README.md#offline-one-time-transfer-test)
also cover the optional four-contract WASM run.
