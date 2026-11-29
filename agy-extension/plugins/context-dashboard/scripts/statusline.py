#!/usr/bin/env python3
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from core import (
    STATE_LABELS,
    char_width,
    compact_num,
    countdown,
    disp_width,
    find_conv_id,
    fmt_pct,
    group_quotas,
    load_json,
    normalize_status,
    now_ms,
    parse_iso_ms,
    safe_id,
    save_json,
    state_root,
)

MAX_INPUT = 256 * 1024


def part(text: str, code: str | int = 39, bold: bool = False, dim: bool = False) -> tuple[str, str, bool, bool]:
    return (text, str(code), bold, dim)


def subtle(text: str) -> tuple[str, str, bool, bool]:
    return (text, "39", False, True)


def plain_width(parts: list[tuple[str, str, bool, bool]]) -> int:
    return sum(disp_width(p[0]) for p in parts)


def fit_parts(parts: list[tuple[str, str, bool, bool]], width: int) -> list[tuple[str, str, bool, bool]]:
    if plain_width(parts) <= width:
        return parts
    if width <= 1:
        return [subtle("…" if width == 1 else "")]
    out = []
    left = width - 1
    for txt, code, bold, dim in parts:
        acc = []
        for ch in txt:
            cw = char_width(ch)
            if cw > left:
                break
            acc.append(ch)
            left -= cw
        s = "".join(acc)
        if s:
            out.append((s, code, bold, dim))
        if len(s) != len(txt):
            break
    out.append(subtle("…"))
    return out


def paint(parts: list[tuple[str, str, bool, bool]], width: int, color: bool) -> str:
    fitted = fit_parts(parts, width)
    if not color:
        return "".join(p[0] for p in fitted)
    chunks = []
    for txt, code, bold, dim in fitted:
        prefix = "1;" if bold else ("2;" if dim else "")
        chunks.append(f"\033[{prefix}{code}m{txt}\033[0m")
    return "".join(chunks)


def bar_parts(val: float | None, code: int | str, size: int) -> list[tuple[str, str, bool, bool]]:
    if val is None:
        return []
    filled = min(size, max(0, round(val / 100.0 * size)))
    return [part("█" * filled, code), subtle("░" * (size - filled))]


def transcript_step_duration_ms(transcript_path: str, inp: int | None, read: int | None, out: int | None) -> tuple[int | None, int | None]:
    # 只读日志末尾 64KB，从最近一条匹配的 PLANNER_RESPONSE 与其紧邻下一步推算纯模型生成耗时，规避慢工具与状态栏防抖污染
    if not transcript_path:
        return None, None
    p = Path(transcript_path)
    if not p.exists():
        return None, None
    try:
        with p.open("rb") as f:
            f.seek(0, os.SEEK_END)
            size = f.tell()
            f.seek(max(0, size - 65536))
            chunk = f.read().decode("utf-8", errors="replace")
    except Exception:
        return None, None

    lines = chunk.splitlines()
    if size > 65536 and lines:
        lines = lines[1:]

    objs = []
    for ln in lines:
        if not ln.strip():
            continue
        try:
            o = json.loads(ln)
            if isinstance(o, dict):
                objs.append(o)
        except Exception:
            continue

    for idx in range(len(objs) - 1, -1, -1):
        o = objs[idx]
        if o.get("type") != "PLANNER_RESPONSE":
            continue
        if o.get("output_tokens") != out:
            continue
        if inp is not None and o.get("input_tokens") is not None and o.get("input_tokens") != inp:
            continue
        if read is not None and o.get("cache_read_tokens") is not None and o.get("cache_read_tokens") != read:
            continue
        start_ms = parse_iso_ms(o.get("created_at"))
        end_ms = None
        for nxt in objs[idx + 1 :]:
            end_ms = parse_iso_ms(nxt.get("created_at"))
            if end_ms is not None:
                break
        if start_ms is not None and end_ms is not None and end_ms >= start_ms:
            return start_ms, (end_ms - start_ms) if end_ms > start_ms else None
        return start_ms, None
    return None, None


def resolve_transcript_path(timing: dict, raw_obj: dict) -> str:
    cand = timing.get("transcriptPath") or raw_obj.get("transcript_path") or ""
    if not isinstance(cand, str) or not cand:
        return ""
    if Path(cand).exists():
        return cand
    # CLI 1.5.x 状态栏顶层 transcript_path 可能漏掉 -cli 后缀，兜底修正为真实路径
    fixed = cand.replace("/.gemini/antigravity/brain/", "/.gemini/antigravity-cli/brain/")
    return fixed if fixed != cand and Path(fixed).exists() else cand


