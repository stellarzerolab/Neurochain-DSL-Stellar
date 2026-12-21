import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { isAbsolute } from "node:path";
import { Address, Asset, Contract, Networks, StrKey, TransactionBuilder, contract, hash, nativeToScVal, rpc, scValToNative, xdr } from "@stellar/stellar-sdk";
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

function validFeeCap(authorizedMaxFee) {
  return Number.isSafeInteger(authorizedMaxFee) && authorizedMaxFee >= order.inclusionFeeStroops;
}

export function withinCap(resourceFee, envelopeFee, authorizedMaxFee = order.maxTransactionFeeStroops) {
  if (!validFeeCap(authorizedMaxFee)) return false;
  if (![resourceFee, envelopeFee].every(fee => typeof fee === "string" && /^\d+$/.test(fee))) return false;
  const required = BigInt(resourceFee) + BigInt(order.inclusionFeeStroops);
  return required <= BigInt(envelopeFee) && BigInt(envelopeFee) <= BigInt(authorizedMaxFee);
}

export function checkPaymentOffer(payment, prepared) {
  assert.equal(prepared.requestDigest, order.expectedRequestDigest);
  checkOfferTerms(payment, prepared);
}

function checkOfferTerms(payment, prepared) {
  assert.equal(payment.x402Version, 2);
  assert.deepEqual(payment.resource, prepared.offer.resource, "x402 resource changed");
  assert.deepEqual(payment.accepted, prepared.offer.accepts[0], "x402 terms changed");
}

export function prepareOrder(resourceUrl = order.resourceUrl) {
  const prepared = prepareBoundOrder(order, resourceUrl);
  if (resourceUrl === order.resourceUrl) {
    assert.equal(prepared.requestDigest, order.expectedRequestDigest, "pinned order changed");
  }
  return prepared;
}

function derivePayer(owner, payerSalt) {
  assert.match(payerSalt, /^[0-9a-f]{64}$/);
  const preimage = xdr.HashIdPreimage.envelopeTypeContractId(new xdr.HashIdPreimageContractId({
    networkId: hash(Buffer.from(Networks.TESTNET)),
    contractIdPreimage: xdr.ContractIdPreimage.contractIdPreimageFromAddress(new xdr.ContractIdPreimageFromAddress({
      address: Address.fromString(owner).toScAddress(), salt: Buffer.from(payerSalt, "hex"),
    })),
  }));
  return StrKey.encodeContract(hash(preimage.toXDR()));
}

function paymentRequestDigest(offer, order) {
  return sha("full-orbit-testnet-credit-offer-v1", {
    offer, payer: order.payer, credits: order.credits,
    maxFee: order.maxTransactionFeeStroops, inclusionFee: order.inclusionFeeStroops,
  });
}

