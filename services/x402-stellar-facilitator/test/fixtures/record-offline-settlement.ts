import { writeSync } from "node:fs";
import { OfflineSettlementJournal } from "../../src/offline-settlement-journal.js";

// Simulate losing a worker without a graceful database close. No transport.
const [, , path, reservationId, requestDigest, transactionHash] = process.argv;
if (!path || !reservationId || !requestDigest) throw new Error("missing fixture arguments");
const journal = OfflineSettlementJournal.open(path);
const attempt = { reservationId, requestDigest, network: "stellar:testnet" } as const;
const record = journal.reserve(attempt);
if (!record) process.exit(0);
writeSync(1, "simulated-call");
if (transactionHash && !record({ ...attempt, transactionHash })) process.exit(2);
process.exit(0);
