use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use tempfile::TempDir;

fn assert_contains_in_order(haystack: &str, needles: &[&str]) {
    let mut pos = 0usize;
    for needle in needles {
        let Some(offset) = haystack[pos..].find(needle) else {
            panic!("expected to find `{needle}` after byte position {pos}\n{haystack}");
        };
        pos += offset + needle.len();
    }
}

fn help_row(command: &str, description: &str) -> String {
    format!("- {:<58} {}", command, description)
}

fn create_fake_stellar_cli() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("create temp dir for fake stellar cli");
    #[cfg(windows)]
    let cli_path = dir.path().join("stellar.cmd");
    #[cfg(not(windows))]
    let cli_path = dir.path().join("stellar");

    #[cfg(windows)]
    let script = "@echo off\r\nif \"%1\"==\"keys\" if \"%2\"==\"generate\" (echo generated alias %3& exit /b 0)\r\nif \"%1\"==\"keys\" if \"%2\"==\"address\" (echo GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX& exit /b 0)\r\necho unexpected args %* 1>&2\r\nexit /b 1\r\n";
    #[cfg(not(windows))]
    let script = "#!/usr/bin/env sh\nif [ \"$1\" = \"keys\" ] && [ \"$2\" = \"generate\" ]; then\n  echo \"generated alias $3\"\n  exit 0\nfi\nif [ \"$1\" = \"keys\" ] && [ \"$2\" = \"address\" ]; then\n  echo \"GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX\"\n  exit 0\nfi\necho \"unexpected args: $@\" >&2\nexit 1\n";

    fs::write(&cli_path, script).expect("write fake stellar cli");
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&cli_path)
            .expect("metadata for fake stellar cli")
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&cli_path, perms).expect("chmod fake stellar cli");
    }

    (dir, cli_path)
}

fn create_fake_zk_stellar_cli() -> (TempDir, PathBuf, PathBuf) {
    create_fake_zk_stellar_cli_with_action_plan_hash(
        "a008efa4f3ecbdf88b9bcc3ed4c7672994136f16074e8fddd6bb8192ea7970cd",
    )
}

fn create_fake_zk_stellar_cli_with_action_plan_hash(
    action_plan_hash: &str,
) -> (TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("create temp dir for fake ZK Stellar CLI");
    let log_path = dir.path().join("stellar-args.log");
    #[cfg(windows)]
    let cli_path = dir.path().join("stellar-zk.cmd");
    #[cfg(not(windows))]
    let cli_path = dir.path().join("stellar-zk");

    let accepted = format!(
        r#"{{"action_plan_hash":"{action_plan_hash}","policy_commitment":"f208fb657dcf4a6b4f339e6402da536dd1f86a3e353282426d622c1bb5e21150","policy_version":7,"decision_status":0,"exit_code":0,"reason_code":0,"requires_approval":false,"audit_nullifier":"c62e6a97e27f67c0370a45b52ff84f27796b9d7f55df02ad35aff2e90b7328da","next_step":"EligibleForSeparateApprovalFlow"}}"#
    );
    #[cfg(windows)]
    let script = format!(
        "@echo off\r\necho %*>>\"{}\"\r\nif \"%1\"==\"keys\" if \"%2\"==\"address\" (echo GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX& exit /b 0)\r\necho %* | findstr /C:\" is_consumed \" >nul && (echo true& exit /b 0)\r\necho {}\r\nexit /b 0\r\n",
        log_path.to_string_lossy(),
        accepted
    );
    #[cfg(not(windows))]
    let script = format!(
        "#!/usr/bin/env sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = \"keys\" ] && [ \"$2\" = \"address\" ]; then\n  echo GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX\n  exit 0\nfi\ncase \" $* \" in\n  *\" is_consumed \"*) echo true ;;\n  *) echo '{}' ;;\nesac\n",
        log_path.to_string_lossy(),
        accepted
    );

    fs::write(&cli_path, script).expect("write fake ZK Stellar CLI");
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&cli_path)
            .expect("metadata for fake ZK Stellar CLI")
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&cli_path, perms).expect("chmod fake ZK Stellar CLI");
    }

    (dir, cli_path, log_path)
}

