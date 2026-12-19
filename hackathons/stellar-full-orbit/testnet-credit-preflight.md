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
