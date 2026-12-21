import assert from "node:assert/strict";
import { randomBytes, randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Address, Asset, Contract, Keypair, Networks, Operation, SorobanDataBuilder, TransactionBuilder, nativeToScVal, rpc, xdr } from "@stellar/stellar-sdk";
import { inspectLiveTestnetCreditOrder, order, prepareLiveCreditOrder, prepareLiveCreditProofInput } from "./prepare-testnet-credit.mjs";

const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
const RPC = "https://soroban-testnet.stellar.org";
const HORIZON = "https://horizon-testnet.stellar.org";
const STATUS = "https://stellarzerolab.com/api/full-orbit/live/status";
const DEADLINE = Date.parse("2026-12-29T20:00:00Z");
const MAX_SETUP_FEE = 100_000_000_000n;
const MAX_TRANSFER_FEE = 150000;
const SLOT_AMOUNT = 50_000_000n;
const PAYER_WASM = "92f1bd4f2a8da1af635eed87982228bdf080c9577be58c3f41d4bb58e20f3087";
const TTL = 210000;
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

export function setupBudgetUsed(records) {
  const hashes = new Set();
  let total = 0n;
  for (const record of records.filter(item => item.stage === "submitted")) {
    assert.match(record.hash, /^[0-9a-f]{64}$/);
    assert.match(record.feeBid, /^\d+$/);
    assert.ok(!hashes.has(record.hash), "duplicate setup hash");
    hashes.add(record.hash);
    total += BigInt(record.feeBid);
  }
  return total;
}

function minor(amount) {
  assert.match(amount, /^\d+\.\d{7}$/);
  return BigInt(amount.replace(".", ""));
}

function decimal(amount) {
  return (amount / 10_000_000n) + "." + (amount % 10_000_000n).toString().padStart(7, "0");
}

export function trustlineTarget(line, target, remaining) {
  assert.ok(line.is_authorized);
  const needed = SLOT_AMOUNT * BigInt(Math.max(target, remaining) + 2);
  const occupied = minor(line.balance) + minor(line.buying_liabilities);
  return minor(line.limit) - occupied >= needed ? null : decimal(occupied + needed);
}

function atomicJson(path, data) {
  const temp = path + "." + randomUUID() + ".tmp";
  writeFileSync(temp, JSON.stringify(data, null, 2) + "\n", { flag: "wx", flush: true });
  renameSync(temp, path);
}

