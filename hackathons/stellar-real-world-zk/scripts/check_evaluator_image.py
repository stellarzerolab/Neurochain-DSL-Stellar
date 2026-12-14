#!/usr/bin/env python3
"""Check a statically built evaluator program against the bundled proof fixtures."""

import argparse
import json
from pathlib import Path
import re
import subprocess


FIXTURES = (
    "groth16_approved.json",
    "groth16_requires_approval.json",
    "groth16_blocked_exit_3.json",
)


def image_id(value):
    if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value):
        raise ValueError("Expected a 32-byte lowercase hex evaluator image ID.")
    return value


def run_r0vm(executable, *args):
    return subprocess.run(
        [executable, *args],
        capture_output=True,
        check=True,
        text=True,
        timeout=30,
    ).stdout.strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("program", type=Path, help="Combined guest program (.bin) from risc0-build")
    parser.add_argument("--r0vm", default="r0vm", help="Path to the local r0vm 3.1.0 executable")
    args = parser.parse_args()

    try:
        program = args.program.resolve(strict=True)
        if not program.is_file():
            raise ValueError("The evaluator program must be a regular file.")
        if run_r0vm(args.r0vm, "--version") != "risc0-r0vm 3.1.0":
            raise ValueError("Expected r0vm 3.1.0.")

        fixtures = Path(__file__).resolve().parents[1] / "fixtures"
        fixture_ids = [
            image_id(json.loads((fixtures / name).read_bytes())["image_id_hex"])
            for name in FIXTURES
        ]
        if len(set(fixture_ids)) != 1:
            raise ValueError("Bundled Groth16 fixtures disagree on the evaluator image ID.")

        expected = fixture_ids[0]
        actual = image_id(run_r0vm(args.r0vm, "--elf", str(program), "--id"))
        if actual != expected:
            raise ValueError(f"Evaluator image ID mismatch: expected {expected}, got {actual}.")
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Evaluator image check failed: {error}\n")

    print(f"Evaluator image ID {actual} matches all {len(FIXTURES)} bundled Groth16 fixtures.")


if __name__ == "__main__":
    main()
