# RISC Zero dependency experiment

These are local compatibility patches for an offline Full Orbit experiment.
The host and guest manifests select them through their workspace lockfiles.

| Upstream package | crates.io archive SHA-256 | Local change |
|---|---|---|
| `ark-relations 0.5.1` | `ec46ddc93e7af44bcab5230937635b06fb5744464dd6a7e7b083e80ebd274384` | Use `tracing-subscriber 0.3.24` and the current span callback name. |
| `rzup 0.5.2` | `96909a7ea8fdf7e18da727d7facbc43eea8a4f77635e7ec75a69794dede16fb6` | Use `rsa 0.10.0` and its SHA-256 type. Adapt the existing test and publishing calls to the current random number generator API. |

The vendored sources retain their original notices and license terms.
The active lockfile for the `rzup` dependency is the parent RISC Zero
workspace lockfile. Package version numbers identify the upstream sources.
Remove these patches when compatible upstream releases are available.

The Full Orbit Testnet runner uses an existing prover and pinned evaluator.
The candidate test uses an image ID obtained from the rebuilt guest and
registers it in a local Soroban SDK environment. The existing pinned-evaluator
test continues to require the original image ID.
