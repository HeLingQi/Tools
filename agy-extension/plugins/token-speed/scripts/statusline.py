#!/usr/bin/env python3
import json
import os
import re
import sys
import time
from pathlib import Path

DIM = "\033[2m"
CYAN = "\033[36m"
GREEN = "\033[32m"
YELLOW = "\033[33m"
RED = "\033[31m"
RESET = "\033[0m"


def load_json(p: Path) -> dict:
    if not p.exists():
        return {}
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except Exception:
        return {}


def safe_id(conv_id: str) -> str:
    return re.sub(r"[^A-Za-z0-9_.-]", "_", conv_id or "default")


def find_conv_id(stdin_data: dict, root: Path) -> str:
    for key in ("conversationId", "conversation_id", "sessionId", "id"):
        val = stdin_data.get(key)
        if isinstance(val, str) and val:
            return val
    conv = stdin_data.get("conversation")
    if isinstance(conv, dict) and isinstance(conv.get("id"), str):
        return conv["id"]
    ac = root / "active_conv.txt"
    return ac.read_text(encoding="utf-8").strip() if ac.exists() else "default"


def fmt_k(n: int) -> str:
    return f"{n / 1000:.1f}k" if n >= 1000 else str(n)


def main() -> None:
    raw = sys.stdin.read()
    try:
        stdin_data = json.loads(raw) if raw.strip() else {}
    except Exception:
        stdin_data = {}

    root = Path(os.environ.get("AGY_PI_EXT_DIR", Path.home() / ".gemini/antigravity-cli/cache/pi-ext"))
    conv_id = find_conv_id(stdin_data, root)
    sid = safe_id(conv_id)

    items = []

    speed_state = load_json(root / "speed" / f"{sid}.json")
    dash_snap = load_json(root / "context-dashboard" / f"{sid}.json")
    dash_timing = load_json(root / "context-dashboard" / f"timing_{sid}.json")
    live_step = dash_snap.get("lastSpeed") if isinstance(dash_snap.get("lastSpeed"), dict) else None
    stats = speed_state.get("lastStats") or load_json(root / "speed" / "latest.json")

    cur_ms = int(time.time() * 1000)
    pre_times = speed_state.get("preTimes") or []
    inv_start = int(dash_timing.get("invStartMs") or (pre_times[-1] if pre_times else 0) or speed_state.get("turnStartMs") or 0)
    ref_tps = live_step.get("tps") if (live_step and live_step.get("tps")) else (stats.get("genTps") if stats else None)

    if speed_state.get("generating") and inv_start > 0 and 0 <= (cur_ms - inv_start) <= 600_000:
        elapsed_s = max(0.1, (cur_ms - inv_start) / 1000.0)
        ref_str = f" {DIM}· {float(ref_tps):.1f} tok/s{RESET}" if ref_tps else ""
        items.append(f"{YELLOW}⚡ {elapsed_s:.1f}s{RESET}{ref_str}")
    elif live_step and live_step.get("tps"):
        tps = float(live_step["tps"])
        tps_str = f"{tps:.0f}" if tps >= 10 else f"{tps:.1f}"
        out_str = fmt_k(int(live_step.get("output") or 0))
        dur_str = f"{int(live_step.get('durationMs') or 0) / 1000:.1f}s"
        items.append(f"{CYAN}⚡ {tps_str} tok/s{RESET} {DIM}({out_str} tok · {dur_str}){RESET}")
    elif stats and stats.get("genTps"):
        tps = stats["genTps"]
        tps_str = f"{tps:.0f}" if tps >= 10 else f"{tps:.1f}"
        out_str = fmt_k(int(stats.get("output") or 0))
        dur_str = f"{int(stats.get('durationMs') or 0) / 1000:.1f}s"
        items.append(f"{CYAN}⚡ {tps_str} tok/s{RESET} {DIM}({out_str} tok · {dur_str}){RESET}")

    verify_state = load_json(root / "verify" / f"{sid}.json")
    if verify_state.get("command") and not verify_state.get("disabled"):
        st = verify_state.get("status", "待验证")
        color = GREEN if st == "通过" else (RED if st == "未通过" else YELLOW)
        items.append(f"{color}✓ verify:{st}{RESET}" if st == "通过" else f"{color}verify:{st}{RESET}")

    obf_meta = load_json(root / "obfuscate" / f"{sid}.json")
    if obf_meta.get("enabled", True) and obf_meta.get("count", 0) > 0:
        items.append(f"{YELLOW}obf:{obf_meta['count']}{RESET}")

    sep = f" {DIM}│{RESET} "
    print(sep.join(items) if items else f"{DIM}⚡ ready{RESET}")


if __name__ == "__main__":
    main()
