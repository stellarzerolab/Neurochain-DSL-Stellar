use std::{
    fs,
    io::ErrorKind,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
struct AnalyzeResp {
    ok: bool,
    output: String,
    logs: Vec<String>,
}

struct Server {
    child: Child,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn find_free_port() -> u16 {
    // Bind to port 0 to let the OS pick a free port, then release it.
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
    let port = listener.local_addr().expect("local_addr").port();
    drop(listener);
    port
}

fn wait_for_listen(addr: SocketAddr, timeout: Duration) {
    let start = Instant::now();
    loop {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            return;
        }
        if start.elapsed() > timeout {
            panic!("server did not start listening on {addr} within {timeout:?}");
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn http_post_json(addr: SocketAddr, path: &str, json_body: &str) -> (u16, String) {
    http_post_json_with_headers(addr, path, json_body, &[])
}

fn http_post_json_with_headers(
    addr: SocketAddr,
    path: &str,
    json_body: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let (status, _response_headers, body) =
        http_post_json_with_response_headers(addr, path, json_body, headers);
    (status, body)
}

fn http_post_json_with_response_headers(
    addr: SocketAddr,
    path: &str,
    json_body: &str,
    headers: &[(&str, &str)],
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .expect("set_read_timeout");

    let extra_headers = headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}\r\n"))
        .collect::<String>();

    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n{extra}Connection: close\r\nContent-Length: {len}\r\n\r\n{body}",
        host = addr,
        len = json_body.len(),
        body = json_body,
        extra = extra_headers
    );

    stream.write_all(req.as_bytes()).expect("write request");

    // Read headers first, then read exactly Content-Length bytes (do not rely on EOF).
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 1024];
    let start = Instant::now();
    let header_end = loop {
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if start.elapsed() > Duration::from_secs(30) {
                    panic!("timeout waiting for response headers from {addr}");
                }
                continue;
            }
            Err(e) => panic!("read response: {e}"),
        };
        if n == 0 {
            panic!("unexpected EOF while reading headers");
        }
        buf.extend_from_slice(&chunk[..n]);

        if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
            break (pos, 4usize);
        }
        if let Some(pos) = find_subsequence(&buf, b"\n\n") {
            break (pos, 2usize);
        }
        if buf.len() > 64 * 1024 {
            panic!("headers too large");
        }
    };

    let (header_pos, header_len) = header_end;
    let split_at = header_pos + header_len;
    let (head_bytes, body_bytes) = buf.split_at(split_at);
    let head_str = String::from_utf8_lossy(head_bytes);

    // Split headers/body
    let status_line = head_str.lines().next().unwrap_or_default();
    let mut parts = status_line.split_whitespace();
    let _http = parts.next().unwrap_or_default();
    let code = parts
        .next()
        .unwrap_or_default()
        .parse::<u16>()
        .expect("status code");

    let content_len = head_str
        .lines()
        .find_map(|line| {
            let lower = line.to_ascii_lowercase();
            lower
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);

    let mut body: Vec<u8> = body_bytes.to_vec();
    if content_len == 0 {
        // Fallback: read until EOF (Connection: close).
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => body.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if start.elapsed() > Duration::from_secs(30) {
                        panic!("timeout waiting for response body from {addr}");
                    }
                    continue;
                }
                Err(e) => panic!("read body: {e}"),
            };
        }
    } else {
        while body.len() < content_len {
            let n = match stream.read(&mut chunk) {
                Ok(n) => n,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if start.elapsed() > Duration::from_secs(30) {
                        panic!("timeout waiting for response body from {addr}");
                    }
                    continue;
                }
                Err(e) => panic!("read body: {e}"),
            };
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(content_len);
    }

    let body_str = String::from_utf8_lossy(&body).to_string();
    (code, head_str.to_string(), body_str)
}

fn models_dir() -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("models");
    path
}

fn macro_model_path() -> PathBuf {
    let base = std::env::var("NC_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| models_dir());

    base.join("intent_macro").join("model.onnx")
}

fn intent_stellar_model_path() -> PathBuf {
    let base = std::env::var("NC_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| models_dir());

    base.join("intent_stellar").join("model.onnx")
}

fn spawn_server(port: u16, extra_env: &[(&str, &str)]) -> Server {
    let mut command = Command::new(assert_cmd::cargo::cargo_bin!("neurochain-server"));
    command
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("NC_MODELS_DIR", models_dir())
        .env("NC_ENV", "development")
        .env("NC_X402_STELLAR_VERIFIER", "mock")
        .env_remove("NC_X402_FACILITATOR_API_KEY")
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    for (key, value) in extra_env {
        command.env(key, value);
    }

    let child = command.spawn().expect("spawn neurochain-server");
    Server { child }
}

fn payment_challenge_id(resp_body: &str) -> String {
    let resp: serde_json::Value = serde_json::from_str(resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "payment_required", "not_evaluated", "not_run");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["error"], "payment_required");
    assert_eq!(resp["payment"]["state"], "payment_required");
    assert_eq!(resp["decision"]["status"], "not_evaluated");
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["guardrails"]["state"], "not_run");
    assert!(
        resp["audit_id"]
            .as_str()
            .unwrap_or_default()
            .starts_with("x402-stellar-x402s"),
        "expected x402 audit_id"
    );
    resp["challenge_id"]
        .as_str()
        .expect("challenge_id")
        .to_string()
}

fn assert_x402_response_contract(
    resp: &Value,
    payment_state: &str,
    decision_status: &str,
    guardrail_state: &str,
) {
    assert!(resp["ok"].is_boolean(), "ok must be boolean: {resp}");
    assert!(
        resp["audit_id"]
            .as_str()
            .unwrap_or_default()
            .starts_with("x402-stellar-"),
        "audit_id must use x402-stellar prefix: {resp}"
    );
    assert_eq!(resp["payment"]["protocol"], "x402");
    assert_eq!(resp["payment"]["state"], payment_state);
    assert!(
        resp["payment"]["amount"].is_string(),
        "payment.amount must be string: {resp}"
    );
    assert!(
        resp["payment"]["asset"].is_string(),
        "payment.asset must be string: {resp}"
    );
    assert!(
        resp["payment"]["network"].is_string(),
        "payment.network must be string: {resp}"
    );
    assert!(
        resp["payment"]["receiver"].is_string(),
        "payment.receiver must be string: {resp}"
    );
    assert_eq!(resp["decision"]["status"], decision_status);
    assert!(
        resp["decision"]["approved"].is_boolean(),
        "decision.approved must be boolean: {resp}"
    );
    assert!(
        resp["decision"]["blocked"].is_boolean(),
        "decision.blocked must be boolean: {resp}"
    );
    assert!(
        resp["decision"]["requires_approval"].is_boolean(),
        "decision.requires_approval must be boolean: {resp}"
    );
    assert_eq!(resp["guardrails"]["state"], guardrail_state);
    assert!(resp["logs"].is_array(), "logs must be array: {resp}");
}

fn assert_stellar_intent_plan_decision(resp: &Value, status: &str, reason: Option<&str>) {
    assert_eq!(resp["decision"]["status"], status);
    assert!(
        resp["decision"]["approved"].is_boolean(),
        "decision.approved must be boolean: {resp}"
    );
    assert!(
        resp["decision"]["blocked"].is_boolean(),
        "decision.blocked must be boolean: {resp}"
    );
    assert!(
        resp["decision"]["requires_approval"].is_boolean(),
        "decision.requires_approval must be boolean: {resp}"
    );
    match reason {
        Some(expected) => assert_eq!(resp["decision"]["reason"], expected),
        None => assert!(resp["decision"]["reason"].is_null()),
    }
    assert_eq!(resp["underlying_action_submit_allowed"], false);
}

fn assert_schema_required_contains(schema_node: &Value, required_fields: &[&str]) {
    let required = schema_node["required"]
        .as_array()
        .expect("schema required array");
    for field in required_fields {
        assert!(
            required.iter().any(|entry| entry.as_str() == Some(field)),
            "schema missing required field {field}: {schema_node}"
        );
    }
}

fn zk_fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("hackathons")
        .join("stellar-real-world-zk")
        .join("fixtures")
        .join(name);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", path.display()))
}