fn spawn_zk_horizon_server() -> (String, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ZK Horizon test server");
    let addr = listener
        .local_addr()
        .expect("ZK Horizon test server local addr");
    let previous_hash = "1".repeat(64);
    let submitted_hash = "2".repeat(64);
    let previous_hash_for_thread = previous_hash.clone();
    let submitted_hash_for_thread = submitted_hash.clone();
    thread::spawn(move || {
        let mut transaction_requests = 0usize;
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 2048];
            let n = match stream.read(&mut buf) {
                Ok(n) => n,
                Err(_) => continue,
            };
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");

            let (status, body) = if path.contains("/transactions") {
                let hash = if transaction_requests == 0 {
                    &previous_hash_for_thread
                } else {
                    &submitted_hash_for_thread
                };
                transaction_requests += 1;
                (
                    "200 OK",
                    format!(r#"{{"_embedded":{{"records":[{{"hash":"{hash}"}}]}}}}"#),
                )
            } else {
                ("404 Not Found", r#"{"error":"not found"}"#.to_string())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (format!("http://{addr}"), submitted_hash)
}

fn spawn_friendbot_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind friendbot test server");
    let addr = listener
        .local_addr()
        .expect("friendbot test server local addr");
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 2048];
            let n = match stream.read(&mut buf) {
                Ok(n) => n,
                Err(_) => continue,
            };
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");

            let (status, body) = if path.starts_with("/friendbot") {
                ("200 OK", r#"{"result":"ok"}"#)
            } else {
                ("404 Not Found", r#"{"error":"not found"}"#)
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://{}/friendbot", addr)
}

#[test]
fn stellar_repl_help_and_exit_work() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let result = cmd
        .write_stdin("help\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("NeuroChain Stellar REPL"))
        .stdout(contains("Stellar REPL quick start:"))
        .stdout(contains("Canonical stages:").not())
        .stdout(contains("Policy decisions:").not())
        .stdout(contains("REPL role:").not())
        .stdout(contains(
            "Mode: plan-only. Plain-text intents do not sign or submit.",
        ))
        .stdout(contains("Transfer 5 XLM to <G-address>"))
        .stdout(contains("help dsl"))
        .stdout(contains("zk.demo approved"))
        .stdout(contains("Inspect local ZK bindings only"))
        .stdout(contains(
            "Approval and ZK evidence do not grant execution permission.",
        ))
        .stdout(contains("Soroban v2 template prompts").not())
        .stdout(contains("claim_rewards").not())
        .stdout(contains("deposit").not())
        .stdout(contains("swap").not())
        .stdout(contains("wallet_generate").not())
        .stdout(contains("wallet_bootstrap").not())
        .stdout(contains("setup testnet").not())
        .stdout(contains("zk.stellar.attest").not())
        .stdout(contains("soroban.contract.deploy").not())
        .stdout(contains("Exiting"));

    let stdout = String::from_utf8_lossy(&result.get_output().stdout);
    let help = stdout
        .split_once("Stellar REPL quick start:")
        .expect("quick help heading")
        .1
        .split("Enter Stellar prompt/code")
        .next()
        .expect("quick help body");
    assert_contains_in_order(
        help,
        &[
            "Mode: plan-only.",
            "Write an intent, then press Enter twice:",
            "Transfer 5 XLM to <G-address>",
            "Commands:",
            "help all",
        ],
    );
    assert!(
        help.lines().filter(|line| !line.trim().is_empty()).count() <= 14,
        "quick help must stay compact; detailed explanations belong in help all"
    );
}

#[test]
fn stellar_repl_quick_help_reports_active_no_flow_session() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow")
        .write_stdin("help\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains(
            "Mode: plan-only. Plain-text intents do not sign or submit.",
        ))
        .stdout(contains("Mode: execution flow").not())
        .stdout(contains("Transfer 5 XLM to <G-address>"));
}

#[test]
fn stellar_repl_explicit_repl_mode_is_plan_only_without_flow_flag() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--repl")
        .write_stdin("help\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("Flow mode: disabled (default plan-only)"))
        .stdout(contains(
            "Mode: plan-only. Plain-text intents do not sign or submit.",
        ));
}

#[test]
fn stellar_repl_starts_with_flow_flag_only() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--flow")
        .write_stdin("help\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("NeuroChain Stellar REPL"))
        .stdout(contains(
            "Mode: execution flow (--flow). Plain-text intents may sign and submit.",
        ))
        .stdout(contains("Restart without --flow for plan-only planning."))
        .stdout(contains("Mode: plan-only.").not())
        .stdout(contains("Exiting"));
}

#[test]
fn stellar_repl_accepts_ai_model_line() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin("AI: \"models/intent_stellar/model.onnx\"\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains(
            "Intent model path set to: models/intent_stellar/model.onnx",
        ))
        .stdout(contains("Exiting"));
}

#[test]
fn stellar_repl_accepts_network_and_wallet_commands() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin("set network = \"testnet\"\n\nset wallet = \"nc-testnet\"\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("Network set to: testnet"))
        .stdout(contains("Wallet/source set to: nc-testnet"))
        .stdout(contains("Exiting"));
}

#[test]
fn stellar_repl_wallet_generate_creates_alias_and_sets_source() {
    let (_tmp_dir, fake_cli) = create_fake_stellar_cli();
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin(format!(
        "stellar_cli: \"{}\"\n\nwallet_generate: demo-alias\n\nshow setup\n\nexit\n\n",
        fake_cli.to_string_lossy()
    ))
    .assert()
    .success()
    .stdout(contains("Wallet key alias generated: demo-alias"))
    .stdout(contains(
        "Public key/address: GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX",
    ))
    .stdout(contains("Wallet/source set to: demo-alias"))
    .stdout(contains("- wallet/source: demo-alias"));
}

#[test]
fn stellar_repl_wallet_bootstrap_generates_funds_and_sets_source() {
    let (_tmp_dir, fake_cli) = create_fake_stellar_cli();
    let friendbot_url = spawn_friendbot_server();
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin(format!(
        "stellar_cli: \"{}\"\n\nfriendbot: \"{}\"\n\nwallet_bootstrap: demo-boot\n\nshow setup\n\nexit\n\n",
        fake_cli.to_string_lossy(),
        friendbot_url
    ))
    .assert()
    .success()
    .stdout(contains("Wallet key alias generated: demo-boot"))
    .stdout(contains(
        "Public key/address: GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX",
    ))
    .stdout(contains("Friendbot: friendbot funded account"))
    .stdout(contains("Wallet/source set to: demo-boot"))
    .stdout(contains("- wallet/source: demo-boot"));
}

#[test]
fn stellar_repl_accepts_runtime_setting_commands() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin(
        "intent_threshold: 0.60\n\nhorizon: https://horizon-testnet.stellar.org\n\nfriendbot: off\n\nstellar_cli: stellar\n\nsimulate_flag: \"--send no\"\n\nzk_contract: CTESTZKGUARDRAIL\n\nzk_instruction_leeway: 123456\n\ntxrep\n\ntxrep off\n\nx402\n\nx402 off\n\nasset_allowlist: XLM\n\nsoroban_allowlist: CTEST:transfer\n\ncontract_policy: contracts/demo/policy.json\n\ncontract_policy_dir: contracts\n\nallowlist_enforce\n\ncontract_policy_enforce\n\ndebug\n\ndebug off\n\nallowlist_enforce off\n\ncontract_policy_enforce off\n\nallowlist_enforce\n\nexit\n\n",
    )
    .assert()
    .success()
    .stdout(contains("Intent threshold set to: 0.60"))
    .stdout(contains("Horizon URL set to: https://horizon-testnet.stellar.org"))
    .stdout(contains("Friendbot set to: (disabled)"))
    .stdout(contains("Stellar CLI binary set to: stellar"))
    .stdout(contains("Soroban simulate flag set to: --send no"))
    .stdout(contains("ZK Guardrail contract set to: CTESTZKGUARDRAIL"))
    .stdout(contains("ZK instruction leeway set to: 123456"))
    .stdout(contains("Txrep preview: enabled"))
    .stdout(contains("Txrep preview: disabled"))
    .stdout(contains("x402 mode: enabled"))
    .stdout(contains("x402 mode: disabled"))
    .stdout(contains("Asset allowlist set to: XLM"))
    .stdout(contains("Soroban allowlist set to: CTEST:transfer"))
    .stdout(contains("Contract policy file: contracts/demo/policy.json"))
    .stdout(contains("Contract policy dir: contracts"))
    .stdout(contains("Allowlist enforce: enabled"))
    .stdout(contains("Contract policy enforce: enabled"))
    .stdout(contains("Intent debug trace: enabled"))
    .stdout(contains("Intent debug trace: disabled"))
    .stdout(contains("Allowlist enforce: disabled"))
    .stdout(contains("Contract policy enforce: disabled"))
    .stdout(contains("Exiting"));
}