function rustRequest(mode, input) {
  const binary = process.env.NC_FULL_ORBIT_BAZAAR_BIN;
  assert.ok(binary === undefined || isAbsolute(binary), "expected an absolute prebuilt Bazaar binary path");
  const executable = binary || "cargo";
  const args = binary ? [mode] : ["run", "--offline", "--locked", "--quiet", "--example", "full_orbit_bazaar", "--", mode];
  const result = spawnSync(executable, args, {
    cwd: fileURLToPath(root), input: JSON.stringify(input) + "\n", encoding: "utf8", windowsHide: true,
    timeout: 30000, maxBuffer: 128 * 1024,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

function prepareBoundOrder(order, resourceUrl, authorizedMaxFee = 75000) {
  assert.equal(order.network, "stellar:testnet");
  assert.equal(order.amount, "50000000");
  assert.equal(order.credits, 1);
  assert.ok(validFeeCap(authorizedMaxFee));
  assert.equal(order.maxTransactionFeeStroops, authorizedMaxFee);
  assert.equal(order.asset, asset.contractId(Networks.TESTNET));
  assert.equal(derivePayer(order.owner, order.payerSalt), order.payer);
  const payment = { scheme: "exact", network: order.network, amount: order.amount, asset: order.asset,
    payTo: order.payTo, maxTimeoutSeconds: 90 };
  const requirements = { ...payment, extra: { areFeesSponsored: true } };
  const args = { amount: order.amount, asset: "NCPT", recipient: order.payTo };
  const call = { schemaVersion: 1, requestId: order.requestId, resourceKey: `mcp:${resourceUrl}#${order.toolName}`,
    arguments: { intent_text: `Invoke contract ${order.payer} function purchase_credits args=${JSON.stringify(args)}`, network: order.network } };
  const resource = { url: resourceUrl, description: "One local Full Orbit service credit", mimeType: "application/json" };
  const candidate = { schemaVersion: 1, x402Version: 2, resource, input: { type: "mcp", toolName: order.toolName }, payment };
  const binding = rustRequest("bind-order", { candidate, call });
  const offer = { x402Version: 2, resource, accepts: [requirements] };
  const reservation = { reservationId: order.requestId, network: order.network, callDigest: binding.callDigest,
    paymentRequestDigest: paymentRequestDigest(offer, order) };
  const { requestDigest } = bindBazaarSettlementRequest(reservation);
  return { binding, reservation, offer, requestDigest };
}

// Prepare an order for a new run using a slot selected by a trusted operator.
// The historical proof digest and receipt must never be copied into this run.
// This function only derives public identifiers and runs the existing Rust
// binding code offline. It has no signer, deployment, RPC or settlement path.
export function prepareLiveCreditOrder(runId, payerSalt, authorizedMaxFee = order.maxTransactionFeeStroops) {
  assert.match(runId, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  const payer = derivePayer(order.owner, payerSalt);
  assert.notEqual(payer, order.payer, "historical payer cannot be reused");
  assert.notEqual(payer, previousPayer, "historical payer cannot be reused");
  const liveOrder = {
    requestId: "full-orbit-run-" + runId,
    resourceUrl: order.resourceUrl,
    toolName: order.toolName,
    network: order.network,
    asset: order.asset,
    amount: order.amount,
    payTo: order.payTo,
    payer,
    payerSalt,
    attestation: order.attestation,
    owner: order.owner,
    credits: order.credits,
    inclusionFeeStroops: order.inclusionFeeStroops,
    maxTransactionFeeStroops: authorizedMaxFee,
  };
  const prepared = prepareBoundOrder(liveOrder, liveOrder.resourceUrl, authorizedMaxFee);
  return { order: liveOrder, ...prepared };
}

export function discoverLiveCreditService(prepared) {
  const o = prepared.order;
  const terms = {
    payer: o.payer, asset: o.asset, assetSymbol: "NCPT", amount: o.amount,
    payTo: o.payTo, network: o.network,
  };
  const args = { schemaVersion: 1, query: "credits", type: "mcp", network: o.network, extensions: "bazaar", limit: 10 };
  const result = rustRequest("search", { terms, arguments: args });
  assert.equal(result.code, "search_completed");
  const resources = result.data.resources;
  const chosen = resources.find(item => item.resource === o.resourceUrl);
  assert.equal(chosen.accepts.length, 1);
  const [offer] = chosen.accepts;
  const [expected] = prepared.offer.accepts;
  for (const field of ["scheme", "network", "asset", "amount", "payTo"]) {
    assert.equal(offer[field], expected[field]);
  }
  return { code: result.code, resources: resources.map(item => item.resource), selected: chosen.resource };
}

export function prepareOtherLiveCreditOrder(prepared) {
  const o = prepared.order;
  return prepareBoundOrder(o, "https://offline.invalid/other-credits", o.maxTransactionFeeStroops);
}

// Synthetic testnet witness for the existing RISC Zero host. The owner must
// authorize the resulting policy commitment and separately approve the exact
// transfer on the prospective payer before a live run is possible.
export function prepareLiveCreditProofInput(prepared, commitmentSalt, auditNonce) {
  assert.match(commitmentSalt, /^[0-9a-f]{64}$/);
  assert.match(auditNonce, /^[0-9a-f]{64}$/);
  const { payer, payTo, amount } = prepared.order;
  assert.equal(payer, derivePayer(order.owner, prepared.order.payerSalt));
  assert.equal(payTo, order.payTo);
  assert.equal(amount, order.amount);
  return {
    action_plan: {
      schema_version: 1,
      intent_label: "ContractInvoke",
      action_kind: "soroban_contract_invoke",
      contract_id: payer,
      function: "purchase_credits",
      args: [
        { name: "amount", type: "u64", value: amount },
        { name: "asset", type: "symbol", value: "NCPT" },
        { name: "recipient", type: "address", value: payTo },
      ],
      intent_confidence_bps: 9800,
    },
    private_policy: {
      schema_version: 1,
      policy_version: 10,
      commitment_salt_hex: commitmentSalt,
      allowed_contracts: [payer],
      allowed_contract_functions: [payer + ":purchase_credits"],
      allowed_assets: ["NCPT"],
      allowed_recipients: [payTo],
      // The evaluator requires separate approval at or above the threshold.
      // The account still requires its exact five-token owner permit.
      max_amount_minor: Number(amount) + 1,
      approval_threshold_minor: Number(amount) + 1,
      min_intent_confidence_bps: 9800,
    },
    audit_nonce_hex: auditNonce,
  };
}

// Check the exact unsigned payment payload for the prepared run before it
// reaches a facilitator. Cryptographic proof and ledger verification remain
// separate requirements.
export function checkLivePaymentOffer(payment, prepared, authorizedMaxFee = order.maxTransactionFeeStroops) {
  checkOfferTerms(payment, prepared);
  const live = prepared.order;
  assert.equal(live.network, order.network);
  assert.equal(live.owner, order.owner);
  assert.equal(live.asset, order.asset);
  assert.equal(live.payTo, order.payTo);
  assert.equal(live.amount, order.amount);
  assert.equal(live.credits, order.credits);
  assert.ok(validFeeCap(authorizedMaxFee));
  assert.equal(live.maxTransactionFeeStroops, authorizedMaxFee);
  assert.equal(live.inclusionFeeStroops, order.inclusionFeeStroops);
  assert.equal(live.payer, derivePayer(order.owner, live.payerSalt));
  assert.equal(prepared.offer.resource.url, order.resourceUrl);
  assert.equal(prepared.reservation.reservationId, live.requestId);
  assert.equal(prepared.binding.requestId, live.requestId);
  assert.equal(prepared.reservation.callDigest, prepared.binding.callDigest);
  assert.equal(prepared.reservation.network, live.network);
  assert.equal(prepared.reservation.paymentRequestDigest, paymentRequestDigest(prepared.offer, live));
  assert.equal(prepared.requestDigest, bindBazaarSettlementRequest(prepared.reservation).requestDigest);
  const { payer, payTo, amount, asset } = live;
  const accepted = payment.accepted;
  assert.equal(accepted.scheme, "exact");
  assert.equal(accepted.network, live.network);
  assert.equal(accepted.asset, asset);
  assert.equal(accepted.amount, amount);
  assert.equal(accepted.payTo, payTo);
  assert.equal(accepted.extra.areFeesSponsored, true);
  const tx = TransactionBuilder.fromXDR(payment.payload.transaction, Networks.TESTNET);
  const envelope = tx.toEnvelope();
  assert.equal(envelope.switch().name, "envelopeTypeTx");
  assert.equal(tx.source, contract.NULL_ACCOUNT);
  assert.equal(tx.signatures.length, 0);
  const operations = envelope.v1().tx().operations();
  assert.equal(operations.length, 1);
  assert.equal(operations[0].sourceAccount(), undefined);
  const op = operations[0].body();
  assert.equal(op.switch().name, "invokeHostFunction");
  const invocation = op.invokeHostFunctionOp();
  const expected = new xdr.InvokeContractArgs({
    contractAddress: Address.fromString(asset).toScAddress(),
    functionName: "transfer",
    args: [
      Address.fromString(payer).toScVal(),
      Address.fromString(payTo).toScVal(),
      nativeToScVal(BigInt(amount), { type: "i128" }),
    ],
  });
  assert.equal(invocation.hostFunction().switch().name, "hostFunctionTypeInvokeContract");
  assert.ok(invocation.hostFunction().invokeContract().toXDR().equals(expected.toXDR()), "transfer differs from prepared order");
  const auth = invocation.auth();
  assert.equal(auth.length, 1);
  assert.equal(auth[0].credentials().switch().name, "sorobanCredentialsAddress");
  assert.equal(Address.fromScAddress(auth[0].credentials().address().address()).toString(), payer);
  const root = auth[0].rootInvocation();
  assert.equal(root.subInvocations().length, 0);
  assert.equal(root.function().switch().name, "sorobanAuthorizedFunctionTypeContractFn");
  assert.ok(root.function().contractFn().toXDR().equals(expected.toXDR()), "authorization differs from prepared order");
}

function contractKey(addr, key) {
  return xdr.LedgerKey.contractData(new xdr.LedgerKeyContractData({
    contract: Address.fromString(addr).toScAddress(), key, durability: xdr.ContractDataDurability.persistent(),
  }));
}

async function ledgerState(server, order, checkPrevious) {
  const payerKey = contractKey(order.payer, instanceKey);
  const permitKey = contractKey(order.payer, approvalKey);
  const previousKey = contractKey(previousPayer, approvalKey);
  const keys = checkPrevious ? [previousKey, payerKey, permitKey] : [payerKey, permitKey];
  const { entries, latestLedger } = await server.getLedgerEntries(...keys);
  const value = key => entries.find(entry => entry.key.toXDR().equals(key.toXDR()))?.val.contractData().val();
  const permit = key => value(key) ? scValToNative(value(key)) : null;
  const response = await fetch("https://horizon-testnet.stellar.org/accounts/" + order.payTo, { signal: AbortSignal.timeout(15000) });
  assert.ok(response.ok, "Testnet trustline lookup failed");
  const account = await response.json();
  assert.equal(account.account_id, order.payTo);
  const line = account.balances.find(b => b.asset_code === "NCPT" && b.asset_issuer === order.owner);
  const room = line && line.is_authorized ? minor(line.limit) - minor(line.balance) - minor(line.buying_liabilities) : 0n;
  const oldPermit = checkPrevious ? permit(previousKey) : null;
  const payerInstance = value(payerKey)?.instance();
  if (payerInstance) {
    assert.equal(payerInstance.executable().wasmHash().toString("hex"), "92f1bd4f2a8da1af635eed87982228bdf080c9577be58c3f41d4bb58e20f3087");
    const config = Object.fromEntries(payerInstance.storage().map(e => [scValToNative(e.key()), scValToNative(e.val())]));
    assert.equal(config.owner, order.owner);
    assert.equal(config.verifier, order.attestation);
  }
  return { ledger: latestLedger, previousPermitUsed: oldPermit?.used ?? null, payerDeployed: !!payerInstance,
    permit: permit(permitKey), trustlineBalance: line?.balance, trustlineLimit: line?.limit, receivableMinor: room.toString() };
}

async function inspectTestnet(prepared) {
  const proof = JSON.parse(readFileSync(proofFile));
  const journal = Buffer.from(proof.journal_hex, "hex");
  assert.equal(hash(journal).toString("hex"), order.proofJournalDigest);
  return (await inspectPreparedTestnetOrder(order, prepared, proof, checkPaymentOffer, true, order.owner)).inspection;
}

// Explicit read-only Testnet preflight for an operator-selected new slot.
// Callers must separately authorize the network access. The existing pinned
// order's report and its proof remain unchanged.
export async function inspectLiveTestnetCreditOrder(runId, payerSalt, proof, feeSponsor, authorizedMaxFee = order.maxTransactionFeeStroops) {
  const { payment, ...result } = await prepareLiveTestnetPayment(runId, payerSalt, proof, feeSponsor, authorizedMaxFee);
  return result;
}

// Trusted, unsigned boundary for the public Testnet runner. Browser requests
// cannot supply any of these parameters.
export async function prepareLiveTestnetPayment(runId, payerSalt, proof, feeSponsor, authorizedMaxFee = order.maxTransactionFeeStroops) {
  assert.ok(StrKey.isValidEd25519PublicKey(feeSponsor), "expected a public Testnet fee sponsor");
  assert.notEqual(feeSponsor, order.owner, "public demo must not use the owner's key");
  assert.notEqual(feeSponsor, order.payTo, "use a dedicated fee sponsor");
  const prepared = prepareLiveCreditOrder(runId, payerSalt, authorizedMaxFee);
  const pinned = JSON.parse(readFileSync(new URL("hackathons/stellar-real-world-zk/fixtures/groth16_approved.json", root)));
  assert.equal(proof.schema_version, 1);
  assert.equal(proof.image_id_hex, pinned.image_id_hex);
  assert.match(proof.seal_hex, /^e71e6620[0-9a-f]{512}$/);
  assert.match(proof.journal_hex, /^[0-9a-f]{328}$/);
  const digest = hash(Buffer.from(proof.journal_hex, "hex")).toString("hex");
  assert.equal(proof.journal_digest_hex, digest);
  assert.notEqual(digest, order.proofJournalDigest, "historical proof cannot prepare a new payer");
  const checkOffer = (payment, prepared) => checkLivePaymentOffer(payment, prepared, authorizedMaxFee);
  const { inspection, payment } = await inspectPreparedTestnetOrder(prepared.order, prepared, proof, checkOffer, false, feeSponsor);
  return { ...prepared, inspection, payment };
}

async function inspectPreparedTestnetOrder(order, prepared, proof, checkOffer, checkPrevious, feeSponsor) {
  const server = new rpc.Server(rpcUrl, { timeout: 15 });
  assert.equal((await server.getNetwork()).passphrase, Networks.TESTNET);
  const { permit, ...state } = await ledgerState(server, order, checkPrevious);
  const journal = Buffer.from(proof.journal_hex, "hex");
  assert.equal(journal.length, 164);
  const view = async (contractId, method, ...args) => {
    const tx = new TransactionBuilder(await server.getAccount(feeSponsor), {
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
  if (blockers.length) {
    return { inspection: { ...state, blockers, feeStatus: "unmeasured", totalFeeStroops: null } };
  }

  assert.ok(journal.subarray(60, 92).equals(Buffer.from(permit.plan_hash)));
  const req = prepared.offer.accepts[0];
  const source = await server.getAccount(feeSponsor);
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
  checkOffer(payment, prepared);
  const payloadTx = TransactionBuilder.fromXDR(payment.payload.transaction, Networks.TESTNET);
  const sponsored = new TransactionBuilder(await server.getAccount(feeSponsor), {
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
  assert.ok(withinCap(simulation.minResourceFee, envelope.fee, order.maxTransactionFeeStroops),
    `Testnet fee exceeds the cap or envelope underfunded (resource ${simulation.minResourceFee}, total ${envelope.fee}, cap ${order.maxTransactionFeeStroops})`);
  const deny = async () => { throw Error("Read-only verifier"); };
  const verifier = new ExactStellarScheme([{ address: feeSponsor, signTransaction: deny, signAuthEntry: deny }], {
    rpcConfig: { url: rpcUrl }, inclusionFeeStroops: order.inclusionFeeStroops, maxTransactionFeeStroops: order.maxTransactionFeeStroops,
  });
  const verifyResult = await verifier.verify(payment, req);
  assert.equal(verifyResult.isValid, true, "x402 exact verify rejected the payload");
  assert.equal(verifyResult.payer, order.payer, "x402 payer changed");
  const footprint = simulation.transactionData.build().resources().footprint();
  const persistentFootprint = [...new Set([...footprint.readOnly(), ...footprint.readWrite()]
    .filter(key => key.switch().name === "contractCode" ||
      (key.switch().name === "contractData" && key.contractData().durability().name === "persistent"))
    .map(key => key.toXDR("base64")))];
  return { payment, inspection: {
    ...state, blockers, feeStatus: "verified_unsigned", permitUsedInSimulation: true,
    ledgerOfSimulation: simulation.latestLedger, resourceFeeStroops: simulation.minResourceFee,
    totalFeeStroops: envelope.fee, approvalValidUntil: permit.valid_until, persistentFootprint,
  } };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const args = process.argv.slice(2);
  assert.ok(!args.length || (args.length === 1 && args[0] === "--inspect-testnet"));
  const prepared = prepareOrder();
  const inspection = args.length ? await inspectTestnet(prepared) : undefined;
  console.log(JSON.stringify({ order, ...prepared, inspection }, null, 2));
  if (inspection?.blockers.length) process.exitCode = 2;
}
