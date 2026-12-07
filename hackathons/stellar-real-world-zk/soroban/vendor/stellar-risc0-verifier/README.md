# Stellar Groth16 verifier for RISC Zero 3.1.0

The verifier and build utilities come from Nethermind's
[`e8ff6ea` revision](https://github.com/NethermindEth/stellar-risc0-verifier/tree/e8ff6ea202db195352c0141ecc533ff649393fe4)
under [Apache-2.0](LICENSE). The manifests retain the dependencies for those
two packages. The upstream tests use legacy receipts. NeuroChain's Soroban
integration tests verify the regenerated receipts and the legacy rejection.
The interface and router use the same pinned upstream revision directly.

`parameters.json` uses the control root, BN254 control ID and verification
key from [RISC Zero's 3.1.0 release source](https://github.com/risc0/risc0-ethereum/tree/ff30da77ba4afdd496290ebebedb205348b15d83/contracts/src/groth16).
`ControlID.sol` supplies the two control constants and `Groth16Verifier.sol`
supplies the key coordinates. The existing build script derives selector
`e71e6620` from these parameters.