#[test]
fn api_zk_attestation_view_binds_public_artifact_and_fails_closed_on_tamper() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let _server = spawn_server(port, &[]);
    wait_for_listen(addr, Duration::from_secs(30));

    let action_plan = zk_fixture("typed_action_plan.json");
    let proof = zk_fixture("groth16_approved.json");
    let body = json!({
        "action_plan": action_plan,
        "proof": proof,
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/zk-attestation/view", &body);
    assert_eq!(status, 200, "{resp_body}");
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(
        resp["zk_attestation"]["verification_state"],
        "binding_validated"
    );
    assert_eq!(resp["zk_attestation"]["cryptographically_verified"], false);
    assert_eq!(
        resp["zk_attestation"]["stellar_verification_required"],
        true
    );
    assert_eq!(
        resp["zk_attestation"]["attested_decision"]["status"],
        "approved"
    );
    assert_eq!(resp["zk_attestation"]["attested_decision"]["exit_code"], 0);
    assert_eq!(resp["execution"]["state"], "blocked");
    assert_eq!(resp["execution"]["submit_allowed"], false);
    assert_eq!(resp["execution"]["reason"], "stellar_verification_required");
    assert!(
        resp.get("seal_hex").is_none(),
        "proof seal must not be echoed"
    );

    let requires_approval_body = json!({
        "action_plan": zk_fixture("typed_action_plan.json"),
        "proof": zk_fixture("groth16_requires_approval.json"),
    })
    .to_string();
    let (status, resp_body) = http_post_json(
        addr,
        "/api/stellar/zk-attestation/view",
        &requires_approval_body,
    );
    assert_eq!(status, 200, "{resp_body}");
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(
        resp["zk_attestation"]["attested_decision"]["status"],
        "requires_approval"
    );
    assert_eq!(
        resp["zk_attestation"]["attested_decision"]["reason"],
        "approval_threshold"
    );
    assert_eq!(
        resp["zk_attestation"]["attested_decision"]["requires_approval"],
        true
    );
    assert_eq!(resp["execution"]["submit_allowed"], false);

    let allowlist_block_body = json!({
        "action_plan": zk_fixture("typed_action_plan.json"),
        "proof": zk_fixture("groth16_blocked_exit_3.json"),
    })
    .to_string();
    let (status, resp_body) = http_post_json(
        addr,
        "/api/stellar/zk-attestation/view",
        &allowlist_block_body,
    );
    assert_eq!(status, 200, "{resp_body}");
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(
        resp["zk_attestation"]["attested_decision"]["status"],
        "blocked"
    );
    assert_eq!(resp["zk_attestation"]["attested_decision"]["exit_code"], 3);
    assert_eq!(
        resp["zk_attestation"]["attested_decision"]["reason"],
        "allowlist"
    );
    assert_eq!(resp["execution"]["submit_allowed"], false);

    let mut tampered_plan = zk_fixture("typed_action_plan.json");
    tampered_plan["args"][0]["value"] = Value::String("500000001".to_string());
    let tampered_body = json!({
        "action_plan": tampered_plan,
        "proof": zk_fixture("groth16_approved.json"),
    })
    .to_string();
    let (status, resp_body) =
        http_post_json(addr, "/api/stellar/zk-attestation/view", &tampered_body);
    assert_eq!(status, 422, "{resp_body}");
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["error"], "action_plan_hash_mismatch");
    assert_eq!(resp["execution"]["state"], "blocked");
    assert_eq!(resp["execution"]["submit_allowed"], false);
    assert!(resp.get("zk_attestation").is_none());
}

#[test]
fn api_zk_attestation_view_uses_existing_api_key_boundary() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let _server = spawn_server(port, &[("NC_API_KEY", "zk-view-test-key")]);
    wait_for_listen(addr, Duration::from_secs(30));

    let body = json!({
        "action_plan": zk_fixture("typed_action_plan.json"),
        "proof": zk_fixture("groth16_approved.json"),
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/zk-attestation/view", &body);
    assert_eq!(status, 401, "{resp_body}");
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["error"], "unauthorized");
    assert_eq!(resp["execution"]["submit_allowed"], false);

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/stellar/zk-attestation/view",
        &body,
        &[("X-API-Key", "zk-view-test-key")],
    );
    assert_eq!(status, 200, "{resp_body}");
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["execution"]["submit_allowed"], false);
}

fn assert_json_schema_subset(schema: &Value, value: &Value, label: &str) {
    let mut errors = Vec::new();
    validate_json_schema_subset(schema, value, "$", &mut errors);
    assert!(
        errors.is_empty(),
        "{label} does not match examples/x402_response_contract/schema.json:\n{}",
        errors.join("\n")
    );
}

fn validate_json_schema_subset(
    schema: &Value,
    value: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    if let Some(expected) = schema.get("const") {
        if value != expected {
            errors.push(format!("{path}: expected const {expected}, got {value}"));
        }
    }

    if let Some(enum_values) = schema.get("enum").and_then(Value::as_array) {
        if !enum_values.iter().any(|candidate| candidate == value) {
            errors.push(format!("{path}: {value} is not in enum {enum_values:?}"));
        }
    }

    if let Some(type_schema) = schema.get("type") {
        let type_matches = match type_schema {
            Value::String(type_name) => json_schema_type_matches(type_name, value),
            Value::Array(type_names) => type_names.iter().any(|type_name| {
                type_name
                    .as_str()
                    .is_some_and(|type_name| json_schema_type_matches(type_name, value))
            }),
            _ => {
                errors.push(format!(
                    "{path}: unsupported schema type field {type_schema}"
                ));
                true
            }
        };

        if !type_matches {
            errors.push(format!(
                "{path}: expected type {type_schema}, got {}",
                json_value_type(value)
            ));
            return;
        }
    }

    if let (Some(pattern), Some(text)) = (
        schema.get("pattern").and_then(Value::as_str),
        value.as_str(),
    ) {
        if let Some(prefix) = pattern.strip_prefix('^') {
            if !text.starts_with(prefix) {
                errors.push(format!(
                    "{path}: string {text:?} does not start with {prefix:?}"
                ));
            }
        }
    }

    if let (Some(required), Some(object)) = (
        schema.get("required").and_then(Value::as_array),
        value.as_object(),
    ) {
        for field in required {
            let Some(field) = field.as_str() else {
                errors.push(format!("{path}: required entry is not a string: {field}"));
                continue;
            };
            if !object.contains_key(field) {
                errors.push(format!("{path}: missing required field {field}"));
            }
        }
    }

    if let (Some(properties), Some(object)) = (
        schema.get("properties").and_then(Value::as_object),
        value.as_object(),
    ) {
        for (field, field_schema) in properties {
            if let Some(field_value) = object.get(field) {
                validate_json_schema_subset(
                    field_schema,
                    field_value,
                    &format!("{path}.{field}"),
                    errors,
                );
            }
        }
    }

    if let (Some(item_schema), Some(items)) = (schema.get("items"), value.as_array()) {
        for (index, item) in items.iter().enumerate() {
            validate_json_schema_subset(item_schema, item, &format!("{path}[{index}]"), errors);
        }
    }
}

fn json_schema_type_matches(type_name: &str, value: &Value) -> bool {
    match type_name {
        "array" => value.is_array(),
        "boolean" => value.is_boolean(),
        "integer" => value
            .as_number()
            .is_some_and(|number| number.is_i64() || number.is_u64()),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "object" => value.is_object(),
        "string" => value.is_string(),
        _ => false,
    }
}

fn json_value_type(value: &Value) -> &'static str {
    match value {
        Value::Array(_) => "array",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::Object(_) => "object",
        Value::String(_) => "string",
    }
}

fn assert_x402_finalized_block_contract(resp: &Value, exit_code: i64, reason: &str) {
    assert_x402_response_contract(resp, "finalized", "blocked", "blocked");
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], exit_code);
    assert_eq!(resp["decision"]["approved"], false);
    assert_eq!(resp["decision"]["blocked"], true);
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["decision"]["reason"], reason);
    assert_eq!(resp["guardrails"]["exit_code"], exit_code);
    assert_eq!(resp["guardrails"]["reason"], reason);
}

fn x402_paid_response(addr: SocketAddr, body: &str) -> (String, Value) {
    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", body);
    assert_eq!(status, 402);
    let challenge_id = payment_challenge_id(&resp_body);
    let signature = format!("paid:{challenge_id}");

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    (challenge_id, resp)
}

