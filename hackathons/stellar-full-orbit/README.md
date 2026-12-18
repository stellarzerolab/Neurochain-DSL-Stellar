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

The offline report below continues to reproduce the 16 December gate
operation and local tests. The 18 December follow-up established exact
payment settlement. A live Bazaar service delivery is still open.

## How to run

From the repository root, use Rust with Cargo and Node.js (tested with
Rust 1.93 and Node 24). No npm install, wallet, Stellar CLI, server or
environment variables are required. The Soroban crate has its own lockfile.
On a fresh machine, populate its cache once with network access.

```sh
cargo fetch --locked --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml
```

With those dependencies cached, run this single offline command.

```sh
node hackathons/stellar-full-orbit/demo.mjs
```

Allow several minutes for the first release build. Expect **2 passed**.
Open the file URL printed at the end for an interactive report, or read the
same checks in the terminal. The report is self-contained. Only the optional
explorer links need internet access. A failed or incomplete run exits with an
error and creates no new report.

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
It covers the transfer step. Delivery of service credits, an agent with live
wallet access and x402 settlement remain outside the offline report.

## What changed for Full Orbit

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