def resolve_speed_parts(root: Path, sid: str, metrics: dict, prev_snap: dict, cur_ms: int, is_preview: bool, raw_obj: dict | None = None) -> tuple[list, dict | None]:
    if is_preview and "AGY_PI_EXT_DIR" not in os.environ:
        return [part("⚡ 42.6 tok/s", 36)], None

    prev_speed = prev_snap.get("lastSpeed") if isinstance(prev_snap.get("lastSpeed"), dict) else None
    timing = load_json(root / "context-dashboard" / f"timing_{sid}.json")
    inv_start = int(timing.get("invStartMs") or 0)
    stop_ms = int(timing.get("stopMs") or 0)
    transcript_path = resolve_transcript_path(timing, raw_obj or {})

    inp = metrics.get("inputTokens")
    read = metrics.get("cacheReadTokens")
    out = metrics.get("outputTokens")
    tot_out = metrics.get("totalOutputTokens")
    base_sig = f"{inp}:{read}:{out}" if out is not None else ""
    usage_sig = f"{tot_out}|{base_sig}" if (tot_out is not None and base_sig) else base_sig

    new_speed = prev_speed
    prev_sig = (prev_speed.get("usageSig") or "") if prev_speed else ""
    # 兼容旧快照无 totalOutputTokens 前缀的签名格式，避免升级首帧误重算旧步
    same_as_prev = bool(usage_sig) and (
        usage_sig == prev_sig
        or ("|" in usage_sig and "|" not in prev_sig and base_sig == prev_sig and inv_start <= int((prev_speed or {}).get("finalizedInvStart") or 0))
    )

    # 只要本步产出了新的 usage 签名，立即按毫秒级墙钟结算纯模型 tok/s；仅在明显混入慢工具延迟时回退 transcript 兜底
    if isinstance(out, int) and out > 0 and usage_sig and not same_as_prev:
        planner_ms, exact_dur_ms = transcript_step_duration_ms(transcript_path, inp, read, out)
        if inv_start > 0 and (planner_ms is None or inv_start >= planner_ms - 2000):
            end_ms = stop_ms if (inv_start <= stop_ms <= cur_ms) else cur_ms
            wall_dur_ms = max(end_ms - inv_start, 50)
            dur_ms = exact_dur_ms if (exact_dur_ms is not None and wall_dur_ms > exact_dur_ms + 2000) else wall_dur_ms
        elif exact_dur_ms is not None:
            dur_ms = exact_dur_ms
        elif planner_ms is not None and cur_ms >= planner_ms:
            dur_ms = max(cur_ms - planner_ms, 500)
        else:
            dur_ms = None

        if dur_ms is not None:
            new_speed = {
                "tps": round(out / (dur_ms / 1000.0), 1),
                "output": out,
                "durationMs": dur_ms,
                "finalizedInvStart": inv_start,
                "usageSig": usage_sig,
                "updatedAt": cur_ms,
            }

    tps_val = new_speed.get("tps") if isinstance(new_speed, dict) else None
    if tps_val is None:
        # 仅回退读取同一会话的 token-speed 记录，绝不跨会话读取全局 latest.json 防止新会话速度冻住
        sp_cur = load_json(root / "speed" / f"{sid}.json").get("lastStats")
        if isinstance(sp_cur, dict) and sp_cur.get("genTps"):
            tps_val = float(sp_cur["genTps"])

    in_flight = (
        inv_start > 0
        and not (stop_ms >= inv_start)
        and (not new_speed or inv_start > int(new_speed.get("finalizedInvStart") or 0))
        and metrics.get("state") in ("working", "thinking")
        and 0 <= (cur_ms - inv_start) <= 600_000
    )
    if in_flight:
        elapsed_s = max(0.1, (cur_ms - inv_start) / 1000.0)
        live = [part(f"⚡ {elapsed_s:.1f}s", 33)]
        if tps_val is not None:
            live.append(subtle(f" · {float(tps_val):.1f} tok/s"))
        return live, new_speed

    if tps_val is not None:
        return [part(f"⚡ {float(tps_val):.1f} tok/s", 36)], new_speed
    return [], new_speed


