# Product readiness and manual acceptance

This is an evidence map, not a production-readiness certificate. It separates
what the repository can demonstrate offline from historical network evidence
and a current live check. Test output, a proof, a payment state and permission
to execute are different things.

## Verification boundaries

| Surface | Evidence | What it establishes | What it does not establish |
| --- | --- | --- | --- |
| Whole-product offline quickstart | `tests/product_local_quickstart.rs` and versioned quickstart fixtures | Discovery, access-state fixture, typed ActionPlan, policy decision, local ZK binding and an exact capability gate; all 12 authority fields remain false. | New proof generation, cryptographic verification, live payment or service dispatch. |
| Genuine Groth16 verification offline | `hackathons/stellar-real-world-zk/soroban/tests/groth16_proof.rs` | Regenerated RISC Zero 3.1.0 proofs verify through selector `e71e6620` for approved, requires-approval and blocked/exit-3 decisions in the Soroban SDK test environment. | Availability or state of any deployed contract now; production signing, execution or submission permission. |
| One-time transfer test in the Soroban SDK | [Offline transfer walkthrough](../hackathons/stellar-real-world-zk/soroban/README.md#offline-one-time-transfer-test) | A test gate binds the owner's approval to an exact token contract and network ID. It commits the transfer and the approval use together. Replay stays blocked after restoring a ledger snapshot and after SDK restoration of an expired storage entry. | Deployment of the test gate, real owner authorization or on-chain archival and restoration. |
| Historical ZK testnet record | `hackathons/stellar-real-world-zk/deployments/testnet.json` | The 2026-07-02 record identifies a three-contract testnet deployment, pinned hashes and three recorded read-only verification results. Its public bindings are checked against the archived receipts under `deployments/fixtures/2026-07-02/`. | A current live check, protection from network resets, a new deployment or a production security audit. |
| x402 exact contract-account Testnet settlement | [Confirmed transaction](https://stellar.expert/explorer/testnet/tx/b73c3f358b3627ad49939e027df0e6226ea548ca3f2b578df0da09aedcdf0f7e) | The locked x402 2.29.0 facilitator settled 5 NCPT to Alice with the Groth16 authorization adapter and a one-time owner approval. The approval was used in the same operation, replay was rejected, and the actual fee was 51,396 stroops. | Stock canonical-client contract-account support, live Bazaar service delivery and production operation. |
| Bazaar settled-access gate offline | [Rust and SQLite integration test](../services/x402-stellar-facilitator/README.md) | The Rust paid-call gate consumes a pre-bound synthetic settlement through the TypeScript SQLite journal. A different resource with identical payment terms is rejected, and concurrent/repeated attempts authorize exactly one correct service call. | Live pre-bound payment, production journal transport or actual service delivery. |
| Full Orbit connected offline request | [Full Orbit demo](../hackathons/stellar-full-orbit/README.md#the-connected-offline-request) | Bazaar discovery supplies the terms for the Rust ActionPlan, policy and SDK-verified Groth16 proof. After exact verification and simulated settlement, the local credits service delivers one credit to the registered order. Concurrent requests and replay leave one credit in SQLite. | Live delivery against a new pre-bound Testnet payment and production transport. |
| Full Orbit public Testnet purchase | [Live demo](https://stellarzerolab.com/full-orbit) and [two confirmed browser runs](../hackathons/stellar-full-orbit/README.md#live-testnet-demo) | Distinct contract payers and Groth16 proofs, x402 exact Testnet settlement, atomic approval consumption and one local credit for each bound order. Each run exposes its own transaction and credit receipt. | Mainnet operation, a third-party production Bazaar service, or external user acceptance. |
| x402 stock canonical client E2E | `examples/x402_stellar_conformance/readiness.json` | Canonical offline-reference evidence is checked, while `exact_canonical_client_e2e` remains `approval_blocked`. | An authorized successful live payment/verify/settlement E2E through the stock client. The three historical `outcome_unknown` attempts are not retried or reinterpreted. |
| Full manual acceptance with Ville | The sequence below and a dated project-memory acceptance record | What Ville actually tried, understood and observed across the existing product surfaces. | Completion merely because automated tests or an earlier partial UX pass succeeded. |

The historical deployment record is schema version 1, network `testnet`,
generated at `2026-07-02T13:51:25.0071028Z`, from source commit
`12ef1d45dce4dfc34bb9a911cda90c18bd61420f`. Its verifier dependency is pinned to
`e8ff6ea202db195352c0141ecc533ff649393fe4`. The manifest's
`read_only_verified=true` fields describe that recorded run; they are not a
live health signal. `tests/zk_guardrail_contract.rs` locks its structure, dated metadata,
scenario set, safety fields and proof/journal bindings without making requests.

The ZK package also documents historical hosted verification and separate
testnet attestations in its [README](../hackathons/stellar-real-world-zk/README.md)
and [submission evidence](../hackathons/stellar-real-world-zk/SUBMISSION.md).
Those are historical claims, not fresh observations from this offline check.

The whole-product quickstart intentionally continues to report
`cryptographicallyVerified=false`, `stellarVerificationRequired=true` and
`local_binding_only_cryptographic_stellar_verify_not_run`. A passing separate
Groth16 test must not change those fields. That command does not perform the
separate cryptographic test itself.

## Post-quantum migration readiness

Stellar verifies account authorization through signatures. NeuroChain checks
whether the agent's requested action satisfies policy and keeps execution
approval separate.

The 5 XLM planning case is the baseline. In a local MCP stdio check, policy
approved the original plan. Changing either the amount to 50 XLM or the
recipient caused Evaluate to reject the original ActionPlan hash. This
exercises plan integrity before policy evaluation. The unsigned XDR test
below also binds the approval fixture to the exact transaction, source
account, network and ActionPlan.

The migration test must preserve that approval boundary under the new
signature method. The operator sets which methods the signing path accepts.
Once a method is retired, an old approval or a request for that method must
fail closed. The separate Groth16 evidence in this repository covers a
Soroban contract call. Its proof system follows a separate migration track
with its own acceptance tests.

### Verify an ML-DSA-65 fixture offline

Run with Node.js 24.15 or later with ML-DSA support. This test verifies a public
NIST ACVP signature and rejects changed message bytes, changed or absent
context, and changed signature bytes.

```powershell
node --test tests/crypto_migration/ml_dsa_65.test.mjs
```

The fixture contains only public verification inputs. This test covers the
signature primitive. [Fixture source and license](../tests/crypto_migration/NIST-NOTICE.md).

### Review the unsigned 5 XLM transaction

The local test uses the Stellar SDK already locked in
`services/x402-stellar-facilitator`. Run with that workspace's existing
dependencies installed from its offline pnpm store.

```powershell
node --test tests/crypto_migration/stellar_payment_approval.test.mjs
```

The test builds and decodes a Stellar payment envelope and compares the
SDK transaction hash using the selected network passphrase. The test-local
approval binds the typed ActionPlan, exact unsigned transaction, policy
version, protection profile and expiry. Changes to the amount, recipient,
source, network, fee or ActionPlan are rejected. The test also checks
single-use approval by ID, retirement of standalone Ed25519 in a simulated
policy transition, and both verifier results in hybrid mode.

The approval, verifier outcomes and replay store in this test are fixtures.
They exercise a proposed signer-side contract with unsigned XDR. A real
signature over this transaction and the separate Groth16 migration require
their own verification evidence.

### Evaluate the standalone STARK candidate

The candidate uses the existing Soroban `purchase_credits` fixture and RISC
Zero's unwrapped `SuccinctReceipt`. The current Stellar seal encoder requires
a Groth16 receipt, so this test runs on a local host. The public journal binds
the typed ActionPlan, the policy commitment and version, the decision,
the guest image and the audit nullifier. The guest publishes the journal
without publishing the witness or policy rules.

With the RISC Zero 3.1.0 `r0vm`, guest toolchain and locked Cargo cache already
installed, run from the repository root in Linux or WSL:

```bash
RISC0_BUILD_LOCKED=1 RISC0_GUEST_LOGFILE=/dev/null RISC0_DEV_MODE=0 CARGO_NET_OFFLINE=true \
  unshare -Urn cargo test --offline --locked \
  --manifest-path hackathons/stellar-real-world-zk/risc0/Cargo.toml \
  -p neurochain-zk-risc0-host succinct_checkpoint::succinct_receipt_checkpoint \
  -- --ignored --exact --nocapture
```

The test uses the standalone prover's file mode and removes the scratch guest,
synthetic input and receipt when it finishes. It compares the new journal with
the checked-in Groth16 fixture, accounting for an image ID and nullifier
change if the rebuilt guest produces a different image.

A repeat of the same receipt is expected to fail after local nullifier
consumption. The nullifier includes the guest image ID, so a migration to a
new image still needs a rule that prevents the same action being accepted
across both images. Stellar verifier support and chain resource costs need
separate evidence. Local proving and verification timings cannot supply
Soroban transaction CPU, memory, or fee measurements.

On 2026-12-07, one WSL run produced a 223,554-byte serialized receipt with a
222,668-byte STARK seal. The checked-in Stellar Groth16 seal, including its
selector, is 260 bytes. The guest image ID matched, and the 164-byte journals
were identical. Proving took 102.087 s and SDK verification took 86 ms on
that host. Verification rejected a changed journal and a wrong image ID.
The host boundary allowed a separate approval flow, rejected a second
consumption with exit 4, and the Stellar encoder rejected the STARK receipt.

The candidate relies on the hash and FRI assumptions described by RISC Zero.
A Groth16 wrapper adds pairing-based security assumptions. The 3.0.5
measurement is historical compatibility evidence. A subsequent offline
3.1.0 run produced a 223,554-byte STARK receipt with a 164-byte journal.
The rebuilt evaluator image changed from the July deployment, which also
changed the nullifier. Soroban SDK verification of the regenerated
Groth16 receipts uses selector `e71e6620`. Network rollout and replay
across evaluator images remain separate. The build used for the bundled
receipts came from an isolated Linux source snapshot. A rebuild from the
Windows checkout mounted in WSL produced a different image ID with the
same lockfiles. Verify the exact image ID before using any generated proof
with a configured verifier. [Security](security.md) ·
[RISC Zero security release](https://github.com/risc0/risc0/releases/tag/v3.1.0) ·
[RISC Zero security model](https://dev.risczero.com/api/3.0/security-model).

## Repeat the local checks

Use cached locked dependencies. These commands do not download dependencies,
generate a proof, require a wallet, start a listener or contact Stellar:

```powershell
cargo test --offline --locked --test product_local_quickstart --test zk_guardrail_contract
cargo test --offline --locked --release --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml --test groth16_proof
```

If the required cache is missing, stop and report it. Do not silently turn an
offline check into a dependency download. These tests exercise existing public
proofs; they do not repeat the historical deployment or make a new receipt.

Dependency/security review remains separate. A successful root Cargo audit
does not cover every nested ZK lockfile. In particular the RISC Zero toolchain
and Soroban package have their own documented upstream advisory/warning scope;
see the [ZK package limitations](../hackathons/stellar-real-world-zk/README.md).
No production audit or underlying ActionPlan execution integration is claimed.

### Offline audit snapshot, 2026-11-03

These results used `cargo audit --no-fetch` and advisory database commit
`6420e392` dated 2026-08-27. The database was not refreshed: these are cached
findings, not a claim that all advisories through today's date were checked.

| Lockfile scope | Result with denied warnings | Recorded findings |
| --- | --- | --- |
| Root `Cargo.lock` | Pass with three documented ignores in this snapshot | `RUSTSEC-2024-0436`, `RUSTSEC-2025-0134`, `RUSTSEC-2026-0186` were exceptions in this run. |
| Soroban `Cargo.lock` | Fails the strict warning gate | Two unmaintained warnings: `derivative` / `RUSTSEC-2024-0388`, `paste` / `RUSTSEC-2024-0436`. No vulnerability advisory was reported by this cached scan. |
| RISC Zero `Cargo.lock` | Fails the strict vulnerability/warning gate | Three advisories: `rsa` / `RUSTSEC-2023-0071`, `ruint` / `RUSTSEC-2026-0220`, `tracing-subscriber` / `RUSTSEC-2025-0055`; three unmaintained warnings: `bincode`, `derivative`, `paste`. |

The `ruint` finding is present in the current locked RISC Zero dependency tree
and was missing from the earlier package summary. This does not by itself prove
an exploitable NeuroChain path. No dependency, lockfile or ignore was changed;
remediation and a refreshed advisory scan remain separate approval decisions.

## Manual acceptance with Ville

### Local walkthrough completed on 2026-11-21

The owner ran the human and JSON quickstarts, plan-only REPL and bundled ZK
examples, one-shot CLI, `.nc` example, MCP stdio smoke client, and Bazaar/x402
reference path. The REPL, CLI and `.nc` runs produced the same 5 XLM payment
plan. The reference paths produced the expected three decisions and gate calls
`1/0/0`, with service dispatch disabled.

Codex ran the three HTTP plan-only requests with the owner's approval on a
temporary `127.0.0.1` listener. The API returned the same plan with
`approved`, `requires_approval`, and `blocked` (allowlist code 3).
`underlying_action_submit_allowed` remained `false` in all three responses.
The listener was closed and its port was verified free of listeners.

The local technical checks passed. The owner accepted the local walkthrough
on 2026-11-22 and deferred independent developer testing. The walkthrough
established local ZK binding and fixture behavior.
Live Stellar verification, live x402 settlement and ActionPlan execution
remain outside its scope.

### Walkthrough procedure

The first pass is the whole existing product, not only a new isolated example.
Record each step as passed, failed, not run or approval-blocked, with the actual
output and Ville's usability observations. Do not mark a live or interactive
step passed from an automated fixture test.

1. Read the root README, then run the human-readable quickstart and compare its
   machine-readable view. Explain the three decisions, gate calls `1/0/0` and
   `Authority boundary: ALL FALSE` from the output.
2. Start the plan-only REPL, inspect `help` and `help all`, and enter a plain-text
   intent. Zero arguments and explicit `--repl` are plan-only; `--flow` is an
   advanced opt-in, not part of this first pass.
3. In that REPL run `zk.demo approved`, `zk.demo requires_approval`,
   `zk.demo blocked` and `zk status`. Compare the guidance and local-binding
   boundary. Do not replace these with `zk.stellar.verify` or an attestation.
4. Repeat planning through one-shot CLI and a checked-in `.nc` example from the
   [Stellar actions guide](stellar_actions_guide.md), without `--flow`. Compare
   typed fields, decisions and exit/reason semantics where the surfaces expose
   them. `--yes` is not a test shortcut.
5. Review the existing [MCP/API roles and contracts](product_surface_inventory.md).
   Include the read-only/no-submit MCP stdio surface in the walkthrough. An API
   in-process test is useful evidence, but is not a manual HTTP-server test:
   starting an HTTP/MCP listener needs separate approval.
6. Review the x402/Bazaar approved, requires-approval and blocked fixture paths
   in the same coordinator. Payment/proof/approval must not enable service
   dispatch, signer, wallet, shell, RPC, transaction or ActionPlan submission.
7. List remaining advanced/live steps explicitly. A current ZK network check,
   new proof generation requiring toolchain bootstrap, credentials, wallet use,
   signing, payment, settlement, attestation, consume, execution, listeners and
   deployment retain their own approval gates. Whole-product coverage does not
   grant those permissions.

The first command for Ville is still the existing entry point:

```powershell
cargo run --offline --locked --quiet --example product_local_quickstart -- --human
```

Fix observed friction, then repeat the affected step and its regression tests.
An independent developer's usefulness assessment comes after Ville's own
acceptance round; it is not a prerequisite for starting this walkthrough.