function command(executable, args, options = {}) {
  const result = spawnSync(executable, args, {
    cwd: ROOT, encoding: "utf8", windowsHide: true, timeout: 60000,
    maxBuffer: 1024 * 1024, ...options,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, executable + " failed: " + (result.stderr || "").slice(-2000));
  return result.stdout.trim();
}

function wslPath(path) {
  const absolute = resolve(path).replaceAll("\\", "/");
  assert.match(absolute, /^[A-Za-z]:\//);
  return "/mnt/" + absolute[0].toLowerCase() + absolute.slice(2);
}

async function json(url) {
  const response = await fetch(url, { signal: AbortSignal.timeout(20000) });
  assert.ok(response.ok, "read-only HTTP request failed");
  return response.json();
}

function validateConfig(config) {
  assert.equal(config.network, "stellar:testnet");
  assert.equal(Date.parse(config.deadline), DEADLINE);
  assert.equal(config.maxTransferFee, MAX_TRANSFER_FEE);
  assert.equal(BigInt(config.setupBudgetStroops), MAX_SETUP_FEE);
  assert.ok(Number.isInteger(config.target) && config.target >= 6 && config.target <= 32);
  for (const path of [config.stateDir, config.publicSetup, config.bazaarBinary]) assert.ok(isAbsolute(path));
  assert.match(config.preflightSponsor, /^G[A-Z2-7]{55}$/);
  assert.equal(config.sshHost, "neurochain");
}

async function main(configPath) {
  const config = JSON.parse(readFileSync(configPath, "utf8"));
  validateConfig(config);
  if (Date.now() >= DEADLINE) {
    console.log("Full Orbit refill authorization has expired");
    return;
  }
  process.env.NC_FULL_ORBIT_BAZAAR_BIN = config.bazaarBinary;
  const setup = JSON.parse(readFileSync(config.publicSetup, "utf8"));
  assert.equal(setup.network, Networks.TESTNET);
  assert.equal(setup.rpc, RPC);
  assert.equal(setup.owner, order.owner);
  assert.equal(setup.alice, order.payTo);
  assert.equal(setup.token, order.asset);
  assert.equal(setup.attestation, order.attestation);
  assert.equal(setup.assetCode, "NCPT");
  assert.ok(isAbsolute(setup.configDir));
  assert.notEqual(config.preflightSponsor, setup.owner);
  assert.notEqual(config.preflightSponsor, setup.alice);
  const budgetPath = join(config.stateDir, "setup-attempts.jsonl");
  const pointer = join(config.stateDir, "current.json");
  assert.ok(existsSync(budgetPath), "initial setup budget journal must be retained");
  const attempts = () => readFileSync(budgetPath, "utf8").split(/\r?\n/).filter(Boolean).map(JSON.parse);
  const persist = event => appendFileSync(budgetPath, JSON.stringify(event) + "\n", { flush: true });
  assert.ok(setupBudgetUsed(attempts()) < MAX_SETUP_FEE, "setup budget exhausted");
  const status = await json(STATUS);
  assert.equal(status.mode, "live-testnet");
  assert.equal(status.maximumFee, MAX_TRANSFER_FEE);
  assert.ok(Number.isInteger(status.remaining) && status.remaining >= 0);
  if (!existsSync(pointer) && status.remaining >= config.target) {
    console.log("Pool ready", status.remaining, "target", config.target);
    return;
  }
  const server = new rpc.Server(RPC, { timeout: 15 });
  assert.equal((await server.getNetwork()).passphrase, Networks.TESTNET);
  const checkDeadline = () => assert.ok(Date.now() < DEADLINE, "refill authorization expired");
  const aliases = new Map([[setup.owner, setup.ownerAlias], [setup.alice, setup.aliceAlias]]);
  const cliEnv = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(STELLAR|SOROBAN)_/i.test(name)));

  // A prior hash is reconciled first. Even after an interruption, a mint or
  // owner approval is never repeated because an HTTP request timed out.
  async function observe(name, entry, wait = false) {
    let receipt;
    for (let i = 0; i < (wait ? 25 : 1); i++) {
      receipt = await server.getTransaction(entry.hash);
      if (receipt.status !== "NOT_FOUND") break;
      if (wait) await delay(1500);
    }
    if (receipt.status === "SUCCESS") {
      persist({ name, stage: "confirmed", hash: entry.hash, ledger: receipt.ledger });
      return true;
    }
    if (receipt.status === "FAILED") {
      persist({ name, stage: "failed", hash: entry.hash, ledger: receipt.ledger });
      return false;
    }
    // Both live indexes must report absence after the signed timeout.
    // An old unresolved hash outside the RPC history remains quarantined.
    const now = Date.now();
    if (entry.expiresAt && now > entry.expiresAt + 60_000 && now < entry.expiresAt + 12 * 3600_000) {
      const ledger = await server.getLatestLedger();
      assert.ok(Number(ledger.closeTime) * 1000 > entry.expiresAt + 30_000,
        "latest closed ledger has not passed the transaction timeout");
      const historical = await fetch(HORIZON + "/transactions/" + entry.hash, { signal: AbortSignal.timeout(15000) });
      if (historical.ok) {
        const found = await historical.json();
        assert.equal(found.hash, entry.hash);
        const stage = found.successful ? "confirmed" : "failed";
        persist({ name, stage, hash: entry.hash, ledger: found.ledger });
        return found.successful;
      }
      if (historical.status === 404) {
        persist({ name, stage: "expired_unseen", hash: entry.hash });
        return false;
      }
    }
    throw new Error("Unresolved setup transaction " + entry.hash);
  }

  async function submitSetup(name, source, op, isSoroban = true, sorobanData) {
    checkDeadline();
    const entries = attempts().filter(item => item.name === name);
    if (entries.some(item => item.stage === "confirmed")) return;
    const submitted = entries.filter(item => item.stage === "submitted");
    const pending = submitted.findLast(item => !entries.some(other =>
      other.hash === item.hash && ["confirmed", "failed", "expired_unseen"].includes(other.stage)));
    if (pending && await observe(name, pending)) return;
    assert.ok(submitted.length < 3, "setup step repeatedly failed: " + name);
    const alias = aliases.get(source);
    assert.ok(alias, "unexpected setup signer");
    const account = await server.getAccount(source);
    let tx = new TransactionBuilder(account, {
      fee: "1000", networkPassphrase: Networks.TESTNET, sorobanData,
    }).addOperation(op).setTimeout(90).build();
    if (isSoroban) {
      const simulation = await server.simulateTransaction(tx, undefined, sorobanData ? undefined : "record");
      assert.ok(rpc.Api.isSimulationSuccess(simulation) && !rpc.Api.isSimulationRestore(simulation),
        "setup simulation failed: " + name + " " + simulation.error);
      tx = rpc.assembleTransaction(tx, simulation).build();
    }
    const used = setupBudgetUsed(attempts());
    assert.ok(used + BigInt(tx.fee) <= MAX_SETUP_FEE, "setup budget exhausted");
    assert.equal(tx.source, source);
    assert.equal(tx.operations.length, 1);
    assert.equal(tx.signatures.length, 0);
    const unsigned = join(config.stateDir, "unsigned-" + randomUUID() + ".xdr");
    writeFileSync(unsigned, tx.toXDR(), { flag: "wx" });
    let signed;
    try {
      const encoded = command("stellar.exe", ["tx", "sign", "--quiet", "--config-dir", setup.configDir,
        "--network-passphrase", Networks.TESTNET, "--rpc-url", RPC, "--sign-with-key", alias, unsigned],
        { env: cliEnv, timeout: 30000 });
      signed = TransactionBuilder.fromXDR(encoded, Networks.TESTNET);
    } finally {
      unlinkSync(unsigned);
    }
    const hash = tx.hash().toString("hex");
    assert.equal(signed.hash().toString("hex"), hash);
    assert.equal(signed.signatures.length, 1);
    assert.ok(Keypair.fromPublicKey(source).verify(signed.hash(), signed.signatures[0].signature()));
    checkDeadline();
    const entry = { name, stage: "submitted", hash, feeBid: tx.fee, expiresAt: Number(tx.timeBounds.maxTime) * 1000 };
    assert.ok(Number.isFinite(entry.expiresAt) && entry.expiresAt > Date.now());
    persist(entry);
    const sent = await server.sendTransaction(signed);
    assert.equal(sent.hash, hash);
    assert.equal(sent.status, "PENDING", "setup submission requires reconciliation");
    assert.ok(await observe(name, entry, true), "setup transaction failed");
    console.log("Setup confirmed", name, hash, "fee bid", tx.fee);
  }

  let candidate;
  if (existsSync(pointer)) candidate = JSON.parse(readFileSync(pointer, "utf8"));
  else {
    candidate = { id: randomUUID(), payerSalt: randomBytes(32).toString("hex") };
    atomicJson(pointer, candidate);
  }
  assert.match(candidate.id, /^[0-9a-f-]{36}$/);
  const prepared = prepareLiveCreditOrder(candidate.id, candidate.payerSalt, MAX_TRANSFER_FEE);
  const o = prepared.order;
  const work = join(config.stateDir, candidate.id);
  mkdirSync(work, { recursive: true });
  const slotFile = join(work, "slot.json");
  function publishSlot(slot) {
    checkDeadline();
    assert.equal(slot.payer, o.payer);
    assert.equal(slot.payerSalt, o.payerSalt);
    assert.equal(slot.validUntil, candidate.validUntil);
    // The slot and public proof are the only data sent to the server.
    const published = command("ssh.exe", ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", config.sshHost,
      "sudo /usr/local/sbin/neurochain-full-orbit-add-slot"], { input: JSON.stringify(slot) + "\n", timeout: 30000 });
    assert.ok(["added", "already_present"].includes(published));
    atomicJson(join(work, "published.json"), { payer: slot.payer, published, at: new Date().toISOString() });
    unlinkSync(pointer);
    console.log("Slot published", slot.payer, "valid until", slot.validUntil,
      "budget bid", setupBudgetUsed(attempts()).toString());
  }
  // An upload may have succeeded even if its SSH response was lost. Retry
  // the exact manifest append instead of inspecting a possibly spent payer.
  if (existsSync(slotFile)) {
    const slot = JSON.parse(readFileSync(slotFile, "utf8"));
    assert.ok(slot.validUntil > (await server.getLatestLedger()).sequence + 1000);
    publishSlot(slot);
    return;
  }
  const proofFile = join(work, "proof.json");
  if (!existsSync(proofFile)) {
    const input = join(work, "private_input.json");
    if (!existsSync(input)) atomicJson(input, prepareLiveCreditProofInput(prepared,
      randomBytes(32).toString("hex"), randomBytes(32).toString("hex")));
    const output = join(work, "proof-" + randomUUID() + ".json");
    const script = fileURLToPath(new URL("./full-orbit-refill-prove.sh", import.meta.url));
    console.log("Generating unique Groth16 proof", candidate.id);
    const log = command("wsl.exe", ["-d", "Ubuntu", "--exec", "bash", wslPath(script), wslPath(input), wslPath(output)],
      { timeout: 25 * 60_000, maxBuffer: 4 * 1024 * 1024 });
    assert.match(log, /receipt_verified=true/);
    assert.match(log, /decision=approved/);
    assert.match(log, /proof_kind=groth16/);
    renameSync(output, proofFile);
    console.log("Groth16 proof generated", candidate.id);
  }
  const proof = JSON.parse(readFileSync(proofFile, "utf8"));
  const verify = command("cargo.exe", ["test", "--offline", "--locked", "--manifest-path",
    "hackathons/stellar-real-world-zk/soroban/Cargo.toml", "--test", "groth16_proof",
    "generated_live_credit_proof_matches_the_prospective_payer", "--", "--ignored", "--exact"],
    { timeout: 180000, env: { ...process.env, NC_FULL_ORBIT_PROOF_PATH: proofFile,
      NC_FULL_ORBIT_TEST_PAYER: o.payer, NC_FULL_ORBIT_TEST_RECIPIENT: o.payTo } });
  assert.match(verify, /1 passed/);
  checkDeadline();
  if (!candidate.validUntil) {
    candidate.validUntil = (await server.getLatestLedger()).sequence + 180000;
    atomicJson(pointer, candidate);
  }
  const latest = (await server.getLatestLedger()).sequence;
  assert.ok(candidate.validUntil > latest + 1000, "prepared candidate approval window is stale");
  const instanceKey = id => xdr.LedgerKey.contractData(new xdr.LedgerKeyContractData({
    contract: Address.fromString(id).toScAddress(), key: xdr.ScVal.scvLedgerKeyContractInstance(),
    durability: xdr.ContractDataDurability.persistent(),
  }));
  const codeKey = hex => xdr.LedgerKey.contractCode(new xdr.LedgerKeyContractCode({ hash: Buffer.from(hex, "hex") }));
  const instanceKeys = [setup.router, setup.groth16, setup.token, setup.attestation].map(instanceKey);
  const shared = [...instanceKeys, codeKey(PAYER_WASM)];
  for (const entry of (await server.getLedgerEntries(...instanceKeys)).entries) {
    const exec = entry.val.contractData().val().instance().executable();
    if (exec.switch().name === "contractExecutableWasm") shared.push(codeKey(exec.wasmHash().toString("hex")));
  }
  async function ensureTtl(name, keys) {
    const unique = [...new Map(keys.map(key => [key.toXDR("base64"), key])).values()];
    const entries = await server.getLedgerEntries(...unique);
    const short = unique.filter(key => {
      const entry = entries.entries.find(item => item.key.toXDR().equals(key.toXDR()));
      assert.ok(entry, "required persistent state missing");
      return entry.liveUntilLedgerSeq < candidate.validUntil + 1000;
    });
    if (short.length) {
      const data = new SorobanDataBuilder().setReadOnly(short).build();
      await submitSetup(candidate.id + ":" + name, setup.owner, Operation.extendFootprintTtl({ extendTo: TTL }), true, data);
    }
    const after = await server.getLedgerEntries(...unique);
    for (const key of unique) {
      const entry = after.entries.find(item => item.key.toXDR().equals(key.toXDR()));
      assert.ok(entry && entry.liveUntilLedgerSeq >= candidate.validUntil + 1000, "persistent TTL insufficient");
    }
  }
  await ensureTtl("shared-ttl", shared);
  const alice = await json(HORIZON + "/accounts/" + setup.alice);
  const line = alice.balances.find(item => item.asset_code === "NCPT" && item.asset_issuer === setup.owner);
  assert.ok(line, "NCPT trustline missing");
  const remaining = (await json(STATUS)).remaining;
  const limit = trustlineTarget(line, config.target, remaining);
  if (limit) {
    await submitSetup(candidate.id + ":trustline:" + limit, setup.alice,
      Operation.changeTrust({ asset: new Asset("NCPT", setup.owner), limit }), false);
  }
  const val = address => Address.fromString(address).toScVal();
  await submitSetup(candidate.id + ":deploy", setup.owner, Operation.createCustomContract({
    address: Address.fromString(setup.owner), wasmHash: Buffer.from(PAYER_WASM, "hex"),
    salt: Buffer.from(o.payerSalt, "hex"), constructorArgs: [val(o.owner), val(o.attestation)],
  }));
  const journal = Buffer.from(proof.journal_hex, "hex");
  await submitSetup(candidate.id + ":authorize", setup.owner, new Contract(o.attestation).call("authorize_policy",
    xdr.ScVal.scvBytes(journal.subarray(92, 124)), xdr.ScVal.scvU32(journal.readUInt32BE(124))));
  await submitSetup(candidate.id + ":mint", setup.owner, new Contract(o.asset).call("mint",
    val(o.payer), nativeToScVal(BigInt(o.amount), { type: "i128" })));
  await submitSetup(candidate.id + ":approve", setup.owner, new Contract(o.payer).call("approve",
    val(o.asset), val(o.payTo), nativeToScVal(BigInt(o.amount), { type: "u64" }), xdr.ScVal.scvU32(candidate.validUntil)));
  const inspect = await inspectLiveTestnetCreditOrder(candidate.id, o.payerSalt, proof, config.preflightSponsor, MAX_TRANSFER_FEE);
  assert.equal(inspect.inspection.feeStatus, "verified_unsigned");
  const keys = inspect.inspection.persistentFootprint.map(key => xdr.LedgerKey.fromXDR(key, "base64"));
  await ensureTtl("payer-ttl", keys);
  const final = await inspectLiveTestnetCreditOrder(candidate.id, o.payerSalt, proof, config.preflightSponsor, MAX_TRANSFER_FEE);
  assert.equal(final.inspection.feeStatus, "verified_unsigned");
  assert.equal(final.inspection.approvalValidUntil, candidate.validUntil);
  const slot = { payer: o.payer, payerSalt: o.payerSalt, validUntil: candidate.validUntil, proof };
  atomicJson(join(work, "inspection.json"), final.inspection);
  atomicJson(slotFile, slot);
  console.log("Preflight verified", slot.payer, "fee", final.inspection.totalFeeStroops);
  publishSlot(slot);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  assert.equal(process.argv.length, 4);
  assert.equal(process.argv[2], "--live-refill");
  await main(process.argv[3]);
}