def load_extra_badges(root: Path, sid: str) -> list:
    extra = []
    v_state = load_json(root / "verify" / f"{sid}.json")
    if v_state.get("command") and not v_state.get("disabled"):
        st = v_state.get("status", "待验证")
        c = 32 if st == "通过" else (31 if st == "未通过" else 33)
        lbl = f"✓ verify:{st}" if st == "通过" else f"verify:{st}"
        extra.append([part(lbl, c)])

    obf = load_json(root / "obfuscate" / f"{sid}.json")
    if obf.get("enabled", True) and int(obf.get("count") or 0) > 0:
        extra.append([part(f"obf:{int(obf['count'])}", 33)])

    return extra


def build_line1(metrics: dict, speed_parts: list, extra_badges: list, width: int) -> list:
    model_full = metrics.get("model") or "未知模型"
    # 窄屏降级时可省略括号内的推理档位后缀（如 (Medium)）以保住核心指标
    model_short = model_full.split(" (", 1)[0] if " (" in model_full else model_full
    used = metrics["context"]["usedPercentage"]
    lvl = 31 if used is not None and used >= 90 else (33 if used is not None and used >= 60 else 36)
    rate = metrics["cacheRate"].get("percentage")
    awaiting = metrics["cacheRate"].get("reason") == "awaiting-stable-usage"

    def assemble(short_model: bool, show_bar: bool, show_read: bool, show_extra: bool, show_state: bool) -> list:
        sep = subtle(" │ ")
        m_txt = model_short if short_model else model_full
        row = [part(m_txt, 39, bold=True), sep, part("上下文 "), part(fmt_pct(used), 39 if used is None else lvl, bold=True)]
        if used is not None and used >= 90:
            row.append(part(" !", 31, bold=True))
        if show_bar and used is not None:
            row.append(subtle(" "))
            row.extend(bar_parts(used, lvl, 6))

        row.extend([sep, part("缓存 "), part(fmt_pct(rate), 39 if rate is None else 35, bold=True)])
        if show_read and not awaiting and metrics["cacheReadTokens"] is not None:
            row.append(subtle(f" · {compact_num(metrics['cacheReadTokens'])}"))

        if speed_parts:
            row.append(sep)
            row.extend(speed_parts)

        if show_extra:
            for b in extra_badges:
                row.append(sep)
                row.extend(b)

        if show_state and metrics.get("state"):
            st_lbl = STATE_LABELS.get(metrics["state"], "未知")
            st_col = 32 if metrics["state"] == "idle" else 33
            row.extend([sep, part(st_lbl, st_col)])
        return row

    for cfg in (
        (False, width >= 88, True, True, True),
        (False, False, True, True, True),
        (False, False, False, True, True),
        (True, False, False, True, False),
        (True, False, False, False, False),
    ):
        cand = assemble(*cfg)
        if plain_width(cand) <= width:
            return cand
    return assemble(True, False, False, False, False)


def build_line2(metrics: dict, width: int, cur_ms: int) -> list:
    sorted_groups = group_quotas(metrics["quotas"], metrics.get("model"))
    if not sorted_groups:
        return [subtle("额度 --")]

    known_cnt = sum(1 for g in sorted_groups if g["known"])
    max_vis = min(3, max(2, known_cnt)) if known_cnt else min(2, len(sorted_groups))
    visible = sorted_groups[:max_vis]

    def fmt_group(g: dict, show_reset: bool) -> list:
        seg = [part(f"{g['name']} ", g["code"], bold=True)]
        for idx, q in enumerate(g["windows"]):
            if idx > 0:
                seg.append(subtle(" · "))
            if q.get("window"):
                seg.append(part(f"{q['window']} "))
            rem = q.get("remaining")
            col = 39 if rem is None else (32 if rem >= 70 else (33 if rem >= 30 else 31))
            seg.append(part(fmt_pct(rem), col, bold=True))
            if rem is not None and rem < 30:
                seg.append(part("!", col, bold=True))
            if show_reset:
                rst = countdown(q, cur_ms)
                if rst:
                    seg.append(subtle(f" ({rst})"))
        return seg

    def assemble(groups_slice: list[dict], reset_mode: str) -> list:
        row = []
        for idx, g in enumerate(groups_slice):
            if idx > 0:
                row.append(subtle(" │ "))
            sr = reset_mode == "all" or (reset_mode == "primary" and idx == 0)
            row.extend(fmt_group(g, sr))
        hidden = len(sorted_groups) - len(groups_slice)
        if hidden > 0:
            row.append(subtle(f" … +{hidden}"))
        return row

    attempts = [
        (visible, "all"),
        (visible, "primary"),
        (visible, "none"),
    ]
    if len(visible) > 2:
        attempts.extend([(visible[:2], "primary"), (visible[:2], "none")])
    if len(visible) > 1:
        attempts.extend([(visible[:1], "all"), (visible[:1], "none")])

    for gs, mode in attempts:
        cand = assemble(gs, mode)
        if plain_width(cand) <= width:
            return cand
    return assemble(visible[:1], "none")


