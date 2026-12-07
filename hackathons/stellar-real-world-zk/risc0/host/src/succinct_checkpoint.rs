use super::*;
use neurochain_zk_guardrail_contract::{audit_nullifier_preimage, PublicJournal};
use std::process::Command;

#[derive(Deserialize)]
struct PublicGroth16Baseline {
    seal_hex: String,
    journal_hex: String,
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = env::temp_dir().join(format!("neurochain-succinct-{}", std::process::id()));
        fs::create_dir(&path).expect("create a fresh scratch directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for name in ["guest.elf", "input.bin", "receipt.bin"] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
#[ignore = "requires the installed RISC Zero 3.0.5 local prover"]
fn succinct_receipt_checkpoint() {
    let scratch = Scratch::new();
    let elf_path = scratch.0.join("guest.elf");
    let input_path = scratch.0.join("input.bin");
    let receipt_path = scratch.0.join("receipt.bin");
    let method_id = Digest::from(NEUROCHAIN_ZK_RISC0_GUEST_ID);
    let image_id = digest_bytes(method_id);
    let input = proof_input(Scenario::Approved, image_id);
    let words = risc0_zkvm::serde::to_vec(&input).expect("encode the existing public scenario");
    let input_bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    fs::write(&elf_path, NEUROCHAIN_ZK_RISC0_GUEST_ELF).expect("write scratch ELF");
    fs::write(&input_path, input_bytes).expect("write scratch fixture input");

    let mut prover = Command::new("r0vm");
    prover
        .env_clear()
        .env("PATH", env::var_os("PATH").expect("configured prover PATH"))
        .env("RISC0_DEV_MODE", "0");
    let version = prover
        .arg("--version")
        .output()
        .expect("run the installed r0vm binary");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        "risc0-r0vm 3.0.5"
    );

    let start = std::time::Instant::now();
    let result = Command::new("r0vm")
        .env_clear()
        .env("PATH", env::var_os("PATH").expect("configured prover PATH"))
        .env("RISC0_DEV_MODE", "0")
        .arg("--elf")
        .arg(&elf_path)
        .arg("--initial-input")
        .arg(&input_path)
        .arg("--receipt-kind")
        .arg("succinct")
        .arg("--receipt")
        .arg(&receipt_path)
        .output()
        .expect("run the standalone file-mode prover");
    assert!(
        result.status.success(),
        "r0vm failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let proving_elapsed = start.elapsed();

    let bytes = fs::read(&receipt_path).expect("read the local receipt");
    let receipt: Receipt = bincode::deserialize(&bytes).expect("decode the local receipt");
    let InnerReceipt::Succinct(succinct) = &receipt.inner else {
        panic!("expected an unwrapped STARK receipt");
    };
    let start = std::time::Instant::now();
    receipt
        .verify(method_id)
        .expect("verify the same guest image");
    let verification_elapsed = start.elapsed();
    assert!(receipt.verify(Digest::from([0u8; 32])).is_err());
    let mut altered = receipt.clone();
    altered.journal.bytes[0] ^= 1;
    assert!(altered.verify(method_id).is_err());
    assert!(encode_stellar_seal(&receipt).is_err());

    let baseline: PublicGroth16Baseline =
        serde_json::from_str(include_str!("../../../fixtures/groth16_approved.json"))
            .expect("read the checked-in Groth16 baseline");
    let mut expected = PublicJournal::decode(
        &hex::decode(&baseline.journal_hex).expect("decode the baseline journal"),
    )
    .expect("load the approved public journal");
    let same_image = expected.evaluator_image_id == image_id;
    if !same_image {
        expected.evaluator_image_id = image_id;
        expected.audit_nullifier = Sha256::digest(audit_nullifier_preimage(
            &image_id,
            &expected.action_plan_hash,
            &expected.policy_commitment,
            &input.audit_nonce,
        ))
        .into();
    }
    let journal_bytes = receipt.journal.bytes.as_slice();
    assert_eq!(
        journal_bytes,
        expected
            .encode()
            .expect("encode the expected public journal")
    );
    let verifier = RealReceiptVerifier {
        method_id,
        image_id_bytes: image_id,
    };
    let envelope = || AttestationEnvelope {
        journal_bytes,
        proof: &bytes,
    };
    let mut nullifiers = InMemoryNullifiers::default();
    let accepted = verify_and_consume(image_id, envelope(), &verifier, &mut nullifiers)
        .expect("local boundary must accept the proof once");
    assert_eq!(
        accepted.next_step(),
        ContractNextStep::EligibleForSeparateApprovalFlow
    );
    let replay = verify_and_consume(image_id, envelope(), &verifier, &mut nullifiers)
        .expect_err("the local nullifier store must reject replay");
    assert_eq!(replay.reason_code, ReasonCode::Replay);
    assert_eq!(replay.exit_code, ExitCode::ContractPolicy);

    println!(
        "receipt_bytes={} stark_seal_bytes={} groth16_seal_bytes={} journal_bytes={} \
         fixture_image_matches={} prove_ms={} verify_ms={}",
        bytes.len(),
        succinct.seal.len() * size_of::<u32>(),
        baseline.seal_hex.len() / 2,
        journal_bytes.len(),
        same_image,
        proving_elapsed.as_millis(),
        verification_elapsed.as_millis(),
    );
}