fn read_jsonl(path: &PathBuf) -> Vec<Value> {
    fs::read_to_string(path)
        .expect("read audit jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("audit json row"))
        .collect()
}

#[test]
fn x402_response_contract_fixtures_are_valid() {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("x402_response_contract");

    let readme_path = base.join("README.md");
    assert!(
        readme_path.is_file(),
        "response contract README missing: {}",
        readme_path.display()
    );
    let readme = fs::read_to_string(&readme_path).unwrap_or_else(|err| {
        panic!(
            "read response contract README {}: {err}",
            readme_path.display()
        );
    });
    for expected in [
        "types.ts",
        "client_adapter.ts",
        "viewer.html",
        "viewer.js",
        "Client Flow",
        "Client Adapter",
        "Static And Live Viewer",
        "Live x402 API",
        "PAYMENT-SIGNATURE",
        "payment.state = \"finalized\"",
        "mock_header_store",
        "`3` = allowlist block",
        "`4` = contract policy block",
        "`5` = intent safety",
        "blocked_allowlist",
        "blocked_contract_policy",
        "blocked_intent_safety",
    ] {
        assert!(
            readme.contains(expected),
            "response contract README missing {expected:?}"
        );
    }

    let types_path = base.join("types.ts");
    let types = fs::read_to_string(&types_path).unwrap_or_else(|err| {
        panic!("read TypeScript contract {}: {err}", types_path.display());
    });
    for expected in [
        "export type X402PaymentState",
        "export type X402DecisionStatus",
        "export type X402GuardrailState",
        "export type X402GuardrailExitCode",
        "export interface X402IntentPlanResponse",
        "export interface X402ActionPlan",
        "\"payment_required\"",
        "\"finalized\"",
        "\"replay_blocked\"",
        "\"expired\"",
        "\"invalid\"",
        "\"not_evaluated\"",
        "\"allowlist\"",
        "\"contract_policy\"",
        "\"intent_safety\"",
        "\"invalid_payment\"",
        "PAYMENT-SIGNATURE",
    ] {
        assert!(
            types.contains(expected),
            "TypeScript contract missing {expected:?}"
        );
    }

    let adapter_path = base.join("client_adapter.ts");
    let adapter = fs::read_to_string(&adapter_path).unwrap_or_else(|err| {
        panic!("read client adapter {}: {err}", adapter_path.display());
    });
    for expected in [
        "export type X402UiState",
        "export interface X402UiModel",
        "export function toX402UiModel",
        "payment_required",
        "approved",
        "requires_approval",
        "blocked_allowlist",
        "blocked_contract_policy",
        "blocked_intent_safety",
        "blocked_unknown",
        "replay_blocked",
        "expired",
        "invalid_payment",
        "case 3:",
        "case 4:",
        "case 5:",
        "canRetryWithPayment: true",
        "requiresFreshChallenge: true",
        "canRenderPlan: Boolean(response.plan)",
    ] {
        assert!(
            adapter.contains(expected),
            "client adapter missing {expected:?}"
        );
    }

    let viewer_html_path = base.join("viewer.html");
    let viewer_html = fs::read_to_string(&viewer_html_path).unwrap_or_else(|err| {
        panic!("read response viewer {}: {err}", viewer_html_path.display());
    });
    for expected in [
        "NeuroChain x402 Response Viewer",
        "viewer.js",
        "ActionPlan",
        "Execution Log",
        "Raw Envelope",
        "Live x402 API",
        "Request challenge",
        "Finalize mock payment",
        "Run full mock flow",
        "liveBaseUrl",
        "data-live-preset=\"approved\"",
        "data-live-preset=\"requiresApproval\"",
        "liveRequiresApproval",
        "data-live-preset=\"exit3\"",
        "data-live-preset=\"exit4\"",
        "data-live-preset=\"exit5\"",
        "data-live-preset=\"replay\"",
        "liveAllowlistAssets",
    ] {
        assert!(
            viewer_html.contains(expected),
            "response viewer HTML missing {expected:?}"
        );
    }

    let viewer_js_path = base.join("viewer.js");
    let viewer_js = fs::read_to_string(&viewer_js_path).unwrap_or_else(|err| {
        panic!(
            "read response viewer script {}: {err}",
            viewer_js_path.display()
        );
    });
    for expected in [
        "const SCENARIOS",
        "payment_required.json",
        "approved.json",
        "requires_approval.json",
        "blocked_exit_3_allowlist.json",
        "blocked_exit_4_contract_policy.json",
        "blocked_exit_5_intent_safety.json",
        "replay_blocked.json",
        "expired.json",
        "invalid_payment.json",
        "function toUiModel",
        "function postX402IntentPlan",
        "function requestLiveChallenge",
        "function finalizeLivePayment",
        "const LIVE_PRESETS",
        "function runLivePreset",
        "function applyLivePreset",
        "function runLiveReplayFlow",
        "allowlist_assets",
        "emergency_withdraw",
        "Live preset: replay blocked",
        "Live preset: requires approval",
        "PAYMENT-SIGNATURE",
        "/api/x402/stellar/intent-plan",
        "blocked_allowlist",
        "blocked_contract_policy",
        "blocked_intent_safety",
        "invalid_payment",
    ] {
        assert!(
            viewer_js.contains(expected),
            "response viewer script missing {expected:?}"
        );
    }

    let schema_path = base.join("schema.json");
    let schema_raw = fs::read_to_string(&schema_path).unwrap_or_else(|err| {
        panic!("read schema {}: {err}", schema_path.display());
    });
    let schema: Value = serde_json::from_str(&schema_raw).unwrap_or_else(|err| {
        panic!("parse schema {}: {err}", schema_path.display());
    });
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_schema_required_contains(
        &schema,
        &[
            "ok",
            "audit_id",
            "payment",
            "decision",
            "guardrails",
            "logs",
        ],
    );
    assert_schema_required_contains(
        &schema["properties"]["payment"],
        &[
            "protocol",
            "state",
            "challenge_id",
            "amount",
            "asset",
            "network",
            "receiver",
            "created_at",
            "expires_at",
            "finalized_at",
        ],
    );
    assert_schema_required_contains(
        &schema["properties"]["decision"],
        &[
            "status",
            "approved",
            "blocked",
            "requires_approval",
            "reason",
        ],
    );
    assert_schema_required_contains(
        &schema["properties"]["guardrails"],
        &["state", "exit_code", "reason"],
    );

    let cases = [
        (
            "payment_required.json",
            "payment_required",
            "not_evaluated",
            "not_run",
            None,
            None,
            false,
        ),
        (
            "approved.json",
            "finalized",
            "approved",
            "passed",
            None,
            None,
            true,
        ),
        (
            "requires_approval.json",
            "finalized",
            "requires_approval",
            "passed",
            None,
            Some("approval_required"),
            true,
        ),
        (
            "blocked_exit_3_allowlist.json",
            "finalized",
            "blocked",
            "blocked",
            Some(3),
            Some("allowlist"),
            true,
        ),
        (
            "blocked_exit_4_contract_policy.json",
            "finalized",
            "blocked",
            "blocked",
            Some(4),
            Some("contract_policy"),
            true,
        ),
        (
            "blocked_exit_5_intent_safety.json",
            "finalized",
            "blocked",
            "blocked",
            Some(5),
            Some("intent_safety"),
            true,
        ),
        (
            "replay_blocked.json",
            "replay_blocked",
            "blocked",
            "not_run",
            None,
            Some("payment_replay_blocked"),
            false,
        ),
        (
            "expired.json",
            "expired",
            "blocked",
            "not_run",
            None,
            Some("payment_expired"),
            false,
        ),
        (
            "invalid_payment.json",
            "invalid",
            "blocked",
            "not_run",
            None,
            Some("invalid_payment"),
            false,
        ),
    ];

    for (file_name, payment_state, decision_status, guardrail_state, exit_code, reason, has_plan) in
        cases
    {
        let path = base.join(file_name);
        let raw = fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!("read fixture {}: {err}", path.display());
        });
        let resp: Value = serde_json::from_str(&raw).unwrap_or_else(|err| {
            panic!("parse fixture {}: {err}", path.display());
        });
        assert_json_schema_subset(&schema, &resp, file_name);
        assert_x402_response_contract(&resp, payment_state, decision_status, guardrail_state);
        assert_eq!(
            resp.get("plan").is_some(),
            has_plan,
            "unexpected plan presence in {file_name}"
        );
        if let Some(exit_code) = exit_code {
            assert_eq!(resp["exit_code"], exit_code, "exit_code in {file_name}");
            assert_eq!(
                resp["guardrails"]["exit_code"], exit_code,
                "guardrail exit_code in {file_name}"
            );
        }
        if let Some(reason) = reason {
            assert_eq!(resp["decision"]["reason"], reason, "reason in {file_name}");
        }
    }
}

