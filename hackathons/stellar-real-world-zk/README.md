# NeuroChain ZK Guardrail Attestation

This hackathon package proves that a known deterministic NeuroChain evaluator
checked a typed Stellar ActionPlan against a private owner policy. The proof
reveals the decision and its commitments, not the policy rules.

## Fresh clone build note

The repository root is the main NeuroChain CLI crate. To reproduce the
ZK/Soroban evidence without pulling the whole CLI build path first, run the ZK
package commands with an explicit manifest path:

```powershell
cargo test --release --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml
```

The same command is the shortest way to rebuild the Soroban test artifact and
run the real Groth16 fixture verification matrix from a fresh clone.

## Product flow

```text
agent intent
-> existing ContractInvoke label
-> typed ActionPlan
-> private policy + private audit nonce
-> RISC Zero guest evaluates guardrails
-> public journal + receipt
-> Soroban verifies the receipt and owner-authorized policy commitment
-> read-only result OR owner-only audit-nullifier consume
-> approved | blocked | requires_approval
```

Payment is optional ingress. Payment or a valid proof is never submit
permission. `requires_approval` remains a no-submit boundary.

## CLI and hosted demo bridge

The existing `neurochain-stellar` REPL now presents the complete proof story as
four explicit steps:

```text
zk.demo approved                  # local ActionPlan/journal binding
zk.stellar.verify approved        # Soroban proof check, --send no
zk.stellar.attest approved        # real testnet verification tx, --send yes
zk.stellar.consume approved       # local owner-only replay consume
```

`zk.stellar.verify` also accepts `requires_approval`, `blocked`, or `last`. It
compares the contract's action hash, policy commitment/version, decision,
exit/reason, approval bit and nullifier with the locally bound artifact before
showing success. It is repeatable and does not write state.

`zk.stellar.attest` is a separate testnet-only transaction command. It calls
the same permissionless `verify` method with `--send yes`, prints the ledger
transaction hash and StellarExpert link, and leaves the nullifier unused. It
never submits the underlying ActionPlan.

`zk.stellar.consume` is disabled in the remote REPL. Locally it requires flow,
confirmation and the contract owner's source alias. It submits only the
verification/nullifier transaction, not the ActionPlan represented by the
proof.