def preview_payload() -> dict:
    return {
        "version": "1.5.9",
        "model": {"id": "gemini-4-carbon-medium", "display_name": "Gemini 4 Carbon (Medium)", "effort": "medium"},
        "agent_state": "idle",
        "terminal_width": 100,
        "context_window": {
            "used_percentage": 44.2,
            "context_window_size": 1048576,
            "current_usage": {
                "input_tokens": 190,
                "output_tokens": 346,
                "cache_read_input_tokens": 17244,
                "cache_creation_input_tokens": 0,
            },
        },
        "quota": {
            "gemini-5h": {"remaining_fraction": 0.72, "reset_in_seconds": 8100},
            "gemini-weekly": {"remaining_fraction": 0.938, "reset_in_seconds": 560580},
            "gemini-argon-wtu-weekly": {"remaining_fraction": 0.97, "reset_in_seconds": 432000},
            "3p-5h": {"remaining_fraction": 0.85, "reset_in_seconds": 10800},
            "3p-weekly": {"remaining_fraction": 0.64, "reset_in_seconds": 345600},
        },
    }


def parse_args(argv: list[str]) -> dict:
    opts = {"preview": False, "no_color": False, "json": False, "help": False, "width": None}
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--preview":
            opts["preview"] = True
        elif a == "--no-color":
            opts["no_color"] = True
        elif a == "--json":
            opts["json"] = True
        elif a in ("--help", "-h"):
            opts["help"] = True
        elif a == "--width":
            i += 1
            if i >= len(argv):
                raise ValueError("Missing width")
            w = int(argv[i])
            if not (1 <= w <= 500):
                raise ValueError("Width out of range")
            opts["width"] = w
        else:
            raise ValueError(f"Unknown arg: {a}")
        i += 1
    return opts


def main() -> None:
    try:
        opts = parse_args(sys.argv[1:])
        if opts["help"]:
            sys.stdout.write(
                "Context Dashboard statusLine for Antigravity CLI\n"
                "  --preview     使用示例数据预览双行紧凑状态栏\n"
                "  --width N     指定终端宽度 (1..500)\n"
                "  --no-color    禁用 ANSI 颜色\n"
                "  --json        输出归一化后的安全指标 JSON\n"
            )
            return

        if opts["preview"]:
            raw_obj = preview_payload()
        else:
            raw_bytes = sys.stdin.buffer.read(MAX_INPUT + 1)
            if len(raw_bytes) > MAX_INPUT:
                raise ValueError("Oversized input")
            raw_str = raw_bytes.decode("utf-8", errors="strict").lstrip("\ufeff").strip()
            raw_obj = json.loads(raw_str) if raw_str else {}

        metrics = normalize_status(raw_obj)
        if opts["json"]:
            sys.stdout.write(json.dumps(metrics, ensure_ascii=False) + "\n")
            return

        root = state_root()
        conv_id = find_conv_id(raw_obj, root)
        sid = safe_id(conv_id)
        cur_ms = now_ms()
        snap_path = root / "context-dashboard" / f"{sid}.json"
        prev_snap = load_json(snap_path) if not opts["preview"] else {}

        speed_parts, new_speed = resolve_speed_parts(root, sid, metrics, prev_snap, cur_ms, opts["preview"], raw_obj)
        extra_badges = load_extra_badges(root, sid)

        if not opts["preview"]:
            snap = {"updatedAt": cur_ms, "conversationId": conv_id, "metrics": metrics}
            if new_speed:
                snap["lastSpeed"] = new_speed
            save_json(snap_path, snap)
            save_json(root / "context-dashboard" / "latest.json", snap)

        width = opts["width"] or metrics["width"]
        color = not opts["no_color"] and "NO_COLOR" not in os.environ and os.environ.get("TERM") != "dumb"

        l1 = paint(build_line1(metrics, speed_parts, extra_badges, width), width, color)
        l2 = paint(build_line2(metrics, width, cur_ms), width, color)
        sys.stdout.write(f"{l1}\n{l2}\n")
    except Exception:
        # 绝不向终端回显原始输入或异常栈，防止坏数据污染 CLI 界面
        sys.stdout.write("上下文 -- │ 缓存 --\n额度 --\n")
        sys.exit(1)


if __name__ == "__main__":
    main()
