import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { resolve } from 'node:path';
import { readCreditReceipt } from './testnet-credit-receipt.mjs';

const pilot = 'full_orbit::recorded_transfer_and_approval_share_one_operation';
const walkthrough = 'transfer::exact_owner_approval_transfers_once_and_rolls_back_on_token_failure';
const root = fileURLToPath(new URL('../../', import.meta.url));
const manifest = 'hackathons/stellar-real-world-zk/soroban/Cargo.toml';
const checks = [
  ['No owner approval', 'Proof supplied without owner approval -> blocked (ApprovalUnavailable)',
    'The proof covers policy compliance. The owner still has to authorize an operation.'],
  ['Raise the price to 6', 'Change 5 to 6 -> blocked (PlanMismatch)',
    'The amount changes the action plan. The original approval remains unused.'],
  ['Pay Bob instead', 'Change Alice to Bob -> blocked (PlanMismatch)',
    'The approved plan names Alice. Bob receives nothing.'],
  ['Swap the token', 'Same symbol, different token contract -> blocked (TokenMismatch)',
    'Both tokens have the same ticker. The owner approved only one contract address.'],
  ['Switch networks', 'Same call on another network -> blocked (NetworkMismatch)',
    'The owner bound this operation to one network.'],
  ['Spend more than the balance', 'Only 4 tokens available -> transfer failed, approval still unused',
    'The token call fails. Soroban rolls back the usage marker so the approval remains available.'],
  ['Match the exact instruction', 'Matching Groth16 proof and owner approval -> transferred 5 to Alice once',
    'The proof, approval and call agree. The gate pays Alice and marks operation 1 as used.'],
  ['Repeat the call', 'Reuse approval -> blocked (ApprovalUsed)',
    'The same approval cannot pay twice. The gate also rejects it after an SDK restart and restoration.'],
];

function need(condition, reason) {
  if (!condition) throw new Error(reason);
}

