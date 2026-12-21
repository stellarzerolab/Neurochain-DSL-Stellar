import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { isAbsolute } from "node:path";
import { Address, Keypair, Networks, Operation, StrKey, TransactionBuilder, nativeToScVal, rpc, scValToNative, xdr } from "@stellar/stellar-sdk";
import { x402Facilitator } from "@x402/core/facilitator";
import { ExactStellarScheme } from "@x402/stellar/exact/facilitator";
import {
  checkLivePaymentOffer, discoverLiveCreditService, prepareLiveTestnetPayment,
  prepareOtherLiveCreditOrder, withinCap,
} from "./prepare-testnet-credit.mjs";

const RPC = "https://soroban-testnet.stellar.org";
const HORIZON = "https://horizon-testnet.stellar.org";
const NETWORK = "stellar:testnet";

async function rpcCall(method, params = {}) {
  const response = await fetch(RPC, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
    signal: AbortSignal.timeout(15000),
  });
  assert.ok(response.ok, "Testnet RPC HTTP failure");
  const result = await response.json();
  assert.ok(result.result && !result.error, "Testnet RPC failure");
  return result.result;
}

export async function testnetLedger() {
  const live = await rpcCall("getNetwork");
  assert.equal(live.passphrase, Networks.TESTNET);
  const latest = await rpcCall("getLatestLedger");
  assert.ok(Number.isInteger(latest.sequence));
  return latest.sequence;
}

// Dedicated process-lifetime Testnet fee wallet. No key material is written
// to disk, passed to a subprocess or used as owner authorization.
export async function createTestnetFeeSponsor() {
  await testnetLedger();
  const keypair = Keypair.random();
  const response = await fetch("https://friendbot.stellar.org/?addr=" + keypair.publicKey(),
    { signal: AbortSignal.timeout(30000) });
  assert.ok(response.ok, "Testnet sponsor faucet unavailable");
  const server = new rpc.Server(RPC, { timeout: 15 });
  const account = await server.getAccount(keypair.publicKey());
  assert.equal(account.accountId(), keypair.publicKey());
  let state;
  for (let i = 0; i < 10; i++) {
    const funded = await fetch(HORIZON + "/accounts/" + keypair.publicKey(),
      { signal: AbortSignal.timeout(15000) });
    if (funded.ok) {
      state = await funded.json();
      break;
    }
    assert.equal(funded.status, 404, "Testnet sponsor balance unavailable");
    await new Promise(resolve => setTimeout(resolve, 1000));
  }
  assert.ok(state, "Testnet sponsor balance unavailable");
  const native = state.balances.find(balance => balance.asset_type === "native");
  assert.ok(native && Number(native.balance) > 0, "Testnet sponsor is unfunded");
  console.info("Dedicated Testnet sponsor starting XLM balance", native.balance);
  return keypair;
}