#[test]
fn api_analyze_smoke_and_errors() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let child = Command::new(assert_cmd::cargo::cargo_bin!("neurochain-server"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("NC_MODELS_DIR", models_dir())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn neurochain-server");

    // Ensure cleanup even if the test fails.
    let _server = Server { child };

    wait_for_listen(addr, Duration::from_secs(3));

    // 1) Empty input -> ok=false
    let body = json!({"model":"macro","content":""}).to_string();
    let (status, resp_body) = http_post_json(addr, "/api/analyze", &body);
    assert_eq!(status, 200);
    let resp: AnalyzeResp = serde_json::from_str(&resp_body).expect("json parse");
    assert!(!resp.ok, "empty input should return ok=false");

    // 2) Unknown model id should warn but still run simple scripts
    let body = json!({"model":"unknown","content":"neuro \"hi\""}).to_string();
    let (status, resp_body) = http_post_json(addr, "/api/analyze", &body);
    assert_eq!(status, 200);
    let resp: AnalyzeResp = serde_json::from_str(&resp_body).expect("json parse");
    assert!(resp.ok, "unknown model should not break non-AI scripts");
    assert!(
        resp.logs
            .iter()
            .any(|l| l.contains("warn: unknown model id")),
        "expected warn log for unknown model id"
    );

    // 3) Known model id should auto-inject AI model path when missing
    let macro_model = macro_model_path();
    if !macro_model.exists() {
        eprintln!(
            "api_analyze_smoke_and_errors skipped: model not found at {}",
            macro_model.display()
        );
        return;
    }

    let body = json!({"model":"macro","content":"neuro \"hi\""}).to_string();
    let (status, resp_body) = http_post_json(addr, "/api/analyze", &body);
    assert_eq!(status, 200);
    let resp: AnalyzeResp = serde_json::from_str(&resp_body).expect("json parse");
    assert!(resp.ok);
    assert!(
        resp.logs
            .iter()
            .any(|l| l.contains("auto: injected AI model path")),
        "expected auto-injection log"
    );
    assert!(
        resp.logs
            .iter()
            .any(|l| l.contains("intent_macro/model.onnx")),
        "expected injected macro model path in logs"
    );

    // Keep the assertion loose to avoid coupling to exact formatting.
    assert!(
        !resp.output.trim().is_empty(),
        "server output should not be empty"
    );
}

#[test]
fn api_analyze_requires_api_key_when_configured() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let api_key = "test-key-123";

    let child = Command::new(assert_cmd::cargo::cargo_bin!("neurochain-server"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("NC_MODELS_DIR", models_dir())
        .env("NC_API_KEY", api_key)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn neurochain-server");

    let _server = Server { child };

    wait_for_listen(addr, Duration::from_secs(3));

    let body = json!({"model":"unknown","content":"neuro \"hi\""}).to_string();

    // 1) Missing key -> 401
    let (status, resp_body) = http_post_json(addr, "/api/analyze", &body);
    assert_eq!(status, 401);
    let resp: AnalyzeResp = serde_json::from_str(&resp_body).expect("json parse");
    assert!(!resp.ok);

    // 2) With key -> 200
    let (status, resp_body) =
        http_post_json_with_headers(addr, "/api/analyze", &body, &[("X-API-Key", api_key)]);
    assert_eq!(status, 200);
    let resp: AnalyzeResp = serde_json::from_str(&resp_body).expect("json parse");
    assert!(resp.ok);
    assert!(resp.output.contains("hi"));
}

#[test]
fn api_stellar_intent_plan_blocks_negative_payment_amount() {
    let model_path = intent_stellar_model_path();
    if !model_path.exists() {
        eprintln!("skipping test; missing model: {}", model_path.display());
        return;
    }

    let port = find_free_port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let _server = spawn_server(port, &[("NC_ALLOWLIST_ENFORCE", "0")]);
    wait_for_listen(addr, Duration::from_secs(3));
    let recipient = "GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P";

    for (amount, blocked) in [("-5", true), ("5", false)] {
        let body = json!({
            "model": "intent_stellar",
            "prompt": format!("Transfer {amount} XLM to {recipient}"),
            "threshold": 0.55
        });
        let (status, body) = http_post_json(addr, "/api/stellar/intent-plan", &body.to_string());
        assert_eq!(status, 200);
        let response: Value = serde_json::from_str(&body).expect("intent plan response");
        let actions = response["plan"]["actions"]
            .as_array()
            .expect("plan actions");
        assert_eq!(actions.len(), 1);
        let action = &actions[0];
        assert_eq!(response["blocked"], blocked);
        if blocked {
            assert_stellar_intent_plan_decision(&response, "blocked", Some("intent_safety"));
            assert_eq!(response["exit_code"], 5);
            assert_eq!(action["kind"], "unknown");
            assert_eq!(
                action["reason"],
                "slot_type_error: TransferXLM amount cannot be negative"
            );
        } else {
            assert_stellar_intent_plan_decision(&response, "approved", None);
            assert_eq!(action["kind"], "stellar_payment");
            assert_eq!(action["asset_code"], "XLM");
            assert_eq!(action["amount"], amount);
            assert_eq!(action["to"], recipient);
        }
    }
}

#[test]
fn api_stellar_intent_plan_smoke_and_blocks() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let child = Command::new(assert_cmd::cargo::cargo_bin!("neurochain-server"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("NC_MODELS_DIR", models_dir())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn neurochain-server");

    let _server = Server { child };

    wait_for_listen(addr, Duration::from_secs(3));

    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_stellar_intent_plan_smoke_and_blocks skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let body = json!({
        "model": "intent_stellar",
        "prompt": format!("Check balance for {account} asset XLM"),
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_stellar_intent_plan_decision(&resp, "approved", None);
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "stellar_account_balance"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": format!("Check balance for {account} asset XLM"),
        "threshold": 0.0,
        "requires_approval": true
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(resp["requires_approval"], true);
    assert_stellar_intent_plan_decision(&resp, "requires_approval", Some("approval_required"));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke deploy contract alias hello-demo wasm ./contracts/hello.wasm",
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    assert_stellar_intent_plan_decision(&resp, "blocked", Some("intent_safety"));
    assert_eq!(resp["plan"]["actions"][0]["kind"], "unknown");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("soroban_deep_template: expanded=false")),
        "expected no soroban_deep_template expansion"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Please say hello to World",
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["function"], "hello");
    assert_eq!(resp["plan"]["actions"][0]["args"]["to"], "World");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("soroban_deep_template: expanded=true template=hello")),
        "expected soroban_deep_template expansion log"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke deploy contract alias hello-demo",
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    assert_eq!(resp["plan"]["actions"][0]["kind"], "unknown");
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|w| w.contains("slot_missing")),
        "expected slot_missing warning"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Tell me a joke about stars",
        "threshold": 0.99
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    assert_eq!(resp["plan"]["actions"][0]["kind"], "unknown");

    let body = json!({
        "model": "intent_stellar",
        "prompt": format!("Send 5 XLM to {account}"),
        "threshold": 0.20,
        "allowlist_assets": "USDC:GISSUER",
        "allowlist_enforce": true
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 3);
    assert_stellar_intent_plan_decision(&resp, "blocked", Some("allowlist"));
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("allowlist: violations=")),
        "expected allowlist summary in logs"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l == "block: allowlist_enforced"),
        "expected allowlist block marker in logs"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello",
        "threshold": 0.00,
        "contract_policy_enforce": true
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 4);
    assert_stellar_intent_plan_decision(&resp, "blocked", Some("contract_policy"));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello args={\"to\":\" World \"}",
        "threshold": 0.00
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["args"]["to"], "World");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("typed_template_v2:") && l.contains("normalized_args=")),
        "expected typed_template_v2 normalized_args summary in logs"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello args={\"to\":\"World\"} arg_types={\"to\":\"address\"}",
        "threshold": 0.00
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("typed_template_v2: policy_slot_type_converted=")),
        "expected typed_template_v2 summary in logs"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l == "block: intent_safety"),
        "expected intent safety block marker in logs"
    );
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|w| w.contains("slot_type_error")),
        "expected slot_type_error warning"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello args={\"to\":\"Hello World\"}",
        "threshold": 0.00
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|w| w.contains("slot_type_error") && w.contains("policy")),
        "expected policy-derived slot_type_error warning"
    );
}

#[test]
fn api_stellar_intent_plan_empty_allowlist_enforce_blocks_with_exit_3() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_stellar_intent_plan_empty_allowlist_enforce_blocks_with_exit_3 skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let _server = spawn_server(
        port,
        &[("NC_ASSET_ALLOWLIST", ""), ("NC_SOROBAN_ALLOWLIST", "")],
    );
    wait_for_listen(addr, Duration::from_secs(10));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Send 5 XLM to GBSBBQGSMZEZJLPCQZFIDSEUSUEZVKP3KHS3JKV27BSWWTUL35VEL72P",
        "threshold": 0.20,
        "allowlist_enforce": true
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 3);
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|w| w.contains("allowlist_unconfigured: asset")),
        "expected empty allowlist warning"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l == "block: allowlist_enforced"),
        "expected allowlist block marker in logs"
    );
}

#[test]
fn api_stellar_intent_plan_policy_load_failure_blocks_with_exit_4() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_stellar_intent_plan_policy_load_failure_blocks_with_exit_4 skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let missing_policy = std::env::temp_dir().join("neurochain_missing_policy_server.json");
    let _ = fs::remove_file(&missing_policy);
    let empty_policy_dir = std::env::temp_dir().join("neurochain_empty_policy_dir_server");
    let _ = fs::create_dir_all(&empty_policy_dir);
    let missing_policy = missing_policy.to_string_lossy().to_string();
    let empty_policy_dir = empty_policy_dir.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[
            ("NC_CONTRACT_POLICY", &missing_policy),
            ("NC_CONTRACT_POLICY_DIR", &empty_policy_dir),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(10));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract CBLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ function hello",
        "threshold": 0.00,
        "contract_policy_enforce": true
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 4);
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|w| w.contains("policy_load_failed")),
        "expected policy load failure warning"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l == "block: contract_policy_enforced"),
        "expected contract policy block marker in logs"
    );
}

#[test]
fn api_stellar_intent_plan_stage3_typed_v2_parity() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_stellar_intent_plan_stage3_typed_v2_parity skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let contract = "CELFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ";
    let policy_path = std::env::temp_dir().join("nc_server_api_stage3_typed_v2_policy.json");
    let policy_dir = std::env::temp_dir().join("nc_server_api_stage3_empty_policies");
    let _ = fs::create_dir_all(&policy_dir);
    let policy = format!(
        r#"{{
  "contract_id": "{contract}",
  "allowed_functions": ["hello"],
  "args_schema": {{
    "hello": {{
      "required": {{
        "to": "address",
        "blob": "bytes",
        "ticker": "symbol",
        "amount": "u64"
      }},
      "optional": {{}}
    }}
  }}
}}"#
    );
    fs::write(&policy_path, policy).expect("write temp stage3 policy");

    let child = Command::new(assert_cmd::cargo::cargo_bin!("neurochain-server"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("NC_MODELS_DIR", models_dir())
        .env(
            "NC_CONTRACT_POLICY",
            policy_path.to_string_lossy().to_string(),
        )
        .env(
            "NC_CONTRACT_POLICY_DIR",
            policy_dir.to_string_lossy().to_string(),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn neurochain-server");
    let _server = Server { child };

    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let body = json!({
        "model": "intent_stellar",
        "prompt": format!(
            "Invoke contract {contract} function hello args={{\"to\":\" {} \",\"blob\":\"0XDE AD_be-EF\",\"ticker\":\" USDC \",\"amount\":\"1_000,000\"}}",
            account.to_ascii_lowercase()
        ),
        "threshold": 0.00
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["args"]["to"], account);
    assert_eq!(resp["plan"]["actions"][0]["args"]["blob"], "0xdeadbeef");
    assert_eq!(resp["plan"]["actions"][0]["args"]["ticker"], "USDC");
    assert_eq!(resp["plan"]["actions"][0]["args"]["amount"], 1000000);
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("typed_template_v2:") && l.contains("normalized_args=")),
        "expected typed_template_v2 normalized_args summary in logs"
    );

    let body = json!({
        "model": "intent_stellar",
        "prompt": format!(
            "Invoke contract {contract} function hello args={{\"to\":\"World\",\"blob\":\"0xABC\",\"ticker\":\" BAD VALUE \",\"amount\":\"18446744073709551616\"}}"
        ),
        "threshold": 0.00
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    assert_eq!(resp["plan"]["actions"][0]["kind"], "unknown");
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let warning_text = warnings
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(warning_text.contains("slot_type_error"));
    assert!(warning_text.contains("ContractInvoke to"));
    assert!(warning_text.contains("ContractInvoke blob"));
    assert!(warning_text.contains("ContractInvoke ticker"));
    assert!(warning_text.contains("ContractInvoke amount"));
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l.contains("typed_template_v2: policy_slot_type_converted=1")),
        "expected typed_template_v2 conversion summary in logs"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|l| l == "block: intent_safety"),
        "expected intent safety block marker in logs"
    );

    let _ = fs::remove_file(&policy_path);
    let _ = fs::remove_dir(&policy_dir);
}

