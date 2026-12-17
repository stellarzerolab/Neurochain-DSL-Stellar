import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { resolve } from 'node:path';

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

export function renderReport(stdout, now) {
  const { tx, plan } = readRun(stdout);
  const rows = checks.map(([question, line, why]) => {
    const outcome = line.split(' -> ')[1];
    const paid = outcome.startsWith('transferred');
    const label = paid ? 'Transferred' : outcome.startsWith('transfer failed') ? 'Rolled back' : 'Blocked';
    return '<details class="case"><summary>' + question + '<span class="' + (paid ? 'paid' : 'stop') +
      '">' + label + '</span></summary><p>' + why + '</p><code>' + line + '</code></details>';
  }).join('\n');
  const report = readFileSync(new URL('report.html.in', import.meta.url), 'utf8')
    .replaceAll('{{TX}}', tx).replaceAll('{{PLAN}}', plan).replace('{{RUN}}', now).replace('{{CASES}}', rows);
  need(!report.includes('{{'), 'Unresolved report field');
  return report;
}

function main() {
  console.log('NeuroChain   /   Full Orbit     ·     Offline verification');
  console.log('Building the locked Soroban tests. The first build can take several minutes.');
  const stdout = runChecks();
  process.stdout.write(stdout);
  const now = new Date().toISOString();
  const report = renderReport(stdout, now);
  const directory = resolve(root, 'target/full-orbit');
  mkdirSync(directory, { recursive: true });
  const file = resolve(directory, 'report-' + now.replaceAll(':', '-') + '.html');
  writeFileSync(file, report, { flag: 'wx' });
  console.log('Verified the recorded Testnet proof and effects. The separate SDK run paid Alice once.');
  console.log('Open the offline report: ' + pathToFileURL(file).href);
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try {
    main();
  } catch (error) {
    console.error('No new report. ' + error.message);
    process.exitCode = 1;
  }
}
