# Soroban host dependency compatibility experiment

These copies let the two existing Soroban host releases use the patched RustCrypto dependencies while keeping their matching guest and protocol versions. The main Soroban package uses host 25.0.1 and SDK 25.1.0. The sample contract uses host 23.0.1.

| Published crate | Upstream source | SHA-256 of the original crates.io archive |
| --- | --- | --- |
| `soroban-env-host 25.0.1` | [stellar/rs-soroban-env](https://github.com/stellar/rs-soroban-env/tree/efa6a238cd6f43c1dc8c0c8435e6b1121521973a/soroban-env-host) | `43af5d53c57bc2f546e122adc0b1cca6f93942c718977379aa19ddd04f06fcec` |
| `soroban-env-host 23.0.1` | [stellar/rs-soroban-env](https://github.com/stellar/rs-soroban-env/tree/73dee74640fd5b3f60d5e130fccdc035d80ce76c/soroban-env-host) | `b9766c5ad78e9d8ae10afbc076301f7d610c16407a1ebb230766dbe007a48725` |
| `soroban-sdk 25.1.0` | [stellar/rs-soroban-sdk](https://github.com/stellar/rs-soroban-sdk/tree/86c50a1ea4f87b40add3064ff9df95c7553565c5/soroban-sdk) | `b1262aa83e99a0fb3e8cd56d6e5ca4c28ac4f9871ac7173f65301a8b9a12c20f` |

Both hosts use the RustCrypto ECDSA 0.17 and curve 0.14 APIs. Their compatibility edits update signature decoding and SEC1 point serialization calls, and initialize the Ed25519 test signing key from the existing deterministic test RNG. The SDK's test utilities use the same Ed25519 dependency as its host. The consuming packages lock `crypto-bigint 0.7.12` and `curve25519-dalek 5.1.1` to address [RUSTSEC-2026-0387](https://rustsec.org/advisories/RUSTSEC-2026-0387.html) and [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html).

Each copy includes the upstream Apache 2.0 license. Cargo resolves these copies through the consuming packages' `[patch.crates-io]` entries and checks their resolved dependencies through the two consuming lockfiles.
