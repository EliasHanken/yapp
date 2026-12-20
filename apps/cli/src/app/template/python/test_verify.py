"""The verifier against the same vectors as the server and the Rust SDK
(apps/server/src/apps/signing.rs in the YAPP repository). Run: python3 -m unittest."""

import os
import stat
import tempfile
import unittest

from bot import secret, seconds_until
from verify import Seen, parse_event, sign, verify

NOW = 1_765_880_130
BODY = b'{"a":1}'
NEW = "v1=ef1334a9d5639a181b46acb9cb4b25eb33218ed552c8cee85938b01106d33558"
OLD = "v1=649a42398743f972641bb970bfb2050325e203f55279c6b59d3659efba7eed09"


class Verify(unittest.TestCase):
    def test_signatures_match_the_servers_vectors(self):
        self.assertEqual(sign("yapp_whsec_test", NOW, BODY), NEW)
        self.assertEqual(sign("yapp_whsec_old", NOW, BODY), OLD)

    def test_right_passes_and_wrong_stale_and_forged_fail(self):
        ts = str(NOW)
        self.assertIsNone(verify(ts, NEW, BODY, ["yapp_whsec_test"], NOW))
        self.assertIsNotNone(verify(ts, NEW, BODY, ["yapp_whsec_other"], NOW))
        self.assertIsNotNone(verify(ts, NEW, b'{"a":2}', ["yapp_whsec_test"], NOW))
        self.assertIsNotNone(verify(ts, NEW, BODY, ["yapp_whsec_test"], NOW + 301))
        self.assertIsNotNone(verify(None, NEW, BODY, ["yapp_whsec_test"], NOW))
        self.assertIsNotNone(verify("12x", NEW, BODY, ["yapp_whsec_test"], NOW))
        self.assertIsNotNone(verify("9" * 5000, NEW, BODY, ["yapp_whsec_test"], NOW))

    def test_during_a_rotation_either_secret_passes(self):
        both = NEW + "," + OLD
        ts = str(NOW)
        self.assertIsNone(verify(ts, both, BODY, ["yapp_whsec_test"], NOW))
        self.assertIsNone(verify(ts, both, BODY, ["yapp_whsec_old"], NOW))
        self.assertIsNone(verify(ts, OLD, BODY, ["yapp_whsec_test", "yapp_whsec_old"], NOW))
        self.assertIsNotNone(verify(ts, both, BODY, ["yapp_whsec_third"], NOW))

    def test_a_delivery_id_counts_once_while_remembered(self):
        seen = Seen(keep_s=1)
        self.assertTrue(seen.first_time("a", 0))
        self.assertFalse(seen.first_time("a", 0.999))
        self.assertTrue(seen.first_time("a", 1))
        seen.forget("a")
        self.assertTrue(seen.first_time("a", 1))


class Events(unittest.TestCase):
    def test_only_an_object_with_a_delivery_id_is_an_event(self):
        event = parse_event(b'{"delivery_id": "d1", "type": "interaction", "data": {}}')
        self.assertEqual(event["delivery_id"], "d1")
        for body in [b"null", b"[]", b'"text"', b"{}", b'{"delivery_id": 1}', b"{", b"\xff"]:
            self.assertIsNone(parse_event(body), body)


class Secrets(unittest.TestCase):
    def test_an_empty_secret_file_is_refused(self):
        os.environ.pop("YAPP_TEST_SECRET", None)
        os.environ.pop("YAPP_TEST_SECRET_FILE", None)
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "secret")
            with open(path, "w", encoding="utf-8") as f:
                f.write("\n")
            os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)
            with self.assertRaises(SystemExit):
                secret("YAPP_TEST_SECRET", path)
            with open(path, "w", encoding="utf-8") as f:
                f.write("yapp_whsec_test\n")
            self.assertEqual(secret("YAPP_TEST_SECRET", path), "yapp_whsec_test")


class Expiry(unittest.TestCase):
    def test_rfc3339_times_in_any_form_the_server_sends(self):
        at = 1_765_880_133  # 2025-12-16T10:15:33Z
        self.assertAlmostEqual(seconds_until("2025-12-16T10:15:33.123Z", at), 0.123)
        self.assertEqual(seconds_until("2025-12-16T10:15:33Z", at - 3), 3)
        self.assertEqual(seconds_until("2025-12-16T11:15:33+01:00", at), 0)
        self.assertAlmostEqual(seconds_until("2025-12-16T10:15:33.123456789Z", at), 0.123456789)
        with self.assertRaises(ValueError):
            seconds_until("tomorrow", at)


if __name__ == "__main__":
    unittest.main()