The ZK-enabled ARM64 build is deployed at
[`https://stellarzerolab.com/stellar-cli`](https://stellarzerolab.com/stellar-cli)
with the testnet application contract configured. The hosted REPL has verified
the `approved`, `requires_approval`, and `blocked` scenarios through read-only
Soroban calls. Remote nullifier consumption remains disabled.

## Submission materials

- [SUBMISSION.md](SUBMISSION.md) - judge-facing problem, ZK value, Stellar
  integration, evidence and limitations
- [ARCHITECTURE.md](ARCHITECTURE.md) - proof, trust and decision-boundary
  diagrams
- [SUBMISSION_CHECKLIST.md](SUBMISSION_CHECKLIST.md) - automated package gate
  and remaining manual submission items

## Package layout

```text
shared/      dependency-free Rust data contract and canonical encoding
guest/       dependency-free evaluator and commitment adapter
host/        dependency-free receipt verification and journal adapter
contracts/   dependency-free Soroban-style verification and replay boundary
soroban/     real Soroban SDK contract, verifier call and persistent replay state
e2e/         fixture-only guest -> host -> contract integration tests
fixtures/    public examples of typed inputs and journal outcomes
risc0/       real RISC Zero guest, receipt generation and host verification
scripts/     proof, localnet, package-gate and guarded testnet workflows
deployments/ secret-free deployment evidence created only after an approved run
```

## Public and private inputs

Public ActionPlan fields:

- `schema_version`
- `intent_label`, fixed to the existing `ContractInvoke` model label
- `action_kind`, fixed to `soroban_contract_invoke`
- `contract_id`
- `function`
- typed args, sorted by arg name
- `intent_confidence_bps`

Private policy fields:

- `policy_version`
- random 32-byte `commitment_salt`
- allowed contracts
- allowed `contract:function` pairs
- allowed assets
- allowed recipients
- maximum amount in minor units
- approval threshold in minor units
- minimum intent confidence in basis points

The private audit nonce is separate from the policy. It binds one evaluation
to one public `audit_nullifier` without becoming a reusable policy secret.

Public journal fields:

- `evaluator_image_id`
- `action_plan_hash`
- `policy_commitment`
- `policy_version`
- `decision_status`
- `exit_code`
- `reason_code`
- `requires_approval`
- `audit_nullifier`

## Stable decision semantics

| Decision | Exit | Reason | Submit meaning |
| --- | ---: | --- | --- |
| `approved` | `0` | `passed` | eligible for a later, separate approval/submit flow |
| `requires_approval` | `0` | `approval_threshold` | no submit |
| `blocked` | `3` | `allowlist` | no submit |
| `blocked` | `4` | `contract_policy` | no submit |
| `blocked` | `5` | `intent_safety` | no submit |

Invalid receipt, wrong image id and replay are rejected by the Soroban
verification boundary. They map to the existing exit `4` policy boundary but
are not valid guest-produced journal decisions.

The deterministic evaluator runs guardrails in this order:

1. ActionPlan and policy shape validation
2. contract allowlist, exit `3`
3. `contract:function` policy, exit `4`
4. required typed args and confidence, exit `5`
5. asset, recipient and maximum amount policy, exit `4`
6. inclusive approval threshold (`amount >= threshold`)

An invalid private policy is an exit `4` policy failure. A missing or wrongly
typed `amount`, `asset` or `recipient` is an exit `5` intent-safety failure.

## Canonical encoding

`shared/src/lib.rs` is the contract source of truth. All integers use
big-endian encoding. Variable-length byte strings use a big-endian `u32`
length prefix. Lists use a big-endian `u32` item count. Typed args and policy
lists must be strictly lexicographically sorted and deduplicated.

Domain separators:

- `NC_ZK_ACTION_PLAN_V1\0`
- `NC_ZK_PRIVATE_POLICY_V1\0`
- `NC_ZK_PUBLIC_JOURNAL_V1\0`
- `NC_ZK_AUDIT_NULLIFIER_V1\0`

The RISC Zero guest hashes the ActionPlan and policy preimages with SHA-256.
No JSON byte representation is hashed. This avoids whitespace, key-order and
number-format ambiguity.

Typed value tags:

- `1`: address, encoded as a length-prefixed UTF-8 string
- `2`: bytes, encoded as length-prefixed raw bytes
- `3`: symbol, encoded as a length-prefixed UTF-8 string
- `4`: `u64`, encoded as eight big-endian bytes

Decision and reason numeric tags are fixed in `shared/src/lib.rs` and are used
by the Soroban decoder.

## Current milestone

Implemented:

- shared types and canonical encoding
- existing `ContractInvoke` label binding
- private policy shape
- public journal shape
- dependency-free deterministic guardrail evaluator
- dependency-free guest input/output adapter with a required SHA-256 provider
- real RISC Zero 3.1.0 guest using the existing deterministic evaluator
- SHA-256 commitments computed inside the RISC Zero guest
- genuine Groth16 receipt generation with development mode disabled
- Stellar verifier-compatible `seal`, image ID and journal digest artifact
- real Soroban SDK application contract using the pinned verifier interface
- genuine Groth16 proof verification through the pinned verifier contract in
  the Soroban SDK test environment
- selector-based dispatch through the pinned real verifier router to the
  Groth16 verifier contract in the Soroban SDK test environment
- historical Protocol 26 localnet deployment and invocation through the full application
  -> router -> Groth16 verifier chain with a genuine public proof
- historical approved Stellar testnet deployment of the legacy chain, with
  all three bundled policy scenarios verified through read-only simulations
- owner-authorized policy commitment/version registry with owner-only mutation
- permissionless read-only proof verification without nullifier consumption
- owner-authenticated consume that prevents public-proof nullifier front-running
- typed CLI/REPL bridge that fails closed if the Soroban result differs from
  the locally bound ActionPlan or journal
- genuine `requires_approval` Groth16 proof through the same router/verifier
  chain, with exit `0` and an explicit no-submit next step
- genuine private-policy allowlist block proof through the same chain, with
  decision `blocked`, exit `3` and reason `allowlist`
- one-command proof-only video rehearsal with an explicit fail-closed offline
  Protocol 26 localnet opt-in
- localnet replay rejection and cryptographically invalid proof rejection
- read-only `/api/stellar/zk-attestation/view` inspection that binds the typed
  ActionPlan to the public journal without granting submit permission
- strict no-allocation journal decoding inside Soroban WASM
- verifier call before any replay-state read or write
- persistent audit-nullifier consume with maximum network TTL extension
- serialized receipt verification through the host and contract boundaries
- approved receipt E2E with replay rejected as exit `4`
- strict public journal decoder and host receipt-verifier provider boundary
- dependency-free attestation/replay boundary with atomic nullifier consume
- fixture-only cross-crate E2E coverage for decisions, tamper and replay
- read-only local toolchain preflight for Rust, Stellar and RISC Zero
- exit `0` / `3` / `4` / `5` semantic validation
- audit nullifier preimage binding
- JSON fixture matrix and tests

Not implemented yet:

- long-lived state-maintenance/restore policy beyond the network maximum TTL
- production security audit and underlying ActionPlan submit integration

The cached strict dependency audit for the 3.1.0 host lockfile reports
`RUSTSEC-2023-0071` (`rsa`),
`RUSTSEC-2026-0220` (`ruint`) and `RUSTSEC-2025-0055` (`tracing-subscriber`),
plus unmaintained-crate warnings for `bincode`, `derivative` and `paste`.
These are not ignored findings and do not by themselves establish an
exploitable application path. This milestone remains a hackathon prototype,
not a production-audited package.
The same cached scan reports no vulnerability advisory for the Soroban test
lock, but its strict warning gate fails on `RUSTSEC-2024-0388` (`derivative`)
and `RUSTSEC-2024-0436` (`paste`). The advisory cache is dated 2026-08-27;
it was not refreshed and is not a current production-security assessment.
See the [product evidence map](../../docs/product_readiness.md) for the audit
scope and the separate local, cryptographic, historical-testnet and live
verification boundaries.

The current `risc0/host` runner proves and verifies a real receipt locally,
serializes it, then passes it through the existing host and dependency-free
contract boundaries. The Soroban SDK application contract separately verifies
the exported proof with Nethermind's Groth16 verifier built with the
[RISC Zero 3.1.0 parameters](soroban/vendor/stellar-risc0-verifier/README.md)
in the Soroban SDK test environment. A valid receipt only makes an approved action
eligible for a later, separate approval flow.

The runner accepts `-Scenario approved` (default),
`-Scenario requires_approval` or `-Scenario blocked_allowlist`. It writes the
corresponding ignored artifact under `risc0/target/`. Each local artifact
contains only public proof material:

- `seal_hex`: Groth16 seal with the verifier-router selector prefix
- `image_id_hex`: expected 32-byte evaluator image ID
- `journal_hex`: canonical public NeuroChain journal
- `journal_digest_hex`: SHA-256 of the raw journal bytes

The private policy, commitment salt and audit nonce are not written to the
artifact. The Soroban application contract hashes `journal_hex`, calls the
configured verifier address through the pinned router interface with the
seal/image/digest tuple, decodes the journal and checks the owner-authorized
policy commitment/version. Its read-only method returns the result without a
write; its owner-only method atomically consumes the audit nullifier.
`fixtures/groth16_approved.json`,
`fixtures/groth16_requires_approval.json` and
`fixtures/groth16_blocked_exit_3.json` contain the corresponding public proof
material as reproducible regression fixtures for selector `e71e6620`.
Tests cover Nethermind's mock verifier, direct cryptographic verification, and
selector-based dispatch through the pinned router. The current offline route
rejects the legacy selector, an altered journal, a mismatched evaluator image,
and replay within one image. The Protocol 26 localnet runner reproduces the
historical stack using its archived receipts and WASM hashes.

### Rebuild the evaluator used in the bundled receipts

The current receipts use evaluator image ID
`1c3b5ba42c66008b54debeab6dd46fd3d84d90f91f0a6ba9a34ea3782847abe1`.
The guest's loadable data contains absolute Rust source paths. Compiling out
of a different checkout or Cargo registry path can change the image ID even
when the source and lockfiles match.

The offline reproduction on Ubuntu/WSL x86-64 used Git-archived ZK sources,
Cargo 1.96.0, RISC Zero Rust 1.94.1 (`06e01cb0d`), its C++ toolchain
2024.1.5, and `r0vm` 3.1.0. It mapped the archived ZK source tree to the
same absolute path as the original fixture build, with the same Cargo registry
source path. Those paths are build inputs. Record them with the toolchain
versions when producing receipts.

On the fixture-build machine, set `archive_root` to the extracted Git archive's
ZK source root, `zk_root` to the original absolute ZK source path, and `target`
to an absolute, empty build-output directory. Run from the repository root
with the original Cargo cache available under `HOME`. The original source
directory must exist as a mount point. Use a private mount and network namespace
and put the pinned `r0vm` and Cargo 1.96.0 in `PATH` first:

```bash
unshare --user --map-root-user --mount --net bash -euc '
  mount --bind "$1" "$2"
  cd "$2/risc0"
  exec env -i HOME="$HOME" PATH="$PATH" RUSTUP_TOOLCHAIN=stable-x86_64-unknown-linux-gnu \
    RISC0_BUILD_LOCKED=1 CARGO_INCREMENTAL=0 CARGO_NET_OFFLINE=true \
    cargo build --offline --locked --target-dir "$3" -p neurochain-zk-risc0-methods
' -- "$archive_root" "$zk_root" "$target"
program="$target/riscv-guest/neurochain-zk-risc0-methods/neurochain-zk-risc0-guest/riscv32im-risc0-zkvm-elf/release/neurochain-zk-risc0-guest.bin"
python3 hackathons/stellar-real-world-zk/scripts/check_evaluator_image.py "$program"
```

Use the pinned `r0vm` in `PATH` or pass it with `--r0vm`. The two
independent builds at the original path produced the same program SHA-256
`f8268ca13dcffb6af6bd2f69452c67bdc61806116886f8f2618d9aa480de4b71`.
The check computes the program's image ID and compares it with all three
bundled receipts. It does not generate a proof or call Stellar. Treat a
different image ID as a separate evaluator. A rollout still requires a
replay boundary covering both evaluator images.

For a caller-selected typed ActionPlan and private policy, use the private-file
mode instead of editing host source:

```powershell
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_risc0_e2e.ps1 `
  -InputPath C:\private\neurochain-zk-input.json `
  -CheckInput

powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_risc0_e2e.ps1 `
  -InputPath C:\private\neurochain-zk-input.json `
  -OutputPath C:\private\neurochain-zk-public-proof.json
```

`risc0/private_input.example.json` documents the strict input schema with a
public synthetic witness. Real commitment salts, policy rules and audit nonces
must stay outside the repository. Matching `private_input*.json` files are
ignored except for the explicit example. The generated output contains only
the public seal, image ID, journal and digest and can be inspected with
`zk.verify`. Network verification requires a separately configured deployment
with matching verifier parameters and evaluator image.

## Local checks

Fresh clone note: run the ZK/Soroban checks through the manifests below. The
repository root is the main NeuroChain CLI crate, not a ZK-only Cargo
workspace, so a root `cargo build` is not the shortest proof path for this
package.

The preflight script only inspects local commands and Rust targets. It never
installs tools, changes configuration or accesses a network. RISC Zero may be
native or in WSL2; the default WSL distribution is `Ubuntu`. The current WSL
runner checks for `r0vm` 3.1.0. Use `-RiscZeroBinDir` for a separately
unpacked toolchain. Groth16 proving with the CPU backend uses Docker and the
upstream `risczero/risc0-groth16-prover:v2026-10-20.1` image. For local
readiness, preflight checks that the tag resolves to the same image as the
pinned linux/amd64 digest. The runner validates the actual prover version
and the output selector.

```powershell
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/zk_toolchain_preflight.ps1
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/zk_toolchain_preflight.ps1 -Format Json
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/zk_toolchain_preflight.ps1 -RequireReady
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/zk_toolchain_preflight.ps1 -WslDistribution Ubuntu -RequireReady
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_risc0_e2e.ps1
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_risc0_e2e.ps1 -Scenario requires_approval
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_risc0_e2e.ps1 -Scenario blocked_allowlist
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_soroban_localnet_e2e.ps1
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_soroban_localnet_e2e.ps1 -Scenario requires_approval
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/run_soroban_localnet_e2e.ps1 -Scenario blocked_allowlist
```

The Soroban runner uses the official Stellar Quickstart image in a standalone
Protocol 26 localnet. It pins the verifier source commit, checks the expected
WASM SHA-256 values, deploys the verifier, router and application contracts,
exercises read-only/consume/replay/invalid-proof paths, and removes its temporary
local identity and container in `finally`. It does not connect to testnet or
mainnet.

The historical testnet deployment command is recorded below. The script's
WASM pins refer to the legacy verifier and its preflight rejects the current
receipt set before network use.

```powershell
powershell -ExecutionPolicy Bypass -File hackathons/stellar-real-world-zk/scripts/deploy_testnet.ps1 `
  -Source nc-zk-testnet `
  -VerifierWasm path/to/groth16_verifier.wasm `
  -RouterWasm path/to/risc0_router.wasm `
  -Execute
```

It is hard-limited to testnet, requires explicit `-Execute`, verifies pinned
WASM hashes, authorizes all bundled policy commitments, runs read-only checks,
and writes a secret-free deployment manifest. Do not run it without explicit
network-submit approval.

The historical deployment is recorded in [`deployments/testnet.json`](deployments/testnet.json).
Its NeuroChain application contract is
`CAAHGPTAPNSUC67NIU2M23BB5RSMK6RMYAH7ISATOKYLRHTNC7QJUN5B`; the manifest also
pins the router, verifier, evaluator image ID, WASM hashes and all three
read-only verified policy bindings. No underlying ActionPlan was submitted.

The read-only API view accepts `typed_action_plan.json` plus the public proof
artifact. It recomputes the canonical ActionPlan hash, validates the journal
digest, image ID and journal semantics, and exposes the attested decision. It
does not cryptographically verify the Groth16 seal: the response therefore sets
`cryptographically_verified = false`, `stellar_verification_required = true`
and `execution.submit_allowed = false`. The real cryptographic check remains
the Soroban verifier boundary demonstrated by the localnet runner.

RISC Zero's official readiness check is `cargo risczero --version` after an
`rzup install`. Stellar contract builds require a current Rust toolchain,
Stellar CLI and the `wasm32v1-none` target.

```powershell
cargo fmt --manifest-path hackathons/stellar-real-world-zk/shared/Cargo.toml --check
cargo test --manifest-path hackathons/stellar-real-world-zk/shared/Cargo.toml
cargo clippy --manifest-path hackathons/stellar-real-world-zk/shared/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path hackathons/stellar-real-world-zk/guest/Cargo.toml --check
cargo test --manifest-path hackathons/stellar-real-world-zk/guest/Cargo.toml
cargo clippy --manifest-path hackathons/stellar-real-world-zk/guest/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path hackathons/stellar-real-world-zk/host/Cargo.toml --check
cargo test --manifest-path hackathons/stellar-real-world-zk/host/Cargo.toml
cargo clippy --manifest-path hackathons/stellar-real-world-zk/host/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path hackathons/stellar-real-world-zk/contracts/Cargo.toml --check
cargo test --manifest-path hackathons/stellar-real-world-zk/contracts/Cargo.toml
cargo clippy --manifest-path hackathons/stellar-real-world-zk/contracts/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path hackathons/stellar-real-world-zk/e2e/Cargo.toml --check
cargo test --manifest-path hackathons/stellar-real-world-zk/e2e/Cargo.toml
cargo clippy --manifest-path hackathons/stellar-real-world-zk/e2e/Cargo.toml --all-targets -- -D warnings
cargo test --test zk_guardrail_contract
cargo test --release --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml
cargo clippy --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml --all-targets -- -D warnings
stellar contract build --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml
```

The RISC Zero runner uses WSL2 by default, explicitly removes
`RISC0_DEV_MODE`, and builds the host with RISC Zero's `disable-dev-mode`
feature. It also validates the generated artifact field allowlist, lengths,
hex encoding and journal digest. A successful run prints:

```text
receipt_verified=true
decision=approved
exit_code=0
next_step=eligible_for_separate_approval_flow
replay=blocked_exit_4
proof_kind=groth16
stellar_artifact=target/neurochain-zk-stellar-proof.json
stellar_artifact_valid=true
```
