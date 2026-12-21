import concurrent.futures
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


spec = importlib.util.spec_from_file_location("pool_append", Path(__file__).with_name("full-orbit-pool-append.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def slot(letter):
    journal = bytes(164)
    return {
        "payer": "C" + letter * 55,
        "payerSalt": "ab" * 32,
        "validUntil": 123456,
        "proof": {
            "schema_version": 1,
            "seal_hex": "e71e6620" + "00" * 256,
            "image_id_hex": "11" * 32,
            "journal_hex": journal.hex(),
            "journal_digest_hex": hashlib.sha256(journal).hexdigest(),
        },
    }


class PoolAppendTest(unittest.TestCase):
    def test_append_is_idempotent_and_preserves_existing_slots(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "slots.json"
            original = {"schemaVersion": 1, "network": "stellar:testnet", "maximumFee": 150000, "slots": [slot("A")]}
            path.write_text(json.dumps(original))
            path.chmod(0o640)
            self.assertEqual(module.append_slot(path, slot("B")), "added")
            self.assertEqual(module.append_slot(path, slot("B")), "already_present")
            with self.assertRaises(AssertionError):
                module.append_slot(path, {**slot("B"), "validUntil": 123457})
            with concurrent.futures.ThreadPoolExecutor(max_workers=2) as executor:
                results = list(executor.map(lambda item: module.append_slot(path, item), [slot("C"), slot("D")]))
            self.assertEqual(results, ["added", "added"])
            updated = json.loads(path.read_text())
            self.assertEqual(updated["slots"][0], original["slots"][0])
            self.assertEqual({item["payer"] for item in updated["slots"]}, {slot(letter)["payer"] for letter in "ABCD"})
            self.assertEqual(path.stat().st_mode & 0o777, 0o640)
            corrupt = slot("E")
            corrupt["proof"]["journal_digest_hex"] = "0" * 64
            with self.assertRaises(AssertionError):
                module.append_slot(path, corrupt)
            self.assertEqual(json.loads(path.read_text()), updated)


if __name__ == "__main__":
    unittest.main()
