import { createHash } from "node:crypto";
import { OfflineSettlementJournal } from "../../src/offline-settlement-journal.js";

// Test-only subprocess: the Rust test supplies the canonical call binding.
// Payment context and ledger observations are synthetic trusted fixture data.
const [, , mode, path, network, callDigest] = process.argv;
if (!path || network !== "stellar:testnet" || !callDigest) {
  throw new Error("missing offline Bazaar fixture arguments");
}
const request = {
  reservationId: "offline-rust-bazaar-1",
  network,
  callDigest,
  paymentRequestDigest: createHash("sha256").update("synthetic x402 request").digest("hex"),
} as const;
const transactionHash = "b".repeat(64);

if (mode === "record") {
  using journal = OfflineSettlementJournal.create(path);
  const reserved = journal.reserveBazaar(request);
  if (!reserved?.recordSubmission({ ...reserved.attempt, transactionHash })) {
    throw new Error("failed to record synthetic settlement submission");
  }
  process.stdout.write(JSON.stringify({ status: "recorded" }));
} else if (mode === "pending" || mode === "consume") {
  using journal = OfflineSettlementJournal.open(path);
  const result = journal.consumeBazaarAccess(request, {
    network,
    transactionHash,
    status: mode === "pending" ? "PENDING" : "SUCCESS",
    ledger: 42,
  });
  process.stdout.write(JSON.stringify(result));
} else {
  throw new Error("unknown offline Bazaar fixture operation");
}