#[test]
fn stellar_repl_supports_help_all_show_config_and_setup_testnet() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin(
        "help all\n\nshow config\n\nsetup testnet\n\ntxrep off\n\nshow config\n\nexit\n\n",
    )
    .assert()
    .success()
    .stdout(contains("Stellar REPL commands (all)"))
    .stdout(contains("Current REPL config:"))
    .stdout(contains(
        "Applied testnet baseline (network+horizon+friendbot).",
    ))
    .stdout(contains("Txrep preview: disabled"))
    .stdout(contains("- txrep_preview: off"))
    .stdout(contains("Exiting"));
}

#[test]
fn stellar_repl_help_all_is_sectioned_and_single_line_formatted() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin("help all\n\nexit\n\n")
        .output()
        .expect("run help all in repl");
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_contains_in_order(
        &stdout,
        &[
            "Stellar REPL commands (all):",
            "Canonical stages: Plan -> Evaluate -> optional Prove -> Verify -> separate capability decision.",
            "Policy decisions: not_evaluated | approved | requires_approval | blocked.",
            "REPL role: human learning and diagnostics; plan-only by default; use --flow only for an explicit execution flow.",
            "Approved is a policy decision, not execution or submit permission.",
            "Advanced operator setup (value required):",
            "Toggles (on/off):",
            "Prompt/Action commands:",
            "ZK Guardrail:",
            "Soroban v2 templates:",
            "Utility commands:",
        ],
    );

    let ai_row = help_row("AI: \"path\"", "set intent model path");
    let threshold_row = help_row("intent_threshold: <f32>", "set intent confidence threshold");
    let network_row = help_row(
        "network: testnet|mainnet|public",
        "set active network for flow",
    );
    let wallet_generate_row = help_row(
        "wallet_generate: <alias>",
        "generate local key alias (REPL; .nc needs unsafe opt-in)",
    );
    let wallet_bootstrap_row = help_row(
        "wallet_bootstrap: <alias>",
        "generate and fund alias (REPL; .nc needs unsafe opt-in)",
    );
    let txrep_row = help_row("txrep", "enable txrep preview in flow");
    let x402_row = help_row(
        "x402",
        "deprecated-candidate compatibility alias; enable x402-lite commands",
    );
    let enforce_row = help_row("allowlist_enforce", "enable allowlist enforce");
    let policy_row = help_row(
        "contract_policy: <path>",
        "set NC_CONTRACT_POLICY equivalent",
    );
    let policy_dir_row = help_row(
        "contract_policy_dir: <dir>",
        "set NC_CONTRACT_POLICY_DIR equivalent",
    );
    let policy_enforce_row = help_row("contract_policy_enforce", "enable contract policy enforce");
    let debug_row = help_row("debug", "enable intent pipeline trace");
    let intent_row = help_row(
        "set stellar intent from AI: \"...\"",
        "classify prompt -> ActionPlan",
    );
    let deploy_row = help_row(
        "soroban.contract.deploy alias=\"...\" wasm=\"...\"",
        "manual deploy action",
    );
    let set_var_row = help_row(
        "set <var> from AI: \"...\"",
        "predict with active model -> store variable",
    );
    let x402_request_row = help_row(
        "x402.request to=\"...\" amount=\"...\" asset_code=\"XLM\"",
        "deprecated-candidate compatibility alias; create challenge",
    );
    let x402_finalize_row = help_row(
        "x402.finalize challenge_id=\"last\"",
        "deprecated-candidate compatibility alias; finalize typed payment",
    );
    let zk_demo_approved_row = help_row(
        "zk.demo approved",
        "inspect bundled approved proof (no submit)",
    );
    let zk_demo_approval_row = help_row(
        "zk.demo requires_approval",
        "inspect bundled approval-required proof",
    );
    let zk_demo_blocked_row = help_row("zk.demo blocked", "inspect bundled allowlist-block proof");
    let zk_verify_row = help_row(
        "zk.verify action_plan=\"...\" proof=\"...\"",
        "inspect local JSON files (local CLI only)",
    );
    let zk_status_row = help_row("zk status", "show local binding + last Stellar result");
    let zk_stellar_verify_row = help_row(
        "zk.stellar.verify approved|requires_approval|blocked|last",
        "verify proof on Soroban without state changes",
    );
    let zk_stellar_attest_row = help_row(
        "zk.stellar.attest approved|requires_approval|blocked|last",
        "submit testnet proof-verification transaction",
    );
    let zk_stellar_consume_row = help_row(
        "zk.stellar.consume approved|requires_approval|blocked|last",
        "owner-only replay consume; local flow only",
    );
    let setup_row = help_row("show setup", "print active setup");
    let help_dsl_row = help_row("help dsl", "show normal NeuroChain DSL language help");
    let template_registry_row = help_row(
        "template registry",
        "policy-backed intent_templates in contract policy",
    );
    let template_hello_row = help_row("hello", "prompt example: Please say hello to World");
    let template_claim_row = help_row(
        "claim_rewards",
        "prompt example: Invoke contract rewards function claim_rewards",
    );
    let template_deposit_row = help_row(
        "deposit",
        "prompt example: Invoke contract deposit amount 100 asset USDC",
    );
    let template_swap_row = help_row(
        "swap",
        "prompt example: Invoke contract swap amount/from/to/min_out",
    );
    let template_parity_row = help_row(
        "parity",
        "same template core in REPL, .nc, and /api/stellar/intent-plan",
    );

    assert!(stdout.contains(&ai_row));
    assert!(stdout.contains(&threshold_row));
    assert!(stdout.contains(&network_row));
    assert!(stdout.contains(&wallet_generate_row));
    assert!(stdout.contains(&wallet_bootstrap_row));
    assert!(stdout.contains(&txrep_row));
    assert!(stdout.contains(&x402_row));
    assert!(stdout.contains(&enforce_row));
    assert!(stdout.contains(&policy_row));
    assert!(stdout.contains(&policy_dir_row));
    assert!(stdout.contains(&policy_enforce_row));
    assert!(stdout.contains(&debug_row));
    assert!(stdout.contains(&set_var_row));
    assert!(stdout.contains(&x402_request_row));
    assert!(stdout.contains(&x402_finalize_row));
    assert!(stdout.contains(&zk_demo_approved_row));
    assert!(stdout.contains(&zk_demo_approval_row));
    assert!(stdout.contains(&zk_demo_blocked_row));
    assert!(stdout.contains(&zk_verify_row));
    assert!(stdout.contains(&zk_stellar_verify_row));
    assert!(stdout.contains(&zk_stellar_attest_row));
    assert!(stdout.contains(&zk_stellar_consume_row));
    assert!(stdout.contains(&zk_status_row));
    assert!(stdout.contains(&intent_row));
    assert!(stdout.contains(&deploy_row));
    assert!(stdout.contains(&help_dsl_row));
    assert!(stdout.contains(&setup_row));
    assert!(stdout.contains(&template_registry_row));
    assert!(stdout.contains(&template_hello_row));
    assert!(stdout.contains(&template_claim_row));
    assert!(stdout.contains(&template_deposit_row));
    assert!(stdout.contains(&template_swap_row));
    assert!(stdout.contains(&template_parity_row));

    let advanced_setup_start = stdout
        .find("Advanced operator setup (value required):")
        .expect("advanced operator setup header");
    let toggle_start = stdout.find("Toggles (on/off):").expect("toggle header");
    let prompt_start = stdout
        .find("Prompt/Action commands:")
        .expect("prompt/action header");
    let zk_start = stdout.find("ZK Guardrail:").expect("ZK Guardrail header");
    let soroban_v2_start = stdout
        .find("Soroban v2 templates:")
        .expect("soroban v2 header");
    let utility_start = stdout.find("Utility commands:").expect("utility header");

    let advanced_setup_section = &stdout[advanced_setup_start..toggle_start];
    let toggle_section = &stdout[toggle_start..prompt_start];
    let prompt_section = &stdout[prompt_start..zk_start];
    let zk_section = &stdout[zk_start..soroban_v2_start];
    let soroban_v2_section = &stdout[soroban_v2_start..utility_start];

    assert!(advanced_setup_section.contains("intent_threshold: <f32>"));
    assert!(!advanced_setup_section.contains("txrep"));
    assert!(!stdout.contains("Core setup (value required):"));

    assert!(toggle_section.contains("txrep"));
    assert!(toggle_section.contains("x402"));
    assert!(toggle_section.contains("allowlist_enforce"));
    assert!(toggle_section.contains("contract_policy_enforce"));
    assert!(toggle_section.contains("debug"));
    assert!(!toggle_section.contains("intent_threshold: <f32>"));

    assert!(prompt_section.contains("set stellar intent from AI: \"...\""));
    assert!(prompt_section.contains("x402.request to=\"...\" amount=\"...\" asset_code=\"XLM\""));
    assert!(!prompt_section.contains("zk.demo approved"));

    assert!(zk_section.contains("zk.demo approved"));
    assert!(zk_section.contains("zk.demo requires_approval"));
    assert!(zk_section.contains("zk.demo blocked"));
    assert!(zk_section.contains("zk.verify action_plan=\"...\" proof=\"...\""));
    assert!(zk_section.contains("zk.stellar.verify approved|requires_approval|blocked|last"));
    assert!(zk_section.contains("zk.stellar.attest approved|requires_approval|blocked|last"));
    assert!(zk_section.contains("zk.stellar.consume approved|requires_approval|blocked|last"));
    assert!(zk_section.contains("zk status"));
    assert!(zk_section.contains("Attest submits only a testnet proof-verification call"));
    assert!(zk_section.contains("No ZK command grants permission"));

    assert!(soroban_v2_section.contains("template registry"));
    assert!(soroban_v2_section.contains("hello"));
    assert!(soroban_v2_section.contains("claim_rewards"));
    assert!(soroban_v2_section.contains("deposit"));
    assert!(soroban_v2_section.contains("swap"));
    assert!(soroban_v2_section.contains("REPL, .nc, and /api/stellar/intent-plan"));
}