#[test]
fn api_x402_stellar_intent_plan_requires_payment_finalizes_and_blocks_replay() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_intent_plan_requires_payment_finalizes_and_blocks_replay skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path = std::env::temp_dir().join(format!("nc_x402_stellar_audit_flow_{port}.jsonl"));
    let _ = fs::remove_file(&audit_path);
    let audit_path_s = audit_path.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str())],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let body = json!({
        "model": "intent_stellar",
        "prompt": format!("Check balance for {account} asset XLM"),
        "threshold": 0.0
    })
    .to_string();

    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 402);
    let payment_required_resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    let logs = payment_required_resp["logs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_verifier: mock"),
        "expected mock verifier boundary log"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_facilitator_boundary: mock_header_store"),
        "expected facilitator boundary log"
    );
    let challenge_id = payment_challenge_id(&resp_body);
    let signature = format!("paid:{challenge_id}");

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(
        resp["audit_id"].as_str().unwrap(),
        format!("x402-stellar-{challenge_id}")
    );
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(
        resp["payment"]["challenge_id"].as_str().unwrap(),
        challenge_id
    );
    assert_eq!(resp["decision"]["status"], "approved");
    assert_eq!(resp["decision"]["approved"], true);
    assert_eq!(resp["decision"]["blocked"], false);
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["guardrails"]["state"], "passed");
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "stellar_account_balance"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("x402: finalized challenge=")),
        "expected finalized x402 log"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_verifier: mock"),
        "expected finalized path to pass through verifier adapter"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_facilitator_boundary: mock_header_store"),
        "expected finalized path to pass through facilitator boundary"
    );

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 409);
    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "replay_blocked", "blocked", "not_run");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["error"], "payment_replay_blocked");
    assert_eq!(resp["audit_id"], format!("x402-stellar-{challenge_id}"));
    assert_eq!(resp["payment"]["state"], "replay_blocked");
    assert_eq!(resp["decision"]["status"], "blocked");
    assert_eq!(resp["decision"]["blocked"], true);
    assert_eq!(resp["guardrails"]["state"], "not_run");

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[0]["payment"]["state"], "payment_required");
    assert_eq!(rows[0]["decision"]["status"], "not_evaluated");
    assert_eq!(rows[0]["guardrails"]["state"], "not_run");
    assert_eq!(rows[1]["event"], "approved");
    assert_eq!(rows[1]["payment"]["state"], "finalized");
    assert_eq!(rows[1]["decision"]["status"], "approved");
    assert_eq!(rows[1]["guardrails"]["state"], "passed");
    assert_eq!(rows[2]["event"], "payment_replay_blocked");
    assert_eq!(rows[2]["payment"]["state"], "replay_blocked");
    assert_eq!(rows[2]["decision"]["status"], "blocked");
    assert_eq!(rows[2]["guardrails"]["state"], "not_run");

    let _ = fs::remove_file(&audit_path);
}

#[test]
fn api_x402_stellar_facilitator_boundary_keeps_invalid_payment_envelope() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path = std::env::temp_dir().join(format!(
        "nc_x402_stellar_audit_invalid_boundary_{port}.jsonl"
    ));
    let _ = fs::remove_file(&audit_path);
    let audit_path_s = audit_path.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str())],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.0
    })
    .to_string();

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", "not-a-valid-payment-proof")],
    );
    assert_eq!(status, 402);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "invalid", "blocked", "not_run");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["error"], "invalid_payment");
    assert_eq!(resp["decision"]["reason"], "invalid_payment");
    assert_eq!(resp["guardrails"]["state"], "not_run");
    assert!(
        resp.get("plan").is_none(),
        "invalid payment must not run plan"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_verifier: mock"),
        "expected invalid payment to pass through verifier adapter"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_facilitator_boundary: mock_header_store"),
        "expected invalid payment to pass through facilitator boundary"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402: invalid payment proof"),
        "expected invalid payment proof log"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE")
            && !audit_raw.contains("not-a-valid-payment-proof"),
        "audit rows must not leak raw invalid payment proof"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["event"], "invalid_payment");
    assert_eq!(rows[0]["payment"]["state"], "invalid");
    assert_eq!(rows[0]["decision"]["status"], "blocked");
    assert_eq!(rows[0]["guardrails"]["state"], "not_run");

    let _ = fs::remove_file(&audit_path);
}

#[test]
fn api_x402_stellar_intent_plan_payment_does_not_bypass_allowlist_guardrail() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_intent_plan_payment_does_not_bypass_allowlist_guardrail skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path =
        std::env::temp_dir().join(format!("nc_x402_stellar_audit_guardrail_{port}.jsonl"));
    let _ = fs::remove_file(&audit_path);
    let audit_path_s = audit_path.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str())],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let body = json!({
        "model": "intent_stellar",
        "prompt": format!("Send 5 XLM to {account}"),
        "threshold": 0.20,
        "allowlist_assets": "USDC:GISSUER",
        "allowlist_enforce": true
    })
    .to_string();

    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 402);
    let signature = format!("paid:{}", payment_challenge_id(&resp_body));

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_finalized_block_contract(&resp, 3, "allowlist");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 3);
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["decision"]["status"], "blocked");
    assert_eq!(resp["decision"]["approved"], false);
    assert_eq!(resp["decision"]["blocked"], true);
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["decision"]["reason"], "allowlist");
    assert_eq!(resp["guardrails"]["state"], "blocked");
    assert_eq!(resp["guardrails"]["exit_code"], 3);
    assert_eq!(resp["guardrails"]["reason"], "allowlist");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("x402: finalized challenge=")),
        "expected finalized x402 log"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "block: allowlist_enforced"),
        "expected allowlist block after payment"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[1]["event"], "blocked");
    assert_eq!(rows[1]["payment"]["state"], "finalized");
    assert_eq!(rows[1]["decision"]["status"], "blocked");
    assert_eq!(rows[1]["decision"]["reason"], "allowlist");
    assert_eq!(rows[1]["guardrails"]["state"], "blocked");
    assert_eq!(rows[1]["guardrails"]["exit_code"], 3);

    let _ = fs::remove_file(&audit_path);
}

#[test]
fn api_x402_stellar_intent_plan_runs_soroban_v2_claim_rewards_template() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_intent_plan_runs_soroban_v2_claim_rewards_template skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path =
        std::env::temp_dir().join(format!("nc_x402_stellar_audit_soroban_v2_{port}.jsonl"));
    let policy_path =
        std::env::temp_dir().join(format!("nc_x402_stellar_claim_rewards_policy_{port}.json"));
    let policy_dir = std::env::temp_dir().join(format!("nc_x402_stellar_empty_policy_dir_{port}"));
    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_file(&policy_path);
    let _ = fs::remove_dir_all(&policy_dir);
    fs::create_dir_all(&policy_dir).expect("create empty policy dir");

    let contract = "CDLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ";
    let policy = format!(
        r#"{{
  "contract_id": "{contract}",
  "allowed_functions": ["claim_rewards"],
  "args_schema": {{
    "claim_rewards": {{
      "required": {{
        "account": "address"
      }},
      "optional": {{
        "pool": "symbol"
      }}
    }}
  }},
  "intent_templates": {{
    "claim_rewards": {{
      "aliases": ["claim rewards", "collect rewards", "claim yield"],
      "function": "claim_rewards",
      "args": {{
        "account": {{
          "source": "first_account",
          "type": "address"
        }},
        "pool": {{
          "value": "rewards",
          "type": "symbol"
        }}
      }}
    }}
  }}
}}"#
    );
    fs::write(&policy_path, policy).expect("write claim rewards policy");

    let audit_path_s = audit_path.to_string_lossy().to_string();
    let policy_path_s = policy_path.to_string_lossy().to_string();
    let policy_dir_s = policy_dir.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
            ("NC_CONTRACT_POLICY", policy_path_s.as_str()),
            ("NC_CONTRACT_POLICY_DIR", policy_dir_s.as_str()),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let body = json!({
        "model": "intent_stellar",
        "prompt": format!("Invoke contract rewards function claim_rewards for wallet {account}"),
        "threshold": 0.0
    })
    .to_string();

    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 402);
    let challenge_id = payment_challenge_id(&resp_body);
    let signature = format!("paid:{challenge_id}");

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "finalized", "approved", "passed");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["payment"]["challenge_id"], challenge_id);
    assert_eq!(resp["decision"]["status"], "approved");
    assert_eq!(resp["decision"]["approved"], true);
    assert_eq!(resp["decision"]["blocked"], false);
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["guardrails"]["state"], "passed");
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["contract_id"], contract);
    assert_eq!(resp["plan"]["actions"][0]["function"], "claim_rewards");
    assert_eq!(resp["plan"]["actions"][0]["args"]["account"], account);
    assert_eq!(resp["plan"]["actions"][0]["args"]["pool"], "rewards");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("x402: finalized challenge=")),
        "expected finalized x402 log"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("soroban_deep_template: expanded=true template=claim_rewards")),
        "expected claim_rewards template expansion log"
    );

    let blocked_body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract rewards function claim_rewards",
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &blocked_body);
    assert_eq!(status, 402);
    let blocked_signature = format!("paid:{}", payment_challenge_id(&resp_body));

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &blocked_body,
        &[("PAYMENT-SIGNATURE", blocked_signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_finalized_block_contract(&resp, 5, "intent_safety");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 5);
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["decision"]["status"], "blocked");
    assert_eq!(resp["decision"]["approved"], false);
    assert_eq!(resp["decision"]["blocked"], true);
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["decision"]["reason"], "intent_safety");
    assert_eq!(resp["guardrails"]["state"], "blocked");
    assert_eq!(resp["guardrails"]["exit_code"], 5);
    assert_eq!(resp["guardrails"]["reason"], "intent_safety");
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|warning| warning.contains(
                "slot_missing: ContractInvoke template claim_rewards missing arg account"
            )),
        "expected missing account warning"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("x402: finalized challenge=")),
        "expected finalized x402 log for blocked path"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "block: intent_safety"),
        "expected intent safety block after payment"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[1]["event"], "approved");
    assert_eq!(rows[1]["payment"]["state"], "finalized");
    assert_eq!(rows[1]["decision"]["status"], "approved");
    assert_eq!(rows[1]["guardrails"]["state"], "passed");
    assert_eq!(rows[2]["event"], "payment_required");
    assert_eq!(rows[3]["event"], "blocked");
    assert_eq!(rows[3]["payment"]["state"], "finalized");
    assert_eq!(rows[3]["decision"]["status"], "blocked");
    assert_eq!(rows[3]["decision"]["reason"], "intent_safety");
    assert_eq!(rows[3]["guardrails"]["state"], "blocked");
    assert_eq!(rows[3]["guardrails"]["exit_code"], 5);

    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_file(&policy_path);
    let _ = fs::remove_dir_all(&policy_dir);
}

