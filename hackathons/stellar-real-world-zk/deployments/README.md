# Deployment manifests

This directory holds public, secret-free deployment evidence for the ZK
Guardrail demo.

`testnet.json` records the 2026-07-02 testnet deployment. Its public
receipts are preserved under `fixtures/2026-07-02/` with selector
`73c457ba`. The current offline fixtures use selector `e71e6620`.

The following command documents the historical deployment procedure.
The script's WASM pins must be reviewed and updated before deploying the
current fixtures. It rejects a fixture/selector mismatch before network use.
The [evaluator cutover](evaluator-cutover.md) defines the replay and
history checks required before a rollout.

```powershell
powershell -ExecutionPolicy Bypass -File `
  hackathons/stellar-real-world-zk/scripts/deploy_testnet.ps1 `
  -Source nc-zk-testnet `
  -VerifierWasm path/to/groth16_verifier.wasm `
  -RouterWasm path/to/risc0_router.wasm `
  -Execute
```

The script is testnet-only, requires `-Execute`, verifies pinned WASM hashes,
authorizes the three bundled policy commitments, performs read-only Soroban
verification for every demo proof, and writes contract IDs plus reproducibility
metadata. It never writes a secret key, seed phrase, or key material.