#[test]
fn stellar_cli_help_uses_shared_product_vocabulary() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--help")
        .assert()
        .success()
        .stderr(contains(
            "Canonical stages: Plan -> Evaluate -> optional Prove -> Verify -> separate capability decision.",
        ))
        .stderr(contains(
            "Policy decisions: not_evaluated | approved | requires_approval | blocked.",
        ))
        .stderr(contains(
            "Approved is a policy decision, not execution or submit permission.",
        ));
}

#[test]
fn stellar_repl_zk_demo_scenarios_are_proof_only() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin(
            "zk.demo approved\n\nzk.demo requires_approval\n\nzk.demo blocked\n\nzk status\n\nexit\n\n",
        )
        .output()
        .expect("run bundled ZK demos");
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let (inspections, status) = stdout
        .split_once("ZK Guardrail status:")
        .expect("ZK status output");
    let mut demos = inspections.split("ZK Guardrail (local binding):").skip(1);
    let approved = demos.next().expect("approved demo output");
    let requires_approval = demos.next().expect("requires_approval demo output");
    let blocked = demos.next().expect("blocked demo output");
    assert!(demos.next().is_none());

    for (name, demo) in [
        ("approved", approved),
        ("requires_approval", requires_approval),
        ("blocked", blocked),
    ] {
        assert!(demo.contains(&format!("- source: bundled demo: {name}\n")));
        assert!(demo.contains(&format!("- decision: {name}\n")));
        assert!(demo.contains("- cryptographic_verification: required_on_stellar"));
        assert!(demo.contains("- private_policy_revealed: false"));
        assert!(demo.contains("- submit_allowed: false"));
        assert!(demo.contains("- execution_state: blocked"));
    }

    let next_step = "- next_step: verify_on_stellar_then_separate_approval";
    assert!(approved.contains(next_step));
    assert!(requires_approval.contains(next_step));
    assert!(!blocked.contains("- next_step:"), "{blocked}");
    assert!(blocked.contains("- exit_code: 3"));
    assert!(blocked.contains("- reason: allowlist"));
    assert!(approved.contains(
        "- operator_guidance: local policy approved; verify evidence before any separately authorized action"
    ));
    assert!(requires_approval.contains(
        "- operator_guidance: verification is evidence only; explicit action approval is still required"
    ));
    assert!(blocked.contains(
        "- operator_guidance: stop; this ActionPlan is not eligible for an execution capability"
    ));
    assert!(status.contains("- stellar_verification: not_run"));
    assert!(status.contains("- attestation_submitted: false"));
    assert!(status.contains("- underlying_action_submit_allowed: false"));
}

