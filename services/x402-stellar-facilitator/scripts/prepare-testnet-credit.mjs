import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Address, Asset, Contract, Networks, StrKey, TransactionBuilder, hash, nativeToScVal, rpc, scValToNative, xdr } from "@stellar/stellar-sdk";
import { x402Client } from "@x402/core/client";
import { ExactStellarScheme } from "@x402/stellar/exact/facilitator";
import { OfflineStellarExactClient } from "../dist/src/offline-stellar-exact-client.js";
import { bindBazaarSettlementRequest } from "../dist/src/settlement-evidence.js";

const root = new URL("../../../", import.meta.url);
export const order = JSON.parse(readFileSync(new URL("hackathons/stellar-full-orbit/testnet-credit-order.json", root)));
const rpcUrl = "https://soroban-testnet.stellar.org";
const asset = new Asset("NCPT", order.owner);
const previousPayer = "CD3Y2BWQGF3FEHJTAZ77SKW2NDB6HPRRQE7IF6TMUKYZ2QDWGBI7YVDW";
const instanceKey = xdr.ScVal.scvLedgerKeyContractInstance();
const approvalKey = xdr.ScVal.scvSymbol("approval");
const minor = value => {
  assert.match(value, /^\d+\.\d{7}$/);
  return BigInt(value.replace(".", ""));
};
const sha = (tag, value) => createHash("sha256").update(tag + "\0").update(JSON.stringify(value)).digest("hex");
const proofFile = new URL("hackathons/stellar-real-world-zk/soroban/target/testnet-bazaar-order-20261219/public-proof.json", root);

export function withinCap(resourceFee, envelopeFee) {
  if (![resourceFee, envelopeFee].every(fee => typeof fee === "string" && /^\d+$/.test(fee))) return false;
  const required = BigInt(resourceFee) + BigInt(order.inclusionFeeStroops);
  return required <= BigInt(envelopeFee) && BigInt(envelopeFee) <= BigInt(order.maxTransactionFeeStroops);
}

export function checkPaymentOffer(payment, prepared) {
  assert.equal(prepared.requestDigest, order.expectedRequestDigest);
  assert.equal(payment.x402Version, 2);
  assert.deepEqual(payment.resource, prepared.offer.resource, "x402 resource changed");
  assert.deepEqual(payment.accepted, prepared.offer.accepts[0], "x402 terms changed");
}

