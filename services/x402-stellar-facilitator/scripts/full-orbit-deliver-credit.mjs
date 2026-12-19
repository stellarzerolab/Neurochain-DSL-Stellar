import { parentPort, workerData } from "node:worker_threads";
import { OfflineSettlementJournal } from "../dist/src/offline-settlement-journal.js";

const { path, reservation, binding, observation } = workerData;
const journal = OfflineSettlementJournal.open(path);
try {
  parentPort.postMessage(journal.deliverBazaarCredit(reservation, binding, observation));
} finally {
  journal.close();
}