#[test]
fn api_x402_stellar_live_preset_matrix_smoke() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_live_preset_matrix_smoke skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path =
        std::env::temp_dir().join(format!("nc_x402_stellar_live_preset_matrix_{port}.jsonl"));
    let policy_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("soroban_claim_rewards_template_policy.json");
    let policy_dir =
        std::env::temp_dir().join(format!("nc_x402_stellar_live_preset_policy_dir_{port}"));
    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_dir_all(&policy_dir);
    fs::create_dir_all(&policy_dir).expect("create empty policy dir");

    let audit_path_s = audit_path.to_string_lossy().to_string();
    let policy_path_s = policy_path.to_string_lossy().to_string();
    let policy_dir_s = policy_dir.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
            ("NC_CONTRACT_POLICY", policy_path_s.as_str()),
            ("NC_CONTRACT_POLICY_DIR", policy_dir_s.as_str()),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let contract = "CDLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ";

    let approved_body = json!({
        "model": "intent_stellar",
        "prompt": format!("Invoke contract rewards function claim_rewards for wallet {account}"),
        "threshold": 0.0
    })
    .to_string();
    let (_, resp) = x402_paid_response(addr, &approved_body);
    assert_x402_response_contract(&resp, "finalized", "approved", "passed");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["function"], "claim_rewards");

    let requires_approval_body = json!({
        "model": "intent_stellar",
        "prompt": format!("Invoke contract rewards function claim_rewards for wallet {account}"),
        "threshold": 0.0,
        "requires_approval": true
    })
    .to_string();
    let (_, resp) = x402_paid_response(addr, &requires_approval_body);
    assert_x402_response_contract(&resp, "finalized", "requires_approval", "passed");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(resp["decision"]["approved"], false);
    assert_eq!(resp["decision"]["blocked"], false);
    assert_eq!(resp["decision"]["requires_approval"], true);
    assert_eq!(resp["decision"]["reason"], "approval_required");
    assert_eq!(resp["guardrails"]["state"], "passed");
    assert_eq!(resp["guardrails"]["exit_code"], Value::Null);
    assert_eq!(resp["guardrails"]["reason"], Value::Null);
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["function"], "claim_rewards");

    let exit3_body = json!({
        "model": "intent_stellar",
        "prompt": format!("Send 5 XLM to {account}"),
        "threshold": 0.20,
        "allowlist_assets": "USDC:GISSUER",
        "allowlist_enforce": true
    })
    .to_string();
    let (_, resp) = x402_paid_response(addr, &exit3_body);
    assert_x402_finalized_block_contract(&resp, 3, "allowlist");

    let exit4_body = json!({
        "model": "intent_stellar",
        "prompt": format!(
            "Invoke contract {contract} function emergency_withdraw args={{\"account\":\"{account}\"}}"
        ),
        "threshold": 0.0,
        "contract_policy_enforce": true
    })
    .to_string();
    let (_, resp) = x402_paid_response(addr, &exit4_body);
    assert_x402_finalized_block_contract(&resp, 4, "contract_policy");
    assert_eq!(resp["plan"]["actions"][0]["contract_id"], contract);
    assert_eq!(resp["plan"]["actions"][0]["function"], "emergency_withdraw");

    let exit5_body = json!({
        "model": "intent_stellar",
        "prompt": "Invoke contract rewards function claim_rewards",
        "threshold": 0.0
    })
    .to_string();
    let (_, resp) = x402_paid_response(addr, &exit5_body);
    assert_x402_finalized_block_contract(&resp, 5, "intent_safety");

    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &approved_body);
    assert_eq!(status, 402);
    let challenge_id = payment_challenge_id(&resp_body);
    let signature = format!("paid:{challenge_id}");
    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &approved_body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "finalized", "approved", "passed");

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &approved_body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 409);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "replay_blocked", "blocked", "not_run");
    assert_eq!(resp["error"], "payment_replay_blocked");
    assert_eq!(resp["payment"]["state"], "replay_blocked");

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    let events: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["event"].as_str())
        .collect();
    assert_eq!(
        events,
        vec![
            "payment_required",
            "approved",
            "payment_required",
            "requires_approval",
            "payment_required",
            "blocked",
            "payment_required",
            "blocked",
            "payment_required",
            "blocked",
            "payment_required",
            "approved",
            "payment_replay_blocked",
        ]
    );
    assert_eq!(rows[3]["decision"]["requires_approval"], true);
    assert_eq!(rows[5]["guardrails"]["exit_code"], 3);
    assert_eq!(rows[7]["guardrails"]["exit_code"], 4);
    assert_eq!(rows[9]["guardrails"]["exit_code"], 5);
    assert_eq!(rows[12]["payment"]["state"], "replay_blocked");

    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_dir_all(&policy_dir);
}