#[test]
fn stellar_repl_zk_verify_reads_local_artifacts_only() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("hackathons")
        .join("stellar-real-world-zk")
        .join("fixtures");
    let action_plan = fixtures.join("typed_action_plan.json");
    let proof = fixtures.join("groth16_approved.json");

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin(format!(
        "zk.verify action_plan=\"{}\" proof=\"{}\"\n\nexit\n\n",
        action_plan.to_string_lossy(),
        proof.to_string_lossy()
    ))
    .assert()
    .success()
    .stdout(contains("ZK Guardrail (local binding):"))
    .stdout(contains("- binding: binding_validated"))
    .stdout(contains("- decision: approved"))
    .stdout(contains("- submit_allowed: false"));
}

#[test]
fn stellar_remote_repl_blocks_zk_verify_file_access() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.env("NC_STELLAR_REMOTE_REPL", "1")
        .write_stdin("zk.verify action_plan=\"private.json\" proof=\"proof.json\"\n\nexit\n\n")
        .assert()
        .success()
        .stderr(contains(
            "zk.verify file access is disabled in remote REPL; use a bundled zk.demo scenario",
        ))
        .stdout(contains("ZK Guardrail (local binding):").not());
}

#[test]
fn stellar_repl_zk_stellar_verify_is_read_only_and_binding_checked() {
    let (_tmp_dir, fake_cli, log_path) = create_fake_zk_stellar_cli();
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow")
        .env("NC_ZK_GUARDRAIL_CONTRACT", "CTESTZKGUARDRAIL")
        .write_stdin(format!(
            "stellar_cli: \"{}\"\n\nwallet: demo-source\n\nzk.stellar.verify approved\n\nzk status\n\nexit\n\n",
            fake_cli.to_string_lossy()
        ))
        .assert()
        .success()
        .stdout(contains("ZK Guardrail on Stellar:"))
        .stdout(contains("- mode: read_only_verification"))
        .stdout(contains(
            "- cryptographic_verification: verified_on_stellar",
        ))
        .stdout(contains("- nullifier_consumed: false"))
        .stdout(contains("- verification_transaction_submitted: false"))
        .stdout(contains("ZK Guardrail status:"))
        .stdout(contains("- stellar_verification: verified_on_stellar"))
        .stdout(contains("- attestation_submitted: false"))
        .stdout(contains("- transaction_hash: unavailable"))
        .stdout(contains("- underlying_action_submit_allowed: false"));

    let args = fs::read_to_string(log_path).expect("read fake Stellar CLI args");
    assert!(args.contains("--send no"));
    assert!(args.contains("--instruction-leeway 10000000"));
    assert!(args.contains("-- verify --seal"));
    assert!(!args.contains("verify_and_consume"));
}

