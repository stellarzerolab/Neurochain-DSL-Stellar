#!/usr/bin/env python3
"""Append one independently prepared public Testnet slot atomically."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile


MANIFEST = Path("/opt/neurochain-full-orbit/live-config/slots.json")
HEX64 = re.compile(r"[0-9a-f]{64}")


def validate_slot(slot):
    assert set(slot) == {"payer", "payerSalt", "validUntil", "proof"}
    assert re.fullmatch(r"C[A-Z2-7]{55}", slot["payer"])
    assert HEX64.fullmatch(slot["payerSalt"])
    assert type(slot["validUntil"]) is int and 0 < slot["validUntil"] <= 0xffffffff
    proof = slot["proof"]
    assert set(proof) == {"schema_version", "seal_hex", "image_id_hex", "journal_hex", "journal_digest_hex"}
    assert proof["schema_version"] == 1
    assert re.fullmatch(r"e71e6620[0-9a-f]{512}", proof["seal_hex"])
    assert HEX64.fullmatch(proof["image_id_hex"])
    assert re.fullmatch(r"[0-9a-f]{328}", proof["journal_hex"])
    assert hashlib.sha256(bytes.fromhex(proof["journal_hex"])).hexdigest() == proof["journal_digest_hex"]


def append_slot(path, slot):
    validate_slot(slot)
    with path.with_name("manifest.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        assert path.is_file() and not path.is_symlink()
        original = path.stat()
        manifest = json.loads(path.read_text())
        assert manifest["schemaVersion"] == 1
        assert manifest["network"] == "stellar:testnet"
        assert manifest["maximumFee"] == 150000
        existing = [item for item in manifest["slots"] if item["payer"] == slot["payer"]]
        if existing:
            assert existing == [slot], "conflicting payer record"
            return "already_present"
        manifest["slots"].append(slot)
        fd, name = tempfile.mkstemp(prefix=".slots-", dir=path.parent)
        try:
            with os.fdopen(fd, "w") as output:
                os.fchmod(output.fileno(), original.st_mode & 0o777)
                os.fchown(output.fileno(), original.st_uid, original.st_gid)
                json.dump(manifest, output, indent=2)
                output.write("\n")
                output.flush()
                os.fsync(output.fileno())
            os.replace(name, path)
            directory = os.open(path.parent, os.O_DIRECTORY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            if os.path.exists(name):
                os.unlink(name)
        return "added"


if __name__ == "__main__":
    payload = sys.stdin.buffer.read(16385)
    assert 0 < len(payload) <= 16384, "invalid slot payload length"
    print(append_slot(MANIFEST, json.loads(payload)))