#[test]
fn api_x402_stellar_intent_plan_runs_soroban_v2_deposit_and_swap_templates() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_intent_plan_runs_soroban_v2_deposit_and_swap_templates skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path = std::env::temp_dir().join(format!(
        "nc_x402_stellar_audit_soroban_v2_deposit_swap_{port}.jsonl"
    ));
    let policy_dir =
        std::env::temp_dir().join(format!("nc_x402_stellar_deposit_swap_policy_dir_{port}"));
    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_dir_all(&policy_dir);
    fs::create_dir_all(&policy_dir).expect("create policy dir");

    let deposit_policy_src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("soroban_deposit_template_policy.json");
    let swap_policy_src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("soroban_swap_template_policy.json");
    let deposit_policy_dir = policy_dir.join("deposit");
    let swap_policy_dir = policy_dir.join("swap");
    fs::create_dir_all(&deposit_policy_dir).expect("create deposit policy dir");
    fs::create_dir_all(&swap_policy_dir).expect("create swap policy dir");
    fs::copy(&deposit_policy_src, deposit_policy_dir.join("policy.json"))
        .expect("copy deposit policy");
    fs::copy(&swap_policy_src, swap_policy_dir.join("policy.json")).expect("copy swap policy");

    let audit_path_s = audit_path.to_string_lossy().to_string();
    let policy_dir_s = policy_dir.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
            ("NC_CONTRACT_POLICY_DIR", policy_dir_s.as_str()),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let deposit_body = json!({
        "model": "intent_stellar",
        "prompt": format!("Invoke contract deposit function deposit 100 for wallet {account}"),
        "threshold": 0.0
    })
    .to_string();
    let (deposit_challenge_id, resp) = x402_paid_response(addr, &deposit_body);
    assert_x402_response_contract(&resp, "finalized", "approved", "passed");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["payment"]["challenge_id"], deposit_challenge_id);
    assert_eq!(resp["decision"]["status"], "approved");
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["function"], "deposit");
    assert_eq!(resp["plan"]["actions"][0]["args"]["account"], account);
    assert_eq!(resp["plan"]["actions"][0]["args"]["amount"], 100);
    assert_eq!(resp["plan"]["actions"][0]["args"]["asset"], "USDC");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("soroban_deep_template: expanded=true template=deposit")),
        "expected deposit template expansion log"
    );

    let missing_amount_body = json!({
        "model": "intent_stellar",
        "prompt": format!("Invoke contract deposit function deposit for wallet {account}"),
        "threshold": 0.0
    })
    .to_string();
    let (_challenge_id, resp) = x402_paid_response(addr, &missing_amount_body);
    assert_x402_finalized_block_contract(&resp, 5, "intent_safety");
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|warning| warning
                .contains("slot_missing: ContractInvoke template deposit missing arg amount")),
        "expected missing deposit amount warning"
    );

    let swap_body = json!({
        "model": "intent_stellar",
        "prompt": format!(
            "Invoke contract swap function swap amount 100 from USDC to XLM min_out 95 for wallet {account}"
        ),
        "threshold": 0.0
    })
    .to_string();
    let (swap_challenge_id, resp) = x402_paid_response(addr, &swap_body);
    assert_x402_response_contract(&resp, "finalized", "approved", "passed");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["blocked"], false);
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["payment"]["challenge_id"], swap_challenge_id);
    assert_eq!(resp["decision"]["status"], "approved");
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["function"], "swap");
    assert_eq!(resp["plan"]["actions"][0]["args"]["account"], account);
    assert_eq!(resp["plan"]["actions"][0]["args"]["amount"], 100);
    assert_eq!(resp["plan"]["actions"][0]["args"]["from_asset"], "USDC");
    assert_eq!(resp["plan"]["actions"][0]["args"]["to_asset"], "XLM");
    assert_eq!(resp["plan"]["actions"][0]["args"]["min_out"], 95);
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("soroban_deep_template: expanded=true template=swap")),
        "expected swap template expansion log"
    );

    let missing_min_out_body = json!({
        "model": "intent_stellar",
        "prompt": format!(
            "Invoke contract swap function swap amount 100 from USDC to XLM for wallet {account}"
        ),
        "threshold": 0.0
    })
    .to_string();
    let (_challenge_id, resp) = x402_paid_response(addr, &missing_min_out_body);
    assert_x402_finalized_block_contract(&resp, 5, "intent_safety");
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|warning| warning
                .contains("slot_missing: ContractInvoke template swap missing arg min_out")),
        "expected missing swap min_out warning"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 8);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[1]["event"], "approved");
    assert_eq!(rows[2]["event"], "payment_required");
    assert_eq!(rows[3]["event"], "blocked");
    assert_eq!(rows[3]["decision"]["reason"], "intent_safety");
    assert_eq!(rows[3]["guardrails"]["exit_code"], 5);
    assert_eq!(rows[4]["event"], "payment_required");
    assert_eq!(rows[5]["event"], "approved");
    assert_eq!(rows[6]["event"], "payment_required");
    assert_eq!(rows[7]["event"], "blocked");
    assert_eq!(rows[7]["decision"]["reason"], "intent_safety");
    assert_eq!(rows[7]["guardrails"]["exit_code"], 5);

    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_dir_all(&policy_dir);
}

#[test]
fn api_x402_stellar_intent_plan_contract_policy_exit4_after_payment() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_intent_plan_contract_policy_exit4_after_payment skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path = std::env::temp_dir().join(format!(
        "nc_x402_stellar_audit_contract_policy_exit4_{port}.jsonl"
    ));
    let policy_path =
        std::env::temp_dir().join(format!("nc_x402_stellar_contract_policy_exit4_{port}.json"));
    let policy_dir =
        std::env::temp_dir().join(format!("nc_x402_stellar_contract_policy_empty_dir_{port}"));
    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_file(&policy_path);
    let _ = fs::remove_dir_all(&policy_dir);
    fs::create_dir_all(&policy_dir).expect("create empty policy dir");

    let contract = "CDPFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJKCIJ";
    let policy = format!(
        r#"{{
  "contract_id": "{contract}",
  "allowed_functions": ["claim_rewards"],
  "args_schema": {{
    "claim_rewards": {{
      "required": {{
        "account": "address"
      }},
      "optional": {{}}
    }}
  }}
}}"#
    );
    fs::write(&policy_path, policy).expect("write contract policy");

    let audit_path_s = audit_path.to_string_lossy().to_string();
    let policy_path_s = policy_path.to_string_lossy().to_string();
    let policy_dir_s = policy_dir.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
            ("NC_CONTRACT_POLICY", policy_path_s.as_str()),
            ("NC_CONTRACT_POLICY_DIR", policy_dir_s.as_str()),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let account = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
    let body = json!({
        "model": "intent_stellar",
        "prompt": format!(
            "Invoke contract {contract} function emergency_withdraw args={{\"account\":\"{account}\"}}"
        ),
        "threshold": 0.0,
        "contract_policy_enforce": true
    })
    .to_string();

    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 402);
    let challenge_id = payment_challenge_id(&resp_body);
    let signature = format!("paid:{challenge_id}");

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_finalized_block_contract(&resp, 4, "contract_policy");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 4);
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["payment"]["challenge_id"], challenge_id);
    assert_eq!(resp["decision"]["status"], "blocked");
    assert_eq!(resp["decision"]["approved"], false);
    assert_eq!(resp["decision"]["blocked"], true);
    assert_eq!(resp["decision"]["requires_approval"], false);
    assert_eq!(resp["decision"]["reason"], "contract_policy");
    assert_eq!(resp["guardrails"]["state"], "blocked");
    assert_eq!(resp["guardrails"]["exit_code"], 4);
    assert_eq!(resp["guardrails"]["reason"], "contract_policy");
    assert_eq!(
        resp["plan"]["actions"][0]["kind"],
        "soroban_contract_invoke"
    );
    assert_eq!(resp["plan"]["actions"][0]["contract_id"], contract);
    assert_eq!(resp["plan"]["actions"][0]["function"], "emergency_withdraw");
    let warnings = resp["plan"]["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings
            .iter()
            .filter_map(|v| v.as_str())
            .any(|warning| warning.contains("policy_function_denied")),
        "expected policy function deny warning"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("x402: finalized challenge=")),
        "expected finalized x402 log"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "block: contract_policy_enforced"),
        "expected contract policy block after payment"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[1]["event"], "blocked");
    assert_eq!(rows[1]["payment"]["state"], "finalized");
    assert_eq!(rows[1]["decision"]["status"], "blocked");
    assert_eq!(rows[1]["decision"]["reason"], "contract_policy");
    assert_eq!(rows[1]["guardrails"]["state"], "blocked");
    assert_eq!(rows[1]["guardrails"]["exit_code"], 4);

    let _ = fs::remove_file(&audit_path);
    let _ = fs::remove_file(&policy_path);
    let _ = fs::remove_dir_all(&policy_dir);
}

#[test]
fn api_x402_stellar_intent_plan_expired_challenge_blocks_finalize() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let audit_path =
        std::env::temp_dir().join(format!("nc_x402_stellar_audit_expired_{port}.jsonl"));
    let _ = fs::remove_file(&audit_path);
    let audit_path_s = audit_path.to_string_lossy().to_string();
    let _server = spawn_server(
        port,
        &[
            ("NC_X402_STELLAR_TTL_SECS", "0"),
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.0
    })
    .to_string();

    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 402);
    let signature = format!("paid:{}", payment_challenge_id(&resp_body));

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 402);
    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "expired", "blocked", "not_run");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["error"], "payment_expired");
    assert_eq!(resp["payment"]["state"], "expired");
    assert_eq!(resp["decision"]["status"], "blocked");
    assert_eq!(resp["decision"]["reason"], "payment_expired");
    assert_eq!(resp["guardrails"]["state"], "not_run");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("x402: expired challenge=")),
        "expected expired x402 log"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[1]["event"], "payment_expired");
    assert_eq!(rows[1]["payment"]["state"], "expired");
    assert_eq!(rows[1]["decision"]["status"], "blocked");
    assert_eq!(rows[1]["guardrails"]["state"], "not_run");

    let _ = fs::remove_file(&audit_path);
}

#[test]
fn api_stellar_intent_plan_rejects_client_model_path() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let _server = spawn_server(port, &[]);
    wait_for_listen(addr, Duration::from_secs(3));

    let body = json!({
        "model_path": "../../outside/model.onnx",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.00
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/stellar/intent-plan", &body);
    assert_eq!(status, 200);

    let resp: serde_json::Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["blocked"], true);
    assert_eq!(resp["exit_code"], 2);
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or_default()
            .contains("model_path is not accepted"),
        "expected model_path rejection, got {resp_body}"
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("client model_path rejected")),
        "expected model_path rejection log"
    );
}