export function prepareOrder(resourceUrl = order.resourceUrl) {
  assert.equal(order.network, "stellar:testnet");
  assert.equal(order.amount, "50000000");
  assert.equal(order.credits, 1);
  assert.equal(order.maxTransactionFeeStroops, 75000);
  assert.equal(order.asset, asset.contractId(Networks.TESTNET));
  const preimage = xdr.HashIdPreimage.envelopeTypeContractId(new xdr.HashIdPreimageContractId({
    networkId: hash(Buffer.from(Networks.TESTNET)),
    contractIdPreimage: xdr.ContractIdPreimage.contractIdPreimageFromAddress(new xdr.ContractIdPreimageFromAddress({
      address: Address.fromString(order.owner).toScAddress(), salt: Buffer.from(order.payerSalt, "hex"),
    })),
  }));
  assert.equal(StrKey.encodeContract(hash(preimage.toXDR())), order.payer);
  const payment = { scheme: "exact", network: order.network, amount: order.amount, asset: order.asset,
    payTo: order.payTo, maxTimeoutSeconds: 90 };
  const requirements = { ...payment, extra: { areFeesSponsored: true } };
  const args = { amount: order.amount, asset: "NCPT", recipient: order.payTo };
  const call = { schemaVersion: 1, requestId: order.requestId, resourceKey: `mcp:${resourceUrl}#${order.toolName}`,
    arguments: { intent_text: `Invoke contract ${order.payer} function purchase_credits args=${JSON.stringify(args)}`, network: order.network } };
  const resource = { url: resourceUrl, description: "One local Full Orbit service credit", mimeType: "application/json" };
  const candidate = { schemaVersion: 1, x402Version: 2, resource, input: { type: "mcp", toolName: order.toolName }, payment };
  const result = spawnSync("cargo", ["run", "--offline", "--locked", "--quiet", "--example", "full_orbit_bazaar", "--", "bind-order"], {
    cwd: fileURLToPath(root), input: JSON.stringify({ candidate, call }) + "\n", encoding: "utf8", windowsHide: true,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, result.stderr);
  const binding = JSON.parse(result.stdout);
  const offer = { x402Version: 2, resource, accepts: [requirements] };
  const reservation = { reservationId: order.requestId, network: order.network, callDigest: binding.callDigest,
    paymentRequestDigest: sha("full-orbit-testnet-credit-offer-v1", { offer, payer: order.payer,
      credits: order.credits, maxFee: order.maxTransactionFeeStroops, inclusionFee: order.inclusionFeeStroops }) };
  const { requestDigest } = bindBazaarSettlementRequest(reservation);
  if (resourceUrl === order.resourceUrl) assert.equal(requestDigest, order.expectedRequestDigest, "pinned order changed");
  return { binding, reservation, offer, requestDigest };
}

function contractKey(addr, key) {
  return xdr.LedgerKey.contractData(new xdr.LedgerKeyContractData({
    contract: Address.fromString(addr).toScAddress(), key, durability: xdr.ContractDataDurability.persistent(),
  }));
}

async function ledgerState(server) {
  const keys = [contractKey(previousPayer, approvalKey), contractKey(order.payer, instanceKey), contractKey(order.payer, approvalKey)];
  const { entries, latestLedger } = await server.getLedgerEntries(...keys);
  const value = key => entries.find(entry => entry.key.toXDR().equals(key.toXDR()))?.val.contractData().val();
  const permit = key => value(key) ? scValToNative(value(key)) : null;
  const response = await fetch("https://horizon-testnet.stellar.org/accounts/" + order.payTo, { signal: AbortSignal.timeout(15000) });
  assert.ok(response.ok, "Testnet trustline lookup failed");
  const account = await response.json();
  assert.equal(account.account_id, order.payTo);
  const line = account.balances.find(b => b.asset_code === "NCPT" && b.asset_issuer === order.owner);
  const room = line && line.is_authorized ? minor(line.limit) - minor(line.balance) - minor(line.buying_liabilities) : 0n;
  const oldPermit = permit(keys[0]);
  const payerInstance = value(keys[1])?.instance();
  if (payerInstance) {
    assert.equal(payerInstance.executable().wasmHash().toString("hex"), "92f1bd4f2a8da1af635eed87982228bdf080c9577be58c3f41d4bb58e20f3087");
    const config = Object.fromEntries(payerInstance.storage().map(e => [scValToNative(e.key()), scValToNative(e.val())]));
    assert.equal(config.owner, order.owner);
    assert.equal(config.verifier, order.attestation);
  }
  return { ledger: latestLedger, previousPermitUsed: oldPermit?.used ?? null, payerDeployed: !!payerInstance,
    permit: permit(keys[2]), trustlineBalance: line?.balance, trustlineLimit: line?.limit, receivableMinor: room.toString() };
}

async function inspectTestnet(prepared) {
  const server = new rpc.Server(rpcUrl, { timeout: 15 });
  assert.equal((await server.getNetwork()).passphrase, Networks.TESTNET);
  const { permit, ...state } = await ledgerState(server);
  const proof = JSON.parse(readFileSync(proofFile));
  const journal = Buffer.from(proof.journal_hex, "hex");
  assert.equal(hash(journal).toString("hex"), order.proofJournalDigest);
  assert.equal(journal.length, 164);
  const view = async (contractId, method, ...args) => {
    const tx = new TransactionBuilder(await server.getAccount(order.owner), {
      fee: "100", networkPassphrase: Networks.TESTNET,
    }).addOperation(new Contract(contractId).call(method, ...args)).setTimeout(90).build();
    const sim = await server.simulateTransaction(tx, undefined, "enforce");
    assert.ok(rpc.Api.isSimulationSuccess(sim) && sim.result && !rpc.Api.isSimulationRestore(sim), "read-only view failed: " + method);
    return scValToNative(sim.result.retval);
  };
  state.payerBalanceMinor = String(await view(order.asset, "balance", Address.fromString(order.payer).toScVal()));
  state.policyAuthorized = await view(order.attestation, "is_policy_authorized",
    xdr.ScVal.scvBytes(journal.subarray(92, 124)), xdr.ScVal.scvU32(journal.readUInt32BE(124)));
  const blockers = [];
  if (!state.payerDeployed) blockers.push("payer_not_deployed");
  if (state.policyAuthorized !== true) blockers.push("policy_not_authorized");
  if (BigInt(state.payerBalanceMinor) < BigInt(order.amount)) blockers.push("payer_balance_below_5_NCPT");
  if (!permit || permit.used || permit.valid_until <= state.ledger || permit.amount !== BigInt(order.amount) ||
      permit.token !== order.asset || permit.recipient !== order.payTo ||
      !Buffer.from(permit.network).equals(hash(Buffer.from(Networks.TESTNET)))) blockers.push("matching_unused_permit_missing");
  if (BigInt(state.receivableMinor) < BigInt(order.amount)) blockers.push("recipient_trustline_capacity");
  if (blockers.length) return { ...state, blockers, feeStatus: "unmeasured", totalFeeStroops: null };

  assert.ok(journal.subarray(60, 92).equals(Buffer.from(permit.plan_hash)));
  const req = prepared.offer.accepts[0];
  const source = await server.getAccount(order.owner);
  const op = new Contract(order.asset).call("transfer", Address.fromString(order.payer).toScVal(),
    Address.fromString(order.payTo).toScVal(), nativeToScVal(BigInt(order.amount), { type: "i128" }));
  const unsigned = new TransactionBuilder(source, { networkPassphrase: Networks.TESTNET, fee: String(order.inclusionFeeStroops) })
    .addOperation(op).setTimeout(req.maxTimeoutSeconds).build();
  const recorded = await server.simulateTransaction(unsigned, undefined, "record", false);
  assert.ok(rpc.Api.isSimulationSuccess(recorded) && recorded.result?.auth?.length === 1, "transfer recording unavailable");
  const adapter = new OfflineStellarExactClient({ approved: { ...req, payer: order.payer,
    expiresAtLedger: Math.min(permit.valid_until, recorded.latestLedger + 12) }, ledger: recorded.latestLedger,
    unsignedAuthEntryXdr: recorded.result.auth[0].toXDR("base64"), journal, seal: Buffer.from(proof.seal_hex, "hex") });
  const client = x402Client.fromConfig({ schemes: [{ network: order.network, client: adapter }],
    spendControls: { allowedAssets: [{ network: order.network, asset: order.asset, maxAmountPerPayment: order.amount }] } });
  const payment = await client.createPaymentPayload(prepared.offer);
  checkPaymentOffer(payment, prepared);
  const payloadTx = TransactionBuilder.fromXDR(payment.payload.transaction, Networks.TESTNET);
  const sponsored = new TransactionBuilder(await server.getAccount(order.owner), {
    networkPassphrase: Networks.TESTNET, fee: String(order.inclusionFeeStroops),
  }).addOperation(payloadTx.toEnvelope().v1().tx().operations()[0]).setTimeout(req.maxTimeoutSeconds).build();
  const simulation = await server.simulateTransaction(sponsored, undefined, "enforce");
  assert.ok(rpc.Api.isSimulationSuccess(simulation) && !rpc.Api.isSimulationRestore(simulation), "full ZK transfer simulation failed");
  const expectedKey = contractKey(order.payer, approvalKey).toXDR();
  const changes = simulation.stateChanges?.filter(change => change.key.toXDR().equals(expectedKey));
  assert.equal(changes?.length, 1, "expected one permit change");
  const used = entry => scValToNative(entry.data().contractData().val()).used;
  assert.equal(used(changes[0].before), false);
  assert.equal(used(changes[0].after), true);
  const envelope = rpc.assembleTransaction(sponsored, simulation).build();
  assert.equal(envelope.signatures.length, 0);
  assert.ok(withinCap(simulation.minResourceFee, envelope.fee), "Testnet fee exceeds the cap or envelope underfunded");
  const deny = async () => { throw Error("Read-only verifier"); };
  const verifier = new ExactStellarScheme([{ address: order.owner, signTransaction: deny, signAuthEntry: deny }], {
    rpcConfig: { url: rpcUrl }, inclusionFeeStroops: order.inclusionFeeStroops, maxTransactionFeeStroops: order.maxTransactionFeeStroops,
  });
  assert.equal((await verifier.verify(payment, req)).isValid, true, "x402 exact verify rejected the payload");
  return { ...state, blockers, feeStatus: "verified_unsigned", permitUsedInSimulation: true, ledgerOfSimulation: simulation.latestLedger,
    resourceFeeStroops: simulation.minResourceFee, totalFeeStroops: envelope.fee };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const args = process.argv.slice(2);
  assert.ok(!args.length || (args.length === 1 && args[0] === "--inspect-testnet"));
  const prepared = prepareOrder();
  const inspection = args.length ? await inspectTestnet(prepared) : undefined;
  console.log(JSON.stringify({ order, ...prepared, inspection }, null, 2));
  if (inspection?.blockers.length) process.exitCode = 2;
}
