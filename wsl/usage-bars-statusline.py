#!/usr/bin/env python3
"""Claude Code の statusLine コマンド。rate_limits を usage-bars 用のファイルに書き出す。

使い方（~/.claude/settings.json）:
  "statusLine": {"type": "command",
                 "command": "python3 ~/.claude/usage-bars-statusline.py /mnt/c/Users/<名前>/AppData/Local/usage-bars/claude-statusline.json"}

ステータス行には何も表示しない。どんな失敗でも黙って終わる（Claude Code の表示を邪魔しない）。

複数のセッションが古い値で上書きしないよう、枠ごとに次のときだけ書き換える:
  - リセット時刻が新しい（別の、より新しい枠）
  - 同じ枠で使用率が高い（枠の中で使用率は減らない）
  - 同じ枠・同じ使用率で、前回の記録から60秒以上たった（鮮度だけ更新）
"""
import json
import os
import sys
import time

SAME_WINDOW_TOL = 1800
REFRESH_SEEN = 60


def merge(cur, rate_limits, now):
    changed = False
    for key in ("five_hour", "seven_day"):
        w = rate_limits.get(key)
        if not isinstance(w, dict):
            continue
        try:
            used = float(w["used_percentage"])
            reset = int(float(w["resets_at"]))
        except (KeyError, TypeError, ValueError):
            continue
        old = cur.get(key) if isinstance(cur.get(key), dict) else {}
        o_reset = int(old.get("resets_at") or 0)
        o_used = float(old.get("used_percentage") or 0)
        o_seen = int(old.get("seen_at") or 0)
        same = abs(reset - o_reset) < SAME_WINDOW_TOL
        if (not same and reset > o_reset) or (same and used > o_used):
            cur[key] = {"used_percentage": used, "resets_at": reset, "seen_at": now}
            changed = True
        elif same and used == o_used and now - o_seen >= REFRESH_SEEN:
            cur[key] = dict(old, seen_at=now)
            changed = True
    return changed


def main():
    if len(sys.argv) < 2:
        return
    out = sys.argv[1]
    data = json.load(sys.stdin)
    rl = data.get("rate_limits")
    if not isinstance(rl, dict):
        return
    try:
        with open(out, encoding="utf-8") as f:
            cur = json.load(f)
        if not isinstance(cur, dict):
            cur = {}
    except (OSError, ValueError):
        cur = {}
    if not merge(cur, rl, int(time.time())):
        return
    os.makedirs(os.path.dirname(out), exist_ok=True)
    tmp = out + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(cur, f)
    os.replace(tmp, out)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        pass