#[test]
fn api_x402_stellar_file_store_persists_challenge_and_replay_state() {
    let model = intent_stellar_model_path();
    if !model.exists() {
        eprintln!(
            "api_x402_stellar_file_store_persists_challenge_and_replay_state skipped: model not found at {}",
            model.display()
        );
        return;
    }

    let store_path = std::env::temp_dir().join("nc_x402_stellar_challenge_store_persist_test.json");
    let audit_path = std::env::temp_dir().join("nc_x402_stellar_audit_store_persist_test.jsonl");
    let _ = fs::remove_file(&store_path);
    let _ = fs::remove_file(&audit_path);
    let store_path_s = store_path.to_string_lossy().to_string();
    let audit_path_s = audit_path.to_string_lossy().to_string();

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.0
    })
    .to_string();

    let port1 = find_free_port();
    let addr1: SocketAddr = format!("127.0.0.1:{port1}").parse().unwrap();
    let server1 = spawn_server(
        port1,
        &[
            ("NC_X402_STELLAR_STORE_PATH", store_path_s.as_str()),
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
        ],
    );
    wait_for_listen(addr1, Duration::from_secs(3));

    let (status, resp_body) = http_post_json(addr1, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 402);
    let challenge_id = payment_challenge_id(&resp_body);
    drop(server1);
    thread::sleep(Duration::from_millis(100));

    let port2 = find_free_port();
    let addr2: SocketAddr = format!("127.0.0.1:{port2}").parse().unwrap();
    let server2 = spawn_server(
        port2,
        &[
            ("NC_X402_STELLAR_STORE_PATH", store_path_s.as_str()),
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
        ],
    );
    wait_for_listen(addr2, Duration::from_secs(3));

    let signature = format!("paid:{challenge_id}");
    let (status, resp_body) = http_post_json_with_headers(
        addr2,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "finalized", "approved", "passed");
    assert_eq!(resp["payment"]["state"], "finalized");
    assert_eq!(resp["payment"]["challenge_id"], challenge_id);
    assert_eq!(resp["decision"]["status"], "approved");
    drop(server2);
    thread::sleep(Duration::from_millis(100));

    let port3 = find_free_port();
    let addr3: SocketAddr = format!("127.0.0.1:{port3}").parse().unwrap();
    let server3 = spawn_server(
        port3,
        &[
            ("NC_X402_STELLAR_STORE_PATH", store_path_s.as_str()),
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
        ],
    );
    wait_for_listen(addr3, Duration::from_secs(3));

    let (status, resp_body) = http_post_json_with_headers(
        addr3,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 409);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "replay_blocked", "blocked", "not_run");
    assert_eq!(resp["error"], "payment_replay_blocked");
    assert_eq!(resp["payment"]["state"], "replay_blocked");
    assert_eq!(resp["decision"]["status"], "blocked");

    let store_raw = fs::read_to_string(&store_path).expect("read challenge store");
    assert!(
        !store_raw.contains("PAYMENT-SIGNATURE") && !store_raw.contains("paid:"),
        "challenge store must not persist raw payment signature material"
    );
    assert!(
        store_raw.contains("used_challenges"),
        "expected persisted idempotency state"
    );

    let audit_raw = fs::read_to_string(&audit_path).expect("read audit jsonl");
    assert!(
        !audit_raw.contains("PAYMENT-SIGNATURE") && !audit_raw.contains("paid:"),
        "audit rows must not leak raw payment signature material"
    );
    let rows = read_jsonl(&audit_path);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["event"], "payment_required");
    assert_eq!(rows[1]["event"], "approved");
    assert_eq!(rows[2]["event"], "payment_replay_blocked");

    drop(server3);
    let _ = fs::remove_file(&store_path);
    let _ = fs::remove_file(&audit_path);
}

#[test]
fn api_x402_stellar_mock_verifier_is_fenced_in_production_mode() {
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let _server = spawn_server(
        port,
        &[
            ("NC_ENV", "production"),
            ("NC_X402_STELLAR_VERIFIER", "mock"),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 500);

    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "state_unavailable", "blocked", "not_run");
    assert_eq!(resp["error"], "x402_state_unavailable");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("mock x402 verifier is disabled in production")),
        "expected production mock verifier fence log"
    );
}

#[test]
fn api_x402_stellar_facilitator_mode_emits_v2_challenge_and_remains_verify_only() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store_path = temp.path().join("x402-store.json");
    let audit_path = temp.path().join("x402-audit.jsonl");
    let store_path_s = store_path.to_string_lossy().to_string();
    let audit_path_s = audit_path.to_string_lossy().to_string();
    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let _server = spawn_server(
        port,
        &[
            ("NC_X402_STELLAR_VERIFIER", "facilitator"),
            (
                "NC_X402_FACILITATOR_ENDPOINT",
                "https://channels.openzeppelin.com/x402/testnet",
            ),
            (
                "NC_X402_FACILITATOR_RESOURCE_URL",
                "https://stellarzerolab.com/api/x402/stellar/intent-plan",
            ),
            ("NC_X402_STELLAR_NETWORK", "stellar:testnet"),
            (
                "NC_X402_STELLAR_ASSET",
                "CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA",
            ),
            ("NC_X402_STELLAR_AMOUNT", "10000"),
            (
                "NC_X402_STELLAR_RECEIVER",
                "GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF",
            ),
            ("NC_X402_STELLAR_STORE_PATH", store_path_s.as_str()),
            ("NC_X402_STELLAR_AUDIT_PATH", audit_path_s.as_str()),
        ],
    );
    wait_for_listen(addr, Duration::from_secs(30));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.0
    })
    .to_string();
    let (status, response_headers, resp_body) =
        http_post_json_with_response_headers(addr, "/api/x402/stellar/intent-plan", &body, &[]);
    assert_eq!(status, 402);

    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "payment_required", "not_evaluated", "not_run");
    assert_eq!(resp["error"], "payment_required");
    assert_eq!(resp["underlying_action_submit_allowed"], false);
    assert!(resp["mock_signature"].is_null());
    let encoded_required = response_headers
        .lines()
        .find_map(|line| {
            line.split_once(':').and_then(|(name, value)| {
                name.eq_ignore_ascii_case("payment-required")
                    .then(|| value.trim().to_string())
            })
        })
        .expect("PAYMENT-REQUIRED response header");
    let decoded_required: Value = serde_json::from_slice(
        &BASE64_STANDARD
            .decode(encoded_required)
            .expect("base64 PAYMENT-REQUIRED"),
    )
    .expect("payment required json");
    assert_eq!(decoded_required, resp["payment_required"]);
    assert_eq!(decoded_required["x402Version"], 2);
    assert_eq!(decoded_required["accepts"][0]["network"], "stellar:testnet");
    assert_eq!(
        decoded_required["accepts"][0]["extra"]["neurochainChallengeId"],
        resp["challenge_id"]
    );
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_verifier: facilitator"),
        "expected explicit facilitator verifier identity"
    );
    assert!(
        logs.iter().filter_map(|v| v.as_str()).any(|log| {
            log == "x402_facilitator_boundary: facilitator_verify_only_pending_settlement"
        }),
        "expected explicit facilitator verify-only boundary"
    );
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_store: file"),
        "expected persistent facilitator challenge store"
    );

    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", "paid:mock-proof-must-not-pass")],
    );
    assert_eq!(status, 402);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "invalid", "blocked", "not_run");
    assert_eq!(resp["error"], "invalid_payment");
    assert_eq!(resp["underlying_action_submit_allowed"], false);
    assert!(
        resp["logs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .any(|log| log == "x402_verifier: facilitator"),
        "facilitator mode must not interpret mock proof as a real payment"
    );

    let payment_payload = json!({
        "x402Version": 2,
        "accepted": decoded_required["accepts"][0],
        "payload": { "transaction": "offline-fixture-xdr" },
        "resource": decoded_required["resource"],
        "extensions": {}
    });
    let signature = BASE64_STANDARD.encode(serde_json::to_vec(&payment_payload).unwrap());
    let (status, resp_body) = http_post_json_with_headers(
        addr,
        "/api/x402/stellar/intent-plan",
        &body,
        &[("PAYMENT-SIGNATURE", signature.as_str())],
    );
    assert_eq!(status, 500);
    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "state_unavailable", "blocked", "not_run");
    assert_eq!(resp["error"], "x402_state_unavailable");
    assert_eq!(resp["underlying_action_submit_allowed"], false);
    assert!(
        resp["logs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|log| log.contains("facilitator_configuration_invalid")),
        "missing runtime credential must fail before a network verify"
    );

    let stored: Value = serde_json::from_str(&fs::read_to_string(&store_path).unwrap()).unwrap();
    assert!(stored["challenges"]
        .as_object()
        .unwrap()
        .values()
        .all(|challenge| challenge["finalized"] == false));
    let audit_raw = fs::read_to_string(&audit_path).unwrap();
    assert!(audit_raw.contains("payment_required"));
    assert!(audit_raw.contains("invalid_payment"));
    assert!(!audit_raw.contains("PAYMENT-SIGNATURE"));
    assert!(!audit_raw.contains("paid:mock-proof-must-not-pass"));
    assert!(!audit_raw.contains(&signature));
}

#[test]
fn api_x402_stellar_configured_store_load_failure_fails_closed() {
    let store_path = std::env::temp_dir().join("nc_x402_stellar_unreadable_store_dir");
    let _ = fs::remove_file(&store_path);
    let _ = fs::create_dir_all(&store_path);
    let store_path_s = store_path.to_string_lossy().to_string();

    let port = find_free_port();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let _server = spawn_server(
        port,
        &[("NC_X402_STELLAR_STORE_PATH", store_path_s.as_str())],
    );
    wait_for_listen(addr, Duration::from_secs(3));

    let body = json!({
        "model": "intent_stellar",
        "prompt": "Check balance for GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX asset XLM",
        "threshold": 0.0
    })
    .to_string();
    let (status, resp_body) = http_post_json(addr, "/api/x402/stellar/intent-plan", &body);
    assert_eq!(status, 500);

    let resp: Value = serde_json::from_str(&resp_body).expect("json parse");
    assert_x402_response_contract(&resp, "state_unavailable", "blocked", "not_run");
    assert_eq!(resp["error"], "x402_state_unavailable");
    let logs = resp["logs"].as_array().cloned().unwrap_or_default();
    assert!(
        logs.iter()
            .filter_map(|v| v.as_str())
            .any(|log| log.contains("challenge store create failed")),
        "expected fail-closed store log"
    );

    let _ = fs::remove_dir_all(&store_path);
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