#[test]
fn stellar_repl_zk_stellar_attest_submits_testnet_verification_with_explorer_link() {
    let (_tmp_dir, fake_cli, log_path) = create_fake_zk_stellar_cli();
    let (horizon_url, submitted_hash) = spawn_zk_horizon_server();
    let explorer_url = format!("https://stellar.expert/explorer/testnet/tx/{submitted_hash}");
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--flow")
        .env("NC_ZK_GUARDRAIL_CONTRACT", "CTESTZKGUARDRAIL")
        .env("NC_STELLAR_HORIZON_URL", horizon_url)
        .write_stdin(format!(
            "stellar_cli: \"{}\"\n\nwallet: demo-source\n\nzk.stellar.attest approved\n\nzk status\n\nexit\n\n",
            fake_cli.to_string_lossy()
        ))
        .assert()
        .success()
        .stdout(contains("- mode: submitted_testnet_attestation"))
        .stdout(contains(
            "- cryptographic_verification: verified_on_stellar",
        ))
        .stdout(contains("- nullifier_consumed: false"))
        .stdout(contains("- verification_transaction_submitted: true"))
        .stdout(contains(format!("- transaction_hash: {submitted_hash}")))
        .stdout(contains(format!("- stellar_expert_url: {explorer_url}")))
        .stdout(contains("ZK Guardrail status:"))
        .stdout(contains("- stellar_verification: verified_on_stellar"))
        .stdout(contains("- attestation_submitted: true"))
        .stdout(contains(format!("- transaction_hash: {submitted_hash}")))
        .stdout(contains("- underlying_action_submit_allowed: false"));

    let args = fs::read_to_string(log_path).expect("read fake Stellar CLI args");
    assert!(args.contains("--send yes"));
    assert!(args.contains("-- verify --seal"));
    assert!(!args.contains("verify_and_consume"));
}

#[test]
fn stellar_repl_zk_stellar_attest_requires_flow_mode() {
    let (_tmp_dir, fake_cli, log_path) = create_fake_zk_stellar_cli();
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow")
        .env("NC_ZK_GUARDRAIL_CONTRACT", "CTESTZKGUARDRAIL")
        .write_stdin(format!(
            "stellar_cli: \"{}\"\n\nwallet: demo-source\n\nzk.stellar.attest approved\n\nexit\n\n",
            fake_cli.to_string_lossy()
        ))
        .assert()
        .success()
        .stderr(contains("zk.stellar.attest requires flow mode"));

    let args = fs::read_to_string(log_path).unwrap_or_default();
    assert!(!args.contains("--send yes"));
}

#[test]
fn stellar_repl_zk_stellar_attest_rejects_non_testnet_network() {
    let (_tmp_dir, fake_cli, log_path) = create_fake_zk_stellar_cli();
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--flow")
        .env("NC_ZK_GUARDRAIL_CONTRACT", "CTESTZKGUARDRAIL")
        .write_stdin(format!(
            "stellar_cli: \"{}\"\n\nnetwork: public\n\nwallet: demo-source\n\nzk.stellar.attest approved\n\nexit\n\n",
            fake_cli.to_string_lossy()
        ))
        .assert()
        .success()
        .stderr(contains("zk.stellar.attest is testnet-only"));

    let args = fs::read_to_string(log_path).unwrap_or_default();
    assert!(!args.contains("--send yes"));
}

#[test]
fn stellar_repl_zk_stellar_verify_rejects_contract_binding_mismatch() {
    let (_tmp_dir, fake_cli, _log_path) = create_fake_zk_stellar_cli_with_action_plan_hash(
        "0000000000000000000000000000000000000000000000000000000000000000",
    );
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow")
        .env("NC_ZK_GUARDRAIL_CONTRACT", "CTESTZKGUARDRAIL")
        .write_stdin(format!(
            "stellar_cli: \"{}\"\n\nwallet: demo-source\n\nzk.stellar.verify approved\n\nexit\n\n",
            fake_cli.to_string_lossy()
        ))
        .assert()
        .success()
        .stderr(contains(
            "Stellar ZK result does not match the locally bound ActionPlan and journal (exit 4)",
        ))
        .stdout(contains("cryptographic_verification: verified_on_stellar").not());
}

#[test]
fn stellar_repl_zk_stellar_consume_requires_local_flow() {
    #[allow(deprecated)]
    let mut no_flow = Command::cargo_bin("neurochain-stellar").expect("bin build");
    no_flow
        .arg("--no-flow")
        .write_stdin("zk.stellar.consume approved\n\nexit\n\n")
        .assert()
        .success()
        .stderr(contains("zk.stellar.consume requires flow mode"));

    #[allow(deprecated)]
    let mut remote = Command::cargo_bin("neurochain-stellar").expect("bin build");
    remote
        .env("NC_STELLAR_REMOTE_REPL", "1")
        .write_stdin("zk.stellar.consume approved\n\nexit\n\n")
        .assert()
        .success()
        .stderr(contains("zk.stellar.consume is disabled in remote REPL"));
}

#[test]
fn stellar_repl_zk_stellar_consume_persists_only_the_nullifier() {
    let (_tmp_dir, fake_cli, log_path) = create_fake_zk_stellar_cli();
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--flow")
        .arg("--yes")
        .env("NC_ZK_GUARDRAIL_CONTRACT", "CTESTZKGUARDRAIL")
        .write_stdin(format!(
            "stellar_cli: \"{}\"\n\nwallet: demo-owner\n\nzk.stellar.consume approved\n\nexit\n\n",
            fake_cli.to_string_lossy()
        ))
        .assert()
        .success()
        .stdout(contains("- mode: stateful_consume"))
        .stdout(contains("- nullifier_consumed: true"))
        .stdout(contains("- verification_transaction_submitted: true"))
        .stdout(contains("- underlying_action_submit_allowed: false"));

    let args = fs::read_to_string(log_path).expect("read fake Stellar CLI args");
    assert!(args.contains("--send yes"));
    assert!(args.contains("-- verify_and_consume --seal"));
    assert!(args.contains("--send no -- is_consumed --audit_nullifier"));
}