// Fail closed if a filter selects no tests or Rust's output contract changes.
export function readRun(stdout) {
  const lines = stdout.trim().split(/\r?\n/);
  const once = line => need(lines.filter(item => item === line).length === 1,
    'Missing or duplicate test evidence: ' + line);
  for (const name of [pilot, walkthrough]) once('---- ' + name + ' stdout ----');
  need(/^test result: ok\. 2 passed; 0 failed; 0 ignored;/.test(lines.at(-1)), 'Expected two passing Rust tests');
  for (const [, line] of checks) once(line);
  once('Changed plan under the pilot seal -> blocked (InvalidAttestation)');
  once('Reload ledger before approval expiry -> blocked (ApprovalUsed)');
  once('After SDK restoration -> replay and reapproval blocked');
  once('Balances | gate 12 -> 7 | Alice 0 -> 5 | Bob 0 -> 0');
  const capture = lines.find(line => line.startsWith('Testnet capture |'));
  const verified = lines.find(line => line.startsWith('Groth16 verified |'));
  const tx = capture?.match(/^Testnet capture \| ledger 6285295 \| transaction ([0-9a-f]{64})$/);
  const plan = verified?.match(/^Groth16 verified \| plan ([0-9a-f]{64}) \| approval #1 used once \| 5 NCPT to Alice$/);
  need(tx && plan, 'Missing the transfer or proof record');
  once(capture);
  once(verified);
  return { tx: tx[1], plan: plan[1] };
}

export function runChecks() {
  const result = spawnSync('cargo', [
    'test', '--offline', '--locked', '--quiet', '--release', '--manifest-path', manifest,
    '--test', 'groth16_proof', '--', '--exact', pilot, walkthrough, '--show-output', '--color', 'never',
  ], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    process.stderr.write(result.stdout);
    throw new Error('Cargo failed. See the Full Orbit README for prerequisites.');
  }
  return result.stdout;
}

export function runFullOrbitChain() {
  const facilitator = resolve(root, 'services/x402-stellar-facilitator');
  const build = spawnSync(process.execPath, ['node_modules/typescript/bin/tsc', '-p', 'tsconfig.json'], {
    cwd: facilitator, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'],
  });
  if (build.error) throw build.error;
  if (build.status !== 0) {
    process.stderr.write(build.stdout);
    throw new Error('Facilitator build failed. Install the locked dependencies as documented.');
  }
  const result = spawnSync(process.execPath, ['scripts/check-exact-contract-account.mjs', '--full-orbit'], {
    cwd: facilitator, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'],
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    process.stderr.write(result.stdout);
    throw new Error('Full Orbit Bazaar/x402 integration failed.');
  }
  return result.stdout;
}

export function readChain(stdout) {
  const prefix = 'FULL_ORBIT_CHAIN ';
  const lines = stdout.split(/\r?\n/).filter(line => line.startsWith(prefix));
  need(lines.length === 1, 'Expected exactly one Full Orbit chain result');
  const chain = JSON.parse(lines[0].slice(prefix.length));
  for (const key of ['callDigest', 'otherCallDigest', 'actionPlanHash', 'proofPlanHash', 'policyCommitment', 'paymentRequestDigest']) {
    need(typeof chain[key] === 'string' && /^[0-9a-f]{64}$/.test(chain[key]), 'Invalid chain digest: ' + key);
  }
  need(chain.callDigest !== chain.otherCallDigest, 'The two Bazaar calls must have different bindings');
  const expected = {
    resource: 'https://offline.invalid/credits', network: 'stellar:testnet', assetSymbol: 'aaa', amount: '50000000',
    policyVersion: 10, policyDecision: 'approved', exactVerify: 'accepted', proofVerification: 'soroban_sdk_verified',
    settlement: 'simulated_success', payerBalanceBefore: '120000000', payerBalanceAfter: '70000000',
    recipientBalanceAfter: '50000000', approvalUsed: true,
    changedPrice: 'proof_binding_rejected', changedRecipient: 'policy_blocked', pending: 'settlement_pending',
    wrongResource: 'payment_required', correct: 'service_call_authorized', replay: 'access_replay_blocked',
    wrongResourceAfter: 'payment_required', grants: 1, deliveries: 1, networkCalls: 0,
  };
  for (const [key, value] of Object.entries(expected)) need(chain[key] === value, 'Invalid chain evidence: ' + key);
  const credit = chain.localCredit;
  need(credit?.credits === 1 && credit.callDigest === chain.callDigest &&
    credit.requestId === 'full-orbit-credits-1' && credit.resourceKey === 'mcp:' + chain.resource + '#deliver_credits',
    'Missing service credit for the original Bazaar order');
  need(typeof chain.asset === 'string' && /^C[A-Z2-7]{55}$/.test(chain.asset), 'Invalid SDK asset address');
  need(typeof chain.payTo === 'string' && /^G[A-Z2-7]{55}$/.test(chain.payTo), 'Invalid SDK recipient address');
  const agent = chain.agent;
  const agentFields = {
    goal: 'Buy one service credit from Alice at https://offline.invalid/credits for up to 5 test tokens.',
    searchTool: 'search_stellar_bazaar', searchCode: 'search_completed',
    selectedResource: chain.resource, paidTool: 'proxy_paid_stellar_call',
    unpaidCode: 'payment_required', orderId: credit.requestId,
  };
  for (const [key, value] of Object.entries(agentFields)) need(agent?.[key] === value, 'Invalid agent evidence: ' + key);
  need(Array.isArray(agent.discoveredResources) && agent.discoveredResources.length === 2 &&
    agent.discoveredResources.includes(chain.resource) &&
    agent.discoveredResources.includes('https://offline.invalid/other-credits'), 'Missing both discovered resources');
  const delivered = agent.result?.credit;
  need(agent.result?.code === chain.correct && delivered?.credits === 1 &&
    delivered.requestId === credit.requestId && delivered.resourceKey === credit.resourceKey &&
    delivered.callDigest === credit.callDigest, 'Agent response does not match the delivered credit');
  for (const [key, code] of [
    ['pending', chain.pending], ['wrongResource', chain.wrongResource],
    ['replay', chain.replay], ['concurrentReplay', chain.replay],
  ]) {
    need(agent[key]?.code === code && agent[key]?.credit === null, 'Unexpected service response: ' + key);
  }
  return chain;
}

function renderChain(stdout) {
  if (stdout === null) return '';
  const chain = readChain(stdout);
  return `<section class="chain">
    <h2>One paid Bazaar request</h2>
    <p>Offline scripted agent session · local SDK test tokens (${chain.assetSymbol})</p>
    <div class="agent-session">
      <div class="agent-request"><b>User request</b><p>${chain.agent.goal}</p></div>
      <div class="agent-exchange"><b>Agent → Bazaar</b><code>${chain.agent.searchTool}</code><p>Found ${chain.agent.discoveredResources.length} services. Selected <code>${chain.agent.selectedResource}</code></p></div>
      <div class="agent-exchange"><b>Service → Agent</b><code>${chain.agent.unpaidCode}</code><p>Order ${chain.agent.orderId} · 5 tokens to Alice</p></div>
      <div class="agent-delivery"><b>Service → Agent</b><code>${chain.agent.paidTool} · ${chain.agent.result.code}</code><p><strong>${chain.agent.result.credit.credits} service credit received.</strong> Order ${chain.agent.result.credit.requestId} completed after simulated settlement.</p></div>
    </div>
    <ol class="steps">
      <li><b>Bazaar discovery</b><span>Exact resource identified · payment required</span></li>
      <li><b>Typed ActionPlan</b><span>Purchase credits · 5 tokens · Alice</span></li>
      <li><b>Deterministic policy</b><span>Approved · matching proof commitment, version ${chain.policyVersion}</span></li>
      <li><b>Groth16 + owner approval</b><span>SDK verifier accepted the proof; transfer and approval use are atomic</span></li>
      <li><b>x402 exact</b><span>Locked verifier accepted the direct transfer payload using local host evidence</span></li>
      <li><b>Local service delivery</b><span>After simulated settlement, deliver_credits added one credit to order ${chain.localCredit.requestId}.</span></li>
    </ol>
    <div class="chain-results">
      <div><b>Changed price</b><span>Proof binding rejected</span></div>
      <div><b>Changed recipient</b><span>Policy blocked</span></div>
      <div><b>Pending settlement</b><span>Access blocked</span></div>
      <div><b>Different resource</b><span>Payment required</span></div>
      <div><b>Correct paid call</b><span class="chain-ok">Delivered once</span></div>
      <div><b>Replay / concurrent repeat</b><span>Access blocked · 0 extra credits</span></div>
    </div>
    <details><summary>Inspect the exact binding</summary>
      <dl class="chain-digests"><dt>Resource</dt><dd><code>${chain.resource}</code></dd>
      <dt>Token contract</dt><dd><code>${chain.asset}</code></dd>
      <dt>Recipient</dt><dd><code>${chain.payTo}</code></dd>
      <dt>ActionPlan hash</dt><dd><code>${chain.actionPlanHash}</code></dd>
      <dt>Proof plan hash</dt><dd><code>${chain.proofPlanHash}</code></dd>
      <dt>Policy commitment</dt><dd><code>${chain.policyCommitment}</code></dd>
      <dt>Paid call digest</dt><dd><code>${chain.callDigest}</code></dd>
      <dt>Other resource digest</dt><dd><code>${chain.otherCallDigest}</code></dd>
      <dt>Verified x402 request digest</dt><dd><code>${chain.paymentRequestDigest}</code></dd></dl>
    </details>
    <p class="chain-note">The scripted agent calls the existing MCP parity handlers and Rust service-access gate. The local Soroban SDK supplies proof and transfer events. Owner authorization and settlement use test fixtures. The agent received a credit response and a fresh SQLite connection confirmed exactly one local service credit after concurrent requests and replay.</p>
  </section>`;
}

function renderCreditReceipt(receipt) {
  if (!receipt) return '';
  const { settlement, delivery, feeChargedStroops } = receipt;
  return `<section class="chain">
    <h2>5 NCPT on Testnet, one Bazaar credit</h2>
    <p>On 19 December 2026, the x402 facilitator settled a payment to Alice in ledger ${settlement.ledger.toLocaleString('en-US')}.
    The network charged ${Number(feeChargedStroops).toLocaleString('en-US')} stroops.</p>
    <dl class="chain-digests"><dt>Paid Bazaar order</dt><dd><code>${delivery.credit.requestId}</code></dd>
    <dt>Local service credits delivered</dt><dd>${delivery.credit.credits}</dd></dl>
    <p>The local delivery journal recorded the credit after settlement. A request for another resource received zero credits.
    Reopening the journal and repeating the original request also yielded zero additional credits.</p>
    <div class="links"><a href="https://stellar.expert/explorer/testnet/tx/${settlement.transactionHash}" rel="noreferrer">View the payment on Stellar Testnet ↗</a></div>
  </section>`;
}

export function renderReport(stdout, now, chainStdout = null, receipt = null) {
  const { tx, plan } = readRun(stdout);
  const rows = checks.map(([question, line, why]) => {
    const outcome = line.split(' -> ')[1];
    const paid = outcome.startsWith('transferred');
    const label = paid ? 'Transferred' : outcome.startsWith('transfer failed') ? 'Rolled back' : 'Blocked';
    return '<details class="case"><summary>' + question + '<span class="' + (paid ? 'paid' : 'stop') +
      '">' + label + '</span></summary><p>' + why + '</p><code>' + line + '</code></details>';
  }).join('\n');
  const report = readFileSync(new URL('report.html.in', import.meta.url), 'utf8')
    .replaceAll('{{TX}}', tx).replaceAll('{{PLAN}}', plan).replace('{{RUN}}', now).replace('{{CASES}}', rows)
    .replace('{{CREDIT_RECEIPT}}', renderCreditReceipt(receipt)).replace('{{CHAIN}}', renderChain(chainStdout));
  need(!report.includes('{{'), 'Unresolved report field');
  return report;
}

async function main() {
  const args = process.argv.slice(2);
  need(args.length === 0 || (args.length === 1 && args[0] === '--transfer-only'), 'Expected no arguments or --transfer-only');
  console.log('NeuroChain   /   Full Orbit     ·     Offline verification');
  console.log('Building the locked Soroban tests. The first build can take several minutes.');
  const stdout = runChecks();
  process.stdout.write(stdout);
  let chainStdout = null;
  let receipt = null;
  if (args.length === 0) {
    console.log('Checking Bazaar discovery, ActionPlan, policy, Groth16, x402 exact and settled access.');
    chainStdout = runFullOrbitChain();
    process.stdout.write(chainStdout);
    const { agent } = readChain(chainStdout);
    console.log(`User: ${agent.goal}`);
    console.log(`Agent: ${agent.searchTool} found ${agent.discoveredResources.length} services; selected ${agent.selectedResource}`);
    console.log(`Service: ${agent.unpaidCode} | order ${agent.orderId}`);
    console.log(`Agent received: ${agent.result.credit.credits} service credit | order ${agent.result.credit.requestId} | replay ${agent.replay.code}`);
    receipt = await readCreditReceipt();
    console.log(`Recorded Testnet payment ${receipt.settlement.transactionHash} | 5 NCPT to Alice | fee ${receipt.feeChargedStroops} stroops`);
    console.log(`Local Bazaar order ${receipt.delivery.credit.requestId} | credits: ${receipt.delivery.credit.credits} | other resource: payment required | replay: blocked`);
  }
  const now = new Date().toISOString();
  const report = renderReport(stdout, now, chainStdout, receipt);
  const directory = resolve(root, 'target/full-orbit');
  mkdirSync(directory, { recursive: true });
  const file = resolve(directory, 'report-' + now.replaceAll(':', '-') + '.html');
  writeFileSync(file, report, { flag: 'wx' });
  console.log('Verified the recorded Testnet proof and effects. The separate SDK run paid Alice once.');
  if (chainStdout !== null) console.log('The local Bazaar service delivered one credit to the paid order.');
  console.log('Open the offline report: ' + pathToFileURL(file).href);
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try {
    await main();
  } catch (error) {
    console.error('No new report. ' + error.message);
    process.exitCode = 1;
  }
}