function classifyPurchase(order, cli, model) {
  assert.ok(isAbsolute(cli) && isAbsolute(model));
  const args = { amount: order.amount, asset: "NCPT", recipient: order.payTo };
  const prompt = `Invoke contract ${order.payer} function purchase_credits args=${JSON.stringify(args)}`;
  // The actual model has a fixed, plan-only invocation. Sponsor credentials
  // live in the JS process and are never passed to the CLI.
  const output = spawnSync(cli, ["--intent-model", model, "--intent-text", prompt, "--no-flow"],
    { encoding: "utf8", timeout: 30000, maxBuffer: 128 * 1024, windowsHide: true });
  if (output.error) throw output.error;
  assert.equal(output.status, 0, "intent plan rejected");
  const start = output.stdout.search(/(?:^|\n)\{/);
  assert.ok(start >= 0);
  const plan = JSON.parse(output.stdout.slice(start).trim());
  assert.equal(plan.source, "intent_stellar");
  assert.deepEqual(plan.actions, [{ kind: "soroban_contract_invoke", contract_id: order.payer, function: "purchase_credits", args }]);
  const confidence = plan.warnings.find(line => line.startsWith("intent_info: label=ContractInvoke "))?.match(/score=([0-9.]+) threshold=([0-9.]+)/);
  assert.ok(confidence && Number(confidence[1]) >= Number(confidence[2]));
  return { label: "ContractInvoke", confidence: Number(confidence[1]), plan: plan.actions[0] };
}

function exactOperation(tx, payloadTx) {
  assert.equal(tx.operations.length, 1);
  const op = tx.operations[0];
  const expected = payloadTx.operations[0];
  assert.equal(op.type, "invokeHostFunction");
  assert.equal(op.func.switch().name, "hostFunctionTypeInvokeContract");
  assert.ok(op.func.invokeContract().toXDR().equals(expected.func.invokeContract().toXDR()));
  assert.equal(op.auth.length, 1);
  assert.ok(op.auth[0].toXDR().equals(expected.auth[0].toXDR()));
  assert.ok(!op.source || op.source === tx.source);
  return op.auth[0].credentials().address().signatureExpirationLedger();
}

async function verifyChangedTransfer(server, sponsor, payloadTx, order, amount, recipient) {
  const original = payloadTx.operations[0].auth[0];
  const call = new xdr.InvokeContractArgs({
    contractAddress: Address.fromString(order.asset).toScAddress(),
    functionName: "transfer",
    args: [
      Address.fromString(order.payer).toScVal(),
      Address.fromString(recipient).toScVal(),
      nativeToScVal(BigInt(amount), { type: "i128" }),
    ],
  });
  const auth = new xdr.SorobanAuthorizationEntry({
    credentials: original.credentials(),
    rootInvocation: new xdr.SorobanAuthorizedInvocation({
      function: xdr.SorobanAuthorizedFunction.sorobanAuthorizedFunctionTypeContractFn(call),
      subInvocations: [],
    }),
  });
  const tx = new TransactionBuilder(await server.getAccount(sponsor), {
    fee: String(order.inclusionFeeStroops), networkPassphrase: Networks.TESTNET,
  }).addOperation(Operation.invokeHostFunction({
    func: xdr.HostFunction.hostFunctionTypeInvokeContract(call), auth: [auth],
  })).setTimeout(90).build();
  const simulation = await server.simulateTransaction(tx, undefined, "enforce");
  assert.ok(rpc.Api.isSimulationError(simulation), "altered transfer unexpectedly simulated");
  assert.match(simulation.error, /Auth|CallMismatch|Contract,\s*#?2/i, "altered transfer did not fail at authorization");
}

async function confirmTransfer(hash, order, sponsor, payloadTx, maximumFee, expectedFeeBid) {
  const receipt = await rpcCall("getTransaction", { hash });
  assert.equal(receipt.status, "SUCCESS");
  let horizon;
  for (let i = 0; i < 15; i++) {
    const response = await fetch(HORIZON + "/transactions/" + hash, { signal: AbortSignal.timeout(12000) });
    if (response.ok) {
      horizon = await response.json();
      break;
    }
    assert.equal(response.status, 404, "Horizon receipt failed");
    await new Promise(resolve => setTimeout(resolve, 1000));
  }
  assert.ok(horizon, "settlement not yet indexed");
  assert.equal(horizon.hash, hash);
  assert.equal(horizon.successful, true);
  assert.equal(horizon.ledger, receipt.ledger);
  assert.equal(horizon.source_account, sponsor);
  assert.equal(horizon.operation_count, 1);
  assert.ok(BigInt(horizon.fee_charged) <= BigInt(expectedFeeBid));
  assert.ok(BigInt(expectedFeeBid) <= BigInt(maximumFee));
  const envelope = TransactionBuilder.fromXDR(horizon.envelope_xdr, Networks.TESTNET);
  assert.equal(envelope.hash().toString("hex"), hash);
  assert.equal(envelope.source, sponsor);
  assert.equal(envelope.fee, expectedFeeBid);
  exactOperation(envelope, payloadTx);
  const meta = xdr.TransactionMeta.fromXDR(receipt.resultMetaXdr, "base64");
  assert.ok([3, 4].includes(meta.switch()));
  const inner = meta.switch() === 4 ? meta.v4() : meta.v3();
  assert.equal(inner.operations().length, 1);
  const [op] = inner.operations();
  const events = meta.switch() === 4 ? op.events() : inner.sorobanMeta().events();
  const transfers = events.filter(event => {
    const id = event.contractId();
    if (!id || StrKey.encodeContract(id) !== order.asset) return false;
    const topic = event.body().v0().topics().map(scValToNative);
    return topic[0] === "transfer" && topic[1] === order.payer && topic[2] === order.payTo;
  });
  assert.equal(transfers.length, 1);
  const amount = scValToNative(transfers[0].body().v0().data());
  assert.equal(typeof amount === "object" ? amount.amount : amount, BigInt(order.amount));
  const permitChanges = op.changes().flatMap(change => {
    const type = change.switch().name;
    if (type !== "ledgerEntryUpdated" && type !== "ledgerEntryState") return [];
    const entry = change.value().data();
    if (entry.switch().name !== "contractData") return [];
    const data = entry.contractData();
    if (Address.fromScAddress(data.contract()).toString() !== order.payer ||
        data.key().switch().name !== "scvSymbol" || scValToNative(data.key()) !== "approval") return [];
    return [{ type, used: scValToNative(data.val()).used }];
  });
  assert.ok(permitChanges.some(change => change.type === "ledgerEntryState" && change.used === false));
  assert.ok(permitChanges.some(change => change.type === "ledgerEntryUpdated" && change.used === true));
  return { network: NETWORK, transactionHash: hash, status: "SUCCESS", ledger: receipt.ledger, fee: horizon.fee_charged };
}

// Recovery may finalize a previously recorded hash, but has no signer or
// submission path. Delivery is idempotent across a process restart.
export async function reconcileLiveCredit(store, runId, commit) {
  const pending = store.pending(runId);
  assert.ok(pending, "no recorded signed transaction");
  const { prepared, evidence, hash, feeBid, sponsor } = pending;
  const order = prepared.order;
  checkLivePaymentOffer(prepared.payment, prepared, order.maxTransactionFeeStroops);
  const payloadTx = TransactionBuilder.fromXDR(prepared.payment.payload.transaction, Networks.TESTNET);
  const observation = await confirmTransfer(hash, order, sponsor, payloadTx, order.maxTransactionFeeStroops, feeBid);
  const other = prepareOtherLiveCreditOrder(prepared);
  const wrong = store.journal.deliverBazaarCredit(prepared.reservation, other.binding, observation);
  assert.equal(wrong.access.status, "payment_required");
  assert.equal(wrong.credit, undefined);
  let credit = store.existingCredit(prepared, observation);
  if (!credit) {
    const delivered = store.journal.deliverBazaarCredit(prepared.reservation, prepared.binding, observation);
    assert.equal(delivered.access.status, "authorized");
    assert.equal(delivered.access.transactionHash, hash);
    credit = delivered.credit;
  }
  assert.equal(credit.credits, 1);
  const replay = store.journal.deliverBazaarCredit(prepared.reservation, prepared.binding, observation);
  assert.equal(replay.access.status, "access_replay_blocked");
  assert.equal(replay.credit, undefined);
  const result = {
    mode: "live-testnet", runId, commit, elapsedMs: Date.now() - Date.parse(pending.claimedAt),
    model: evidence.model, discovery: evidence.discovery, proof: evidence.proof,
    policyDecision: "approved", approvalUsed: true, exactVerify: "accepted",
    checks: { price: "blocked", recipient: "blocked", pending: "blocked", resource: "blocked", correct: "delivered", replay: "blocked" },
    receipt: {
      network: NETWORK, hash, ledger: observation.ledger, fee: observation.fee, feeBid,
      maxFee: order.maxTransactionFeeStroops, amount: order.amount, payer: order.payer, asset: order.asset, payTo: order.payTo,
      sponsor, requestDigest: prepared.requestDigest, orderId: order.requestId, credits: 1, credit,
    },
  };
  store.complete(runId, result);
  return result;
}

// One fixed Testnet purchase. The only wallet is the dedicated fee sponsor
// passed by the operator-owned service; the payer's exact owner permit and
// Groth16 proof are checked in Soroban. A browser supplies no terms.
export async function runLiveCredit({ runId, slot, maximumFee, sponsorKeypair, cli, model, commit, store }) {
  const sponsor = sponsorKeypair.publicKey();
  let reserved = false;
  try {
    const prepared = await prepareLiveTestnetPayment(runId, slot.payerSalt, slot.proof, sponsor, maximumFee);
    const order = prepared.order;
    assert.equal(order.payer, slot.payer);
    assert.equal(prepared.inspection.feeStatus, "verified_unsigned");
    assert.equal(prepared.inspection.blockers.length, 0);
    assert.equal(order.maxTransactionFeeStroops, maximumFee);
    assert.equal(slot.validUntil, prepared.inspection.approvalValidUntil);
    const modelResult = classifyPurchase(order, cli, model);
    const discovery = discoverLiveCreditService(prepared);
    assert.equal(discovery.selected, order.resourceUrl);
    const other = prepareOtherLiveCreditOrder(prepared);
    assert.equal(other.binding.argumentsDigest, prepared.binding.argumentsDigest);
    assert.notEqual(other.binding.callDigest, prepared.binding.callDigest);
    const payment = prepared.payment;
    const requirements = prepared.offer.accepts[0];
    checkLivePaymentOffer(payment, prepared, maximumFee);
    const payloadTx = TransactionBuilder.fromXDR(payment.payload.transaction, Networks.TESTNET);
    const server = new rpc.Server(RPC, { timeout: 15 });
    assert.equal((await server.getNetwork()).passphrase, Networks.TESTNET);
    await verifyChangedTransfer(server, sponsor, payloadTx, order, BigInt(order.amount) + 10_000_000n, order.payTo);
    await verifyChangedTransfer(server, sponsor, payloadTx, order, order.amount, order.owner);
    const journal = Buffer.from(slot.proof.journal_hex, "hex");
    assert.equal(journal[128], 0);
    const proofEvidence = {
      actionPlanHash: journal.subarray(60, 92).toString("hex"),
      policyCommitment: journal.subarray(92, 124).toString("hex"),
      policyVersion: journal.readUInt32BE(124),
      journalDigest: slot.proof.journal_digest_hex,
    };
    const context = { model: modelResult, discovery, proof: proofEvidence };
    store.recordPrepared(runId, prepared, context);
    const reservation = store.reserve(runId, prepared);
    reserved = true;
    let signedHash, feeBid, pendingBlocked = false;
    const signer = {
      address: sponsor,
      async signAuthEntry() { throw new Error("fee sponsor cannot approve payer authorization"); },
      async signTransaction(txXdr, options) {
        assert.equal(signedHash, undefined, "duplicate signing");
        assert.equal(options.networkPassphrase, Networks.TESTNET);
        const tx = TransactionBuilder.fromXDR(txXdr, Networks.TESTNET);
        assert.equal(tx.source, sponsor);
        assert.equal(tx.signatures.length, 0);
        const expires = exactOperation(tx, payloadTx);
        const ledger = await testnetLedger();
        assert.ok(ledger < expires && ledger < slot.validUntil);
        const fresh = await server.simulateTransaction(tx, undefined, "enforce");
        assert.ok(rpc.Api.isSimulationSuccess(fresh) && !rpc.Api.isSimulationRestore(fresh));
        const encodedFee = tx.toEnvelope().v1().tx().ext().value().resourceFee().toBigInt();
        assert.ok(BigInt(fresh.minResourceFee) <= encodedFee);
        assert.ok(withinCap(fresh.minResourceFee, tx.fee, maximumFee));
        feeBid = tx.fee;
        const hash = tx.hash().toString("hex");
        tx.sign(sponsorKeypair);
        assert.equal(tx.signatures.length, 1);
        assert.equal(tx.hash().toString("hex"), hash);
        // The hash is durable before the canonical facilitator can submit.
        assert.ok(reservation.recordSubmission({ ...reservation.attempt, transactionHash: hash }));
        signedHash = hash;
        const pending = store.journal.deliverBazaarCredit(prepared.reservation, prepared.binding,
          { network: NETWORK, transactionHash: hash, status: "PENDING" });
        assert.equal(pending.access.status, "settlement_pending");
        assert.equal(pending.credit, undefined);
        pendingBlocked = true;
        store.recordSigned(runId, hash, feeBid, sponsor);
        return { signedTxXdr: tx.toXDR() };
      },
    };
    const scheme = new ExactStellarScheme([signer], {
      rpcConfig: { url: RPC }, maxTransactionFeeStroops: maximumFee, inclusionFeeStroops: order.inclusionFeeStroops,
    });
    const facilitator = new x402Facilitator().register(NETWORK, scheme);
    facilitator.onBeforeSettle(async ({ paymentPayload, requirements: selected }) => {
      checkLivePaymentOffer(paymentPayload, prepared, maximumFee);
      assert.deepEqual(paymentPayload, payment);
      assert.deepEqual(selected, requirements);
    });
    const verified = await facilitator.verify(payment, requirements);
    assert.equal(verified.isValid, true);
    assert.equal(verified.payer, order.payer);
    const settlement = await facilitator.settle(payment, requirements);
    assert.equal(settlement.success, true, "settlement unknown or rejected; reconcile before retry");
    assert.equal(settlement.network, NETWORK);
    assert.equal(settlement.payer, order.payer);
    assert.equal(settlement.transaction, signedHash);
    assert.ok(pendingBlocked);
    return await reconcileLiveCredit(store, runId, commit);
  } catch (error) {
    store.fail(runId, "live_verification_or_settlement_failed", !reserved);
    throw error;
  }
}
