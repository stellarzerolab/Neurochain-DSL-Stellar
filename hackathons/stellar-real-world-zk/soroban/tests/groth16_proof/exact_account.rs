use soroban_sdk::{
    symbol_short,
    testutils::{
        Address as _, EnvTestConfig, Events as _, Ledger as _, MockAuth, MockAuthInvoke, Register,
    },
    token::{StellarAssetClient, TokenClient},
    xdr::{self, WriteXdr},
    Address, Bytes, BytesN, Env, IntoVal, TryFromVal, Vec,
};

use super::{
    add_fixture_trustline, decode_digest, decode_hex, Groth16Fixture, AMOUNT, PLAN_CONTRACT,
    RECIPIENT, UNITS,
};

#[path = "exact_account_contract.rs"]
mod exact_account_contract;

use exact_account_contract::{ExactAccount, ExactAccountClient, ExactApproval, ProofEvidence};

#[test]
fn direct_token_transfer_checks_proof_and_consumes_owner_approval_atomically() {
    run_exact_transfer(
        super::RiscZeroGroth16Verifier,
        super::RiscZeroVerifierRouter,
        super::NeuroChainZkGuardrail,
        ExactAccount,
        None,
    );
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_through_wasm_measures_resources() {
    run_wasm_transfer(WasmTtl::Initial);
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_through_wasm_after_ttl_extension_measures_resources() {
    run_wasm_transfer(WasmTtl::Preextended);
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_ttl_baseline() {
    run_wasm_transfer(WasmTtl::Experiment(TtlExperiment::BaselineAged));
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_ttl_experiment() {
    run_wasm_transfer(WasmTtl::Experiment(TtlExperiment::HalfAged));
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_ttl_above_threshold() {
    run_wasm_transfer(WasmTtl::Experiment(TtlExperiment::HalfAbove));
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_ttl_at_threshold() {
    run_wasm_transfer(WasmTtl::Experiment(TtlExperiment::HalfAt));
}

#[test]
#[ignore = "requires locally built Soroban WASM binaries"]
fn direct_token_transfer_after_separate_ttl_maintenance() {
    run_wasm_transfer(WasmTtl::Experiment(TtlExperiment::HalfMaintained));
}

#[derive(Clone, Copy)]
enum WasmTtl {
    Initial,
    Preextended,
    Experiment(TtlExperiment),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TtlExperiment {
    BaselineAged,
    HalfAged,
    HalfAbove,
    HalfAt,
    HalfMaintained,
}

impl TtlExperiment {
    fn starting_ttl(self, max_ttl: u32) -> u32 {
        match self {
            // Same shortfall observed on Testnet on 2026-12-18.
            Self::BaselineAged | Self::HalfAged => max_ttl - 25_326,
            Self::HalfAbove => max_ttl / 2 + 1,
            Self::HalfAt => max_ttl / 2,
            Self::HalfMaintained => max_ttl * 3 / 5,
        }
    }

    fn expects_renewal(self) -> bool {
        matches!(self, Self::BaselineAged | Self::HalfAt)
    }

    fn payment_start_ttl(self, max_ttl: u32) -> u32 {
        if self == Self::HalfMaintained {
            max_ttl * 4 / 5
        } else {
            self.starting_ttl(max_ttl)
        }
    }
}

fn attestation_ttls(
    snapshot: &soroban_ledger_snapshot::LedgerSnapshot,
    guardrail: &Address,
) -> (u32, u32) {
    let address: xdr::ScAddress = guardrail.into();
    let (instance_ttl, hash) = snapshot
        .ledger_entries
        .iter()
        .find_map(|(key, (entry, live_until))| {
            let xdr::LedgerKey::ContractData(data) = key.as_ref() else {
                return None;
            };
            if data.contract != address || data.key != xdr::ScVal::LedgerKeyContractInstance {
                return None;
            }
            let xdr::LedgerEntryData::ContractData(data) = &entry.data else {
                panic!("expected attestation contract data")
            };
            let xdr::ScVal::ContractInstance(instance) = &data.val else {
                panic!("expected attestation instance")
            };
            let xdr::ContractExecutable::Wasm(hash) = &instance.executable else {
                panic!("expected WASM attestation")
            };
            Some((live_until.unwrap() - snapshot.sequence_number, hash))
        })
        .expect("attestation instance");
    let code_ttl = snapshot
        .ledger_entries
        .iter()
        .find_map(|(key, (_, live_until))| {
            let xdr::LedgerKey::ContractCode(code) = key.as_ref() else {
                return None;
            };
            (code.hash == *hash).then(|| live_until.unwrap() - snapshot.sequence_number)
        })
        .expect("attestation code");
    (instance_ttl, code_ttl)
}

fn run_wasm_transfer(ttl: WasmTtl) {
    let path = std::path::PathBuf::from(
        std::env::var_os("NEUROCHAIN_SOROBAN_PILOT_WASM_DIR")
            .expect("set NEUROCHAIN_SOROBAN_PILOT_WASM_DIR to the local build output"),
    );
    let verifier = std::fs::read(path.join("groth16_verifier.wasm")).expect("verifier WASM");
    let router = std::fs::read(path.join("risc0_router.wasm")).expect("router WASM");
    let attestation_file = if matches!(ttl, WasmTtl::Experiment(TtlExperiment::BaselineAged)) {
        "neurochain_zk_guardrail_soroban_ttl_baseline.wasm"
    } else {
        "neurochain_zk_guardrail_soroban.wasm"
    };
    let attestation = std::fs::read(path.join(attestation_file)).expect("attestation WASM");
    let account =
        std::fs::read(path.join("soroban_exact_test_account.wasm")).expect("account WASM");
    run_exact_transfer(
        verifier.as_slice(),
        router.as_slice(),
        attestation.as_slice(),
        account.as_slice(),
        Some(ttl),
    );
}

fn run_exact_transfer(
    verifier: impl Register,
    router: impl Register,
    attestation: impl Register,
    exact_account: impl Register,
    wasm_ttl: Option<WasmTtl>,
) {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    let network_id = env.crypto().sha256(&Bytes::from_slice(
        &env,
        b"Test SDF Network ; September 2015",
    ));
    env.ledger().set_network_id(network_id.to_array());
    env.ledger().set_sequence_number(10_000);
    let experiment = match wasm_ttl {
        Some(WasmTtl::Experiment(scenario)) => Some(scenario),
        _ => None,
    };
    if experiment.is_some() {
        // TTL settings recorded on Testnet on 2026-12-18. CPU and fee
        // metering still use the locked SDK's local model.
        env.ledger().set_max_entry_ttl(3_110_400);
        env.ledger().set_min_persistent_entry_ttl(120_960);
        env.ledger().set_min_temp_entry_ttl(720);
    }
    let fixture: Groth16Fixture = serde_json::from_str(include_str!(
        "../../../fixtures/groth16_soroban_transfer.json"
    ))
    .unwrap();
    let journal_raw = decode_hex(&fixture.journal_hex);
    let journal = neurochain_zk_guardrail_contract::PublicJournal::decode(&journal_raw).unwrap();
    let verifier_id = env.register(verifier, ());
    let router_owner = Address::generate(&env);
    let router_id = env.register(router, (&router_owner,));
    super::RiscZeroVerifierRouterClient::new(&env, &router_id)
        .mock_auths(&[MockAuth {
            address: &router_owner,
            invoke: &MockAuthInvoke {
                contract: &router_id,
                fn_name: "add_verifier",
                args: (
                    BytesN::from_array(&env, &super::super::CURRENT_SELECTOR),
                    &verifier_id,
                )
                    .into_val(&env),
                sub_invokes: &[],
            },
        }])
        .add_verifier(
            &BytesN::from_array(&env, &super::super::CURRENT_SELECTOR),
            &verifier_id,
        );
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let guardrail = super::register_guardrail_contract(
        &env,
        attestation,
        router_id.clone(),
        image_id.clone(),
        &journal,
    );

    let payer = Address::from_str(&env, PLAN_CONTRACT);
    let recipient = Address::from_str(&env, RECIPIENT);
    let owner = Address::generate(&env);
    let admin = Address::generate(&env);
    let asset = env.register_stellar_asset_contract_v2(admin.clone());
    add_fixture_trustline(&env, &asset, &recipient);
    let token_id = asset.address();
    let account = env.register_at(&payer, exact_account, (&owner, &guardrail));
    let account = ExactAccountClient::new(&env, &account);
    let token = TokenClient::new(&env, &token_id);
    let amount = i128::from(AMOUNT);
    let valid_until = env.ledger().sequence() + 10;

    let approval_used = || {
        env.as_contract(&payer, || {
            env.storage()
                .persistent()
                .get::<_, ExactApproval>(&symbol_short!("approval"))
                .map(|approval| approval.used)
        })
    };
    let state = || {
        (
            token.balance(&payer),
            token.balance(&recipient),
            approval_used(),
        )
    };
    let seal = decode_hex(&fixture.seal_hex);
    let mut invalid_seal = seal.clone();
    invalid_seal[10] ^= 1;
    let authorization = |nonce, transfer_amount, seal: &[u8]| {
        // Supply a Soroban address-authorization entry with public proof
        // evidence. No payer mock auth or cryptographic signing is used.
        let args: Vec<soroban_sdk::Val> = (&payer, &recipient, transfer_amount).into_val(&env);
        let evidence = ProofEvidence {
            seal: Bytes::from_slice(&env, seal),
            journal: Bytes::from_slice(&env, &journal_raw),
        };
        let evidence_val: soroban_sdk::Val = evidence.into_val(&env);
        xdr::SorobanAuthorizationEntry {
            credentials: xdr::SorobanCredentials::Address(xdr::SorobanAddressCredentials {
                address: (&payer).into(),
                nonce,
                signature_expiration_ledger: valid_until,
                signature: xdr::ScVal::try_from_val(&env, &evidence_val).unwrap(),
            }),
            root_invocation: MockAuthInvoke {
                contract: &token_id,
                fn_name: "transfer",
                args,
                sub_invokes: &[],
            }
            .into(),
        }
    };
    let transfer = |nonce, transfer_amount, seal: &[u8]| {
        token
            .set_auths(&[authorization(nonce, transfer_amount, seal)])
            .try_transfer(&payer, &recipient, &transfer_amount)
    };

    assert!(transfer(1, amount, &seal).is_err());
    assert_eq!(state(), (0, 0, None));
    assert!(account
        .try_approve(&token_id, &recipient, &AMOUNT, &valid_until)
        .is_err());
    account
        .mock_auths(&[MockAuth {
            address: &owner,
            invoke: &MockAuthInvoke {
                contract: &payer,
                fn_name: "approve",
                args: (&token_id, &recipient, AMOUNT, valid_until).into_val(&env),
                sub_invokes: &[],
            },
        }])
        .approve(&token_id, &recipient, &AMOUNT, &valid_until);

    // The pinned Stellar Asset Contract returns BalanceError (10) after
    // require_auth. The host rolls back the used marker with that failure.
    assert_eq!(
        transfer(2, amount, &seal),
        Err(Ok(soroban_sdk::Error::from_contract_error(10)))
    );
    assert_eq!(state(), (0, 0, Some(false)));
    let funded = 12 * i128::from(UNITS);
    StellarAssetClient::new(&env, &token_id)
        .mock_auths(&[MockAuth {
            address: &admin,
            invoke: &MockAuthInvoke {
                contract: &token_id,
                fn_name: "mint",
                args: (&payer, funded).into_val(&env),
                sub_invokes: &[],
            },
        }])
        .mint(&payer, &funded);

    if let Some(scenario) = experiment {
        // Prepare the same non-attestation verifier state for all cases.
        let digest: BytesN<32> = env
            .crypto()
            .sha256(&Bytes::from_slice(&env, &journal_raw))
            .into();
        super::RiscZeroVerifierRouterClient::new(&env, &router_id).verify(
            &Bytes::from_slice(&env, &seal),
            &image_id,
            &digest,
        );
        let start = scenario.starting_ttl(env.storage().max_ttl());
        env.as_contract(&guardrail, || {
            env.storage().instance().extend_ttl(start, start)
        });
        assert_eq!(
            attestation_ttls(&env.to_ledger_snapshot(), &guardrail),
            (start, start)
        );
    }
    let ttl_before_invalid =
        experiment.map(|_| attestation_ttls(&env.to_ledger_snapshot(), &guardrail));
    assert!(transfer(3, amount + 1, &seal).is_err());
    assert!(transfer(4, amount, &invalid_seal).is_err());
    assert_eq!(state(), (funded, 0, Some(false)));
    if let Some(expected) = ttl_before_invalid {
        assert_eq!(
            attestation_ttls(&env.to_ledger_snapshot(), &guardrail),
            expected
        );
    }
    if matches!(wasm_ttl, Some(WasmTtl::Preextended)) {
        // Warm the already deployed verifier state with an ordinary
        // verification call. The exact account's approval remains unused.
        super::NeuroChainZkGuardrailClient::new(&env, &guardrail).verify(
            &Bytes::from_slice(&env, &seal),
            &Bytes::from_slice(&env, &journal_raw),
        );
        assert_eq!(state(), (funded, 0, Some(false)));
    }
    let maintenance = if experiment == Some(TtlExperiment::HalfMaintained) {
        let max_ttl = env.storage().max_ttl();
        let target = max_ttl * 4 / 5;
        let before = attestation_ttls(&env.to_ledger_snapshot(), &guardrail);
        // Model the separate footprint renewal with SDK test utilities.
        // This touches the attestation instance and code, before payment.
        env.as_contract(&guardrail, || {
            env.storage().instance().extend_ttl(target, target)
        });
        let meter = env.cost_estimate();
        let resources = meter.resources();
        let fee = meter.fee();
        let after = attestation_ttls(&env.to_ledger_snapshot(), &guardrail);
        assert_eq!(before, (max_ttl * 3 / 5, max_ttl * 3 / 5));
        assert_eq!(after, (target, target));
        assert!(fee.persistent_entry_rent > 0);
        assert_eq!(resources.persistent_entry_rent_bumps, 2);
        assert_eq!(state(), (funded, 0, Some(false)));
        Some(serde_json::json!({
            "ledger": env.ledger().sequence(),
            "maxTtl": max_ttl,
            "instanceBefore": before.0,
            "codeBefore": before.1,
            "instanceAfter": after.0,
            "codeAfter": after.1,
            "instructions": resources.instructions,
            "persistentRentStroops": fee.persistent_entry_rent,
            "resourceFeeStroops": fee.total,
        }))
    } else {
        None
    };
    let before = env.events().all().events().len();
    let ledger_before = wasm_ttl.map(|_| env.to_ledger_snapshot());
    assert_eq!(transfer(5, amount, &seal), Ok(Ok(())));
    let wasm_cost = ledger_before.map(|before_snapshot| {
        // Read the successful transfer's meter before the next host invocation.
        let meter = env.cost_estimate();
        let resources = meter.resources();
        let fee = meter.fee();
        let after_snapshot = env.to_ledger_snapshot();
        let ttl_result = experiment.map(|scenario| {
            let max_ttl = env.storage().max_ttl();
            let before = attestation_ttls(&before_snapshot, &guardrail);
            let after = attestation_ttls(&after_snapshot, &guardrail);
            let initial = scenario.payment_start_ttl(max_ttl);
            let target = if scenario.expects_renewal() { max_ttl } else { initial };
            assert_eq!(before, (initial, initial));
            assert_eq!(after, (target, target));
            serde_json::json!({
                "instanceBefore": before.0,
                "codeBefore": before.1,
                "instanceAfter": after.0,
                "codeAfter": after.1,
                "maxTtl": max_ttl,
                "threshold": if scenario == TtlExperiment::BaselineAged { max_ttl } else { max_ttl / 2 },
            })
        });
        let before_entries: std::collections::BTreeMap<_, _> =
            before_snapshot.ledger_entries.into_iter().collect();
        let persistent_ttl_extensions = after_snapshot
            .ledger_entries
            .iter()
            .filter(|(key, (_, ttl_after))| {
                let persistent = match key.as_ref() {
                    xdr::LedgerKey::ContractCode(_) => true,
                    xdr::LedgerKey::ContractData(data) => {
                        data.durability == xdr::ContractDataDurability::Persistent
                    }
                    _ => false,
                };
                persistent
                    && before_entries
                        .get(key)
                        .is_some_and(|(_, ttl_before)| ttl_after > ttl_before)
            })
            .count();
        if let Some(scenario) = experiment {
            assert_eq!(persistent_ttl_extensions, if scenario.expects_renewal() { 2 } else { 0 });
            assert_eq!(fee.persistent_entry_rent > 0, scenario.expects_renewal());
        } else if matches!(wasm_ttl, Some(WasmTtl::Preextended)) {
            assert_eq!(persistent_ttl_extensions, 0);
            assert_eq!(fee.persistent_entry_rent, 0);
        } else {
            assert!(persistent_ttl_extensions > 0);
        }
        serde_json::json!({
            "instructions": resources.instructions,
            "memoryBytes": resources.mem_bytes,
            "diskReadEntries": resources.disk_read_entries,
            "memoryReadEntries": resources.memory_read_entries,
            "writeEntries": resources.write_entries,
            "diskReadBytes": resources.disk_read_bytes,
            "writeBytes": resources.write_bytes,
            "eventBytes": resources.contract_events_size_bytes,
            "instructionFeeStroops": fee.instructions,
            "persistentTtlExtensions": persistent_ttl_extensions,
            "persistentRentLedgerBytes": resources.persistent_rent_ledger_bytes,
            "temporaryRentLedgerBytes": resources.temporary_rent_ledger_bytes,
            "persistentRentStroops": fee.persistent_entry_rent,
            "temporaryRentStroops": fee.temporary_entry_rent,
            "resourceFeeStroops": fee.total,
            "attestationTtl": ttl_result,
        })
    });
    let events = env.events().all();
    let transfer_events = &events.events()[before..];
    assert!(!transfer_events.is_empty());
    assert_eq!(state(), (funded - amount, amount, Some(true)));
    assert!(transfer(6, amount, &seal).is_err());
    assert_eq!(state(), (funded - amount, amount, Some(true)));

    // The Node probe takes the actual successful auth and contract events
    // from this host. Fee and ledger responses are supplied separately.
    let diagnostic_events: std::vec::Vec<_> = transfer_events
        .iter()
        .map(|event| {
            xdr::DiagnosticEvent {
                in_successful_contract_call: true,
                event: event.clone(),
            }
            .to_xdr_base64(xdr::Limits::none())
            .unwrap()
        })
        .collect();
    let metadata = serde_json::json!({
        "auth": authorization(5, amount, &seal).to_xdr_base64(xdr::Limits::none()).unwrap(),
        "events": diagnostic_events,
        "ledger": env.ledger().sequence(),
        "networkId": hex::encode(env.ledger().network_id().to_array()),
        "assetSymbol": token.symbol().to_string(),
        "planHash": hex::encode(journal.action_plan_hash),
        "payerBalanceBefore": funded.to_string(),
        "payerBalanceAfter": (funded - amount).to_string(),
        "recipientBalanceAfter": amount.to_string(),
        "approvalUsed": approval_used(),
        "wasmCost": wasm_cost,
        "maintenanceCost": maintenance,
    });
    println!("OFFLINE_EXACT_HOST {metadata}");
}