#[test]
fn stellar_repl_x402_request_finalize_and_replay_block_work() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .arg("--no-flow")
        .write_stdin(
            "x402\n\nx402.request to=\"GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\" amount=\"1\" asset_code=\"XLM\"\n\nx402.finalize challenge_id=\"last\"\n\nx402.finalize challenge_id=\"last\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl x402 lite flow");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("x402 mode: enabled"));
    assert!(combined.contains("x402 challenge created: x402c0001"));
    assert!(combined.contains("x402 finalize: challenge `x402c0001`"));
    assert!(combined.contains("\"kind\": \"stellar_payment\""));
    assert!(combined.contains("x402 finalize blocked: challenge `x402c0001` already finalized"));
}

#[test]
fn stellar_repl_policy_settings_can_enforce_without_env() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    let policy_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("contracts")
        .join("CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ")
        .join("policy.json");
    if !policy_path.exists() {
        eprintln!("skipping test; missing policy: {}", policy_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin(format!(
            "contract_policy: {}\n\ncontract_policy_enforce\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.00\n\nset stellar intent from AI: \"Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello\"\n\nexit\n\n",
            policy_path.to_string_lossy()
        ))
        .output()
        .expect("run repl policy settings without env");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("Contract policy file:"));
    assert!(combined.contains("Contract policy enforce: enabled"));
    assert!(combined.contains("Contract policy violations (enforced):"));
    assert!(combined.contains("repl step returned code 4"));
}

#[test]
fn stellar_repl_soroban_deep_template_expands_high_level_prompt() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    let policy_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("contracts")
        .join("CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ")
        .join("policy.json");
    if !policy_path.exists() {
        eprintln!("skipping test; missing policy: {}", policy_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .arg("--no-flow")
        .write_stdin(format!(
            "contract_policy: {}\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.00\n\nset stellar intent from AI: \"Please say hello to World\"\n\nexit\n\n",
            policy_path.to_string_lossy()
        ))
        .output()
        .expect("run repl soroban deep template");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("\"kind\": \"soroban_contract_invoke\""));
    assert!(combined.contains("\"function\": \"hello\""));
    assert!(combined.contains("\"to\": \"World\""));
    assert!(combined.contains("soroban_deep_template: template=hello"));
    assert!(!combined.contains("Unknown intent has no action mapping"));
}

#[test]
fn stellar_repl_set_var_from_ai_does_not_trigger_intent_flow() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin(
            "AI: \"models/intent_stellar/model.onnx\"\n\nset mood from AI: \"Send 5 XLM to GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl set var from ai");
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.contains("Variable mood set from AI:"));
    assert!(!stdout.contains("\"schema_version\""));
    assert!(!stderr.contains("=== Preview ==="));
}

#[test]
fn stellar_repl_set_var_from_ai_fails_fast_without_raw_fallback() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin(
            "AI: \"models/does_not_exist/model.onnx\"\n\nset mood from AI: \"This is wonderful!\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl set var from ai failfast");
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("set_from_ai_failed mood:"));
    assert!(!stdout.contains("Variable mood set from AI:"));
    assert!(!stdout.contains("raw prompt fallback"));
}

#[test]
fn stellar_repl_macro_from_ai_is_rejected_with_guidance() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin("macro from AI: \"Transfer 5 XLM to G...\"\n\nexit\n\n")
        .output()
        .expect("run repl macro from ai");
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(
        "macro from AI is not supported in neurochain-stellar; use set stellar intent from AI"
    ));
    assert!(!stdout.contains("\"schema_version\""));
    assert!(!stderr.contains("=== Preview ==="));
}

#[test]
fn stellar_repl_defaults_to_plan_only_without_flag() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.env_remove("NC_ALLOWLIST_ENFORCE")
        .env_remove("NC_CONTRACT_POLICY_ENFORCE")
        .env_remove("NC_ASSET_ALLOWLIST")
        .env_remove("NC_SOROBAN_ALLOWLIST")
        .write_stdin("stellar.payment to=\"GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\" amount=\"1\" asset_code=\"XLM\"\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("Flow mode: disabled (default plan-only)"))
        .stderr(contains("=== Preview ===").not())
        .stderr(contains("Confirm submit? [y/N]").not());
}

#[test]
fn stellar_repl_no_flow_flag_disables_preview() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow")
        .write_stdin("stellar.payment to=\"GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\" amount=\"1\" asset_code=\"XLM\"\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("Flow mode: disabled"))
        .stdout(contains("=== Preview ===").not());
}

#[test]
fn stellar_repl_flow_requires_explicit_flag() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--flow")
        .env_remove("NC_ALLOWLIST_ENFORCE")
        .env_remove("NC_CONTRACT_POLICY_ENFORCE")
        .env_remove("NC_ASSET_ALLOWLIST")
        .env_remove("NC_SOROBAN_ALLOWLIST")
        .write_stdin("stellar.payment to=\"GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\" amount=\"1\" asset_code=\"XLM\"\n\nn\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("Flow mode: enabled (explicit --flow)"))
        .stderr(contains("=== Preview ==="))
        .stderr(contains("Confirm submit? [y/N]"))
        .stderr(contains("Submit aborted by user."));
}

#[test]
fn stellar_repl_starts_without_wallet_even_when_env_source_is_set() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.env("NC_SOROBAN_SOURCE", "nc-testnet")
        .write_stdin("exit\n\n")
        .assert()
        .success()
        .stdout(contains("Current wallet/source: (not set)"));
}

