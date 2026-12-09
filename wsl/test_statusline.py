"""usage-bars-statusline.py の単体テスト。WSL で `python3 wsl/test_statusline.py`。"""
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "usage-bars-statusline.py")
spec = importlib.util.spec_from_file_location("sl", SCRIPT)
sl = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sl)

R = 1_796_716_800  # ある 5h 枠のリセット時刻


def w(used, reset):
    return {"used_percentage": used, "resets_at": reset}


class Merge(unittest.TestCase):
    def test_first_write(self):
        cur = {}
        self.assertTrue(sl.merge(cur, {"five_hour": w(5, R)}, 100))
        self.assertEqual(cur["five_hour"], {"used_percentage": 5.0, "resets_at": R, "seen_at": 100})
        self.assertNotIn("seven_day", cur)

    def test_older_session_does_not_overwrite(self):
        cur = {"five_hour": {"used_percentage": 40, "resets_at": R, "seen_at": 100}}
        self.assertFalse(sl.merge(cur, {"five_hour": w(30, R)}, 200))
        self.assertEqual(cur["five_hour"]["used_percentage"], 40)
        # 前の枠の値でも上書きしない
        self.assertFalse(sl.merge(cur, {"five_hour": w(90, R - 5 * 3600)}, 200))

    def test_higher_or_newer_window_overwrites(self):
        cur = {"five_hour": {"used_percentage": 40, "resets_at": R, "seen_at": 100}}
        self.assertTrue(sl.merge(cur, {"five_hour": w(41, R + 1)}, 200))
        self.assertEqual(cur["five_hour"]["used_percentage"], 41)
        self.assertTrue(sl.merge(cur, {"five_hour": w(2, R + 5 * 3600)}, 300))
        self.assertEqual(cur["five_hour"], {"used_percentage": 2.0, "resets_at": R + 5 * 3600, "seen_at": 300})

    def test_same_value_refreshes_seen_at_once_a_minute(self):
        cur = {"five_hour": {"used_percentage": 40, "resets_at": R, "seen_at": 100}}
        self.assertFalse(sl.merge(cur, {"five_hour": w(40, R)}, 159))
        self.assertTrue(sl.merge(cur, {"five_hour": w(40, R)}, 160))
        self.assertEqual(cur["five_hour"]["seen_at"], 160)

    def test_bad_input_is_ignored(self):
        cur = {}
        self.assertFalse(sl.merge(cur, {"five_hour": {"used_percentage": "x"}, "seven_day": None}, 1))
        self.assertEqual(cur, {})


class EndToEnd(unittest.TestCase):
    def run_script(self, out, payload):
        return subprocess.run([sys.executable, SCRIPT, out], input=payload, capture_output=True, text=True)

    def test_writes_file_and_prints_nothing(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "sub", "claude.json")
            payload = json.dumps({"model": {"id": "x"}, "rate_limits": {"five_hour": w(23.5, R), "seven_day": w(41, R + 86400)}})
            p = self.run_script(out, payload)
            self.assertEqual((p.returncode, p.stdout, p.stderr), (0, "", ""))
            data = json.load(open(out))
            self.assertEqual(data["five_hour"]["used_percentage"], 23.5)
            self.assertEqual(data["seven_day"]["resets_at"], R + 86400)

    def test_garbage_and_missing_rate_limits(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "claude.json")
            for payload in ["", "not json", json.dumps({"model": {}})]:
                p = self.run_script(out, payload)
                self.assertEqual((p.returncode, p.stdout, p.stderr), (0, "", ""))
            self.assertFalse(os.path.exists(out))


if __name__ == "__main__":
    unittest.main()