#[test]
fn stellar_repl_defaults_asset_allowlist_to_xlm() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.env_remove("NC_ASSET_ALLOWLIST")
        .write_stdin("exit\n\n")
        .assert()
        .success()
        .stdout(contains("Current asset_allowlist: XLM"));
}

#[test]
fn stellar_repl_help_dsl_shows_language_help() {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.write_stdin("help dsl\n\nexit\n\n")
        .assert()
        .success()
        .stdout(contains("NeuroChain language"))
        .stdout(contains("Basic syntax:"))
        .stdout(contains("AI: \"path/to/model.onnx\""))
        .stdout(contains("Exiting"));
}

#[test]
fn stellar_repl_intent_safety_block_reports_step_code_5() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .arg("--flow")
        .write_stdin(
            "AI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.99\n\nset stellar intent from AI: \"Tell me a joke about stars\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl low-confidence guard");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("Intent safety guard blocked flow"));
    assert!(combined.contains("repl step returned code 5"));
}

#[test]
fn stellar_repl_plan_only_rejects_negative_payment_amount() {
    let model_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models/intent_stellar/model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }
    let recipient = "GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P";
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin!("neurochain-stellar"));
    cmd.args(["--repl", "--no-flow", "--intent-model"])
        .arg(&model_path)
        .args(["--intent-threshold", "0.55"])
        .write_stdin(format!("Transfer -5 XLM to {recipient}\n\nexit\n\n"))
        .assert()
        .success()
        .stdout(contains("\"kind\": \"unknown\""))
        .stdout(contains(
            "slot_type_error: TransferXLM amount cannot be negative",
        ))
        .stdout(contains("\"kind\": \"stellar_payment\"").not())
        .stderr(contains("=== Preview ===").not());
}

#[test]
fn stellar_repl_debug_emits_intent_trace_lines() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow");
    let output = cmd
        .write_stdin(
            "debug\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.20\n\nset stellar intent from AI: \"Transfer 5 XLM to GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl debug trace");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("Intent debug trace: enabled"));
    assert!(combined.contains("[intent-debug]"));
    assert!(combined.contains("\"kind\": \"stellar_payment\""));
}

#[test]
fn stellar_repl_allowlist_enforced_reports_step_code_3() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin(
            "asset_allowlist: USDC:GISSUER\n\nallowlist_enforce\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.20\n\nset stellar intent from AI: \"Send 5 XLM to GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl allowlist enforce");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("Allowlist violations (enforced):"));
    assert!(combined.contains("repl step returned code 3"));
}

#[test]
fn stellar_repl_empty_contract_allowlist_enforced_reports_step_code_3() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    cmd.arg("--no-flow");
    let output = cmd
        .env_remove("NC_ASSET_ALLOWLIST")
        .env_remove("NC_SOROBAN_ALLOWLIST")
        .write_stdin(
            "allowlist_enforce\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.00\n\nset stellar intent from AI: \"Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl empty contract allowlist enforce");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("allowlist_unconfigured: contract"));
    assert!(combined.contains("repl step returned code 3"));
}

#[test]
fn stellar_repl_policy_enforced_reports_step_code_4() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    let policy_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("contracts")
        .join("CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ")
        .join("policy.json");
    if !policy_path.exists() {
        eprintln!("skipping test; missing policy: {}", policy_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .env("NC_CONTRACT_POLICY", policy_path.to_string_lossy().to_string())
        .env("NC_CONTRACT_POLICY_ENFORCE", "1")
        .write_stdin(
            "AI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.00\n\nset stellar intent from AI: \"Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello\"\n\nexit\n\n",
        )
        .output()
        .expect("run repl policy enforce");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("Contract policy violations (enforced):"));
    assert!(combined.contains("repl step returned code 4"));
}

#[test]
fn stellar_repl_policy_load_failure_reports_step_code_4() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    let missing_policy = std::env::temp_dir().join("neurochain_missing_policy_repl.json");
    let _ = fs::remove_file(&missing_policy);

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .write_stdin(format!(
            "contract_policy: {}\n\ncontract_policy_enforce\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.00\n\nset stellar intent from AI: \"Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello\"\n\nexit\n\n",
            missing_policy.to_string_lossy()
        ))
        .output()
        .expect("run repl missing policy enforce");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("policy_load_failed"));
    assert!(combined.contains("repl step returned code 4"));
}

#[test]
fn stellar_repl_policy_typed_slot_error_reports_step_code_5() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    let policy_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("contracts")
        .join("CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ")
        .join("policy.json");
    if !policy_path.exists() {
        eprintln!("skipping test; missing policy: {}", policy_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .arg("--flow")
        .write_stdin(format!(
            "contract_policy: {}\n\nAI: \"models/intent_stellar/model.onnx\"\n\nintent_threshold: 0.00\n\nset stellar intent from AI: \"Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello args={{\"to\":\"Hello World\"}}\"\n\nexit\n\n",
            policy_path.to_string_lossy()
        ))
        .output()
        .expect("run repl policy typed-slot type error");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("slot_type_error"));
    assert!(combined.contains("repl step returned code 5"));
}

#[test]
fn stellar_repl_typed_slot_error_reports_step_code_5() {
    let model_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("models")
        .join("intent_stellar")
        .join("model.onnx");
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("neurochain-stellar").expect("bin build");
    let output = cmd
        .arg("--flow")
        .write_stdin(
            r#"AI: "models/intent_stellar/model.onnx"

intent_threshold: 0.00

Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello args={"to":"World"} arg_types={"to":"address"}

exit

"#,
        )
        .output()
        .expect("run repl typed-slot type error");
    assert!(output.status.success());

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("slot_type_error"));
    assert!(combined.contains("repl step returned code 5"));
}
