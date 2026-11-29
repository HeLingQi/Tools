#!/usr/bin/env python3
from datetime import datetime
import json
import os
import re
import sys
import time
from pathlib import Path


def now_ms() -> int:
    return int(time.time() * 1000)


def parse_iso_ms(ts: str) -> int:
    if not ts:
        return 0
    try:
        return int(datetime.fromisoformat(ts.replace("Z", "+00:00")).timestamp() * 1000)
    except Exception:
        return 0


def state_root() -> Path:
    root = Path(os.environ.get("AGY_PI_EXT_DIR", Path.home() / ".gemini/antigravity-cli/cache/pi-ext"))
    (root / "speed").mkdir(parents=True, exist_ok=True)
    return root


def safe_id(conv_id: str) -> str:
    return re.sub(r"[^A-Za-z0-9_.-]", "_", conv_id or "default")


def state_path(conv_id: str) -> Path:
    return state_root() / "speed" / f"{safe_id(conv_id)}.json"


def load_json(p: Path) -> dict:
    if not p.exists():
        return {}
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except Exception:
        return {}


def save_json(p: Path, data: dict) -> None:
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(p)


def extract_user_text(raw: str) -> str:
    m = re.search(r"<USER_REQUEST>\s?(.*?)\s?</USER_REQUEST>", raw or "", re.S)
    return (m.group(1) if m else (raw or "")).strip()


def ui_reply(markdown: str) -> dict:
    return {
        "injectSteps": [
            {
                "systemMessage": {
                    "systemMessage": "",
                    "metadata": {"user_markdown": markdown},
                }
            }
        ],
        "terminationBehavior": "terminate",
    }


def collect_turn_metrics(transcript_path: str, stop_ms: int, pre_times: list[int]) -> dict:
    p = Path(transcript_path) if transcript_path else None
    if not p or not p.exists():
        return {"output": 0, "input": 0, "cacheRead": 0, "steps": 0, "llmMs": 0}

    try:
        lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
    except Exception:
        return {"output": 0, "input": 0, "cacheRead": 0, "steps": 0, "llmMs": 0}

    turn_objs = []
    for line in reversed(lines):
        if not line.strip():
            continue
        try:
            obj = json.loads(line)
        except Exception:
            continue
        if obj.get("type") == "USER_INPUT":
            break
        turn_objs.append(obj)
    turn_objs.reverse()

    planner_steps = [o for o in turn_objs if o.get("type") == "PLANNER_RESPONSE"]
    out_tok = sum(int(s.get("output_tokens") or 0) for s in planner_steps)
    in_tok = sum(int(s.get("input_tokens") or 0) for s in planner_steps)
    cache_tok = sum(int(s.get("cache_read_tokens") or 0) for s in planner_steps)

    # 单步请求直接采用 PreInvocation 到 Stop 的毫秒差，避免 transcript 秒级时间戳截断导致速度跳变
    if len(planner_steps) == 1 and pre_times and stop_ms >= pre_times[-1]:
        llm_ms = max(stop_ms - pre_times[-1], 50)
    else:
        # 多步轮次通过每个 PLANNER_RESPONSE 到紧随其后的首个工具步骤（或最终 Stop）计算纯模型生成耗时
        llm_ms = 0
        for idx, obj in enumerate(turn_objs):
            if obj.get("type") != "PLANNER_RESPONSE":
                continue
            start_ms = parse_iso_ms(obj.get("created_at") or "")
            end_ms = 0
            for nxt in turn_objs[idx + 1 :]:
                end_ms = parse_iso_ms(nxt.get("created_at") or "")
                if end_ms:
                    break
            if not end_ms:
                end_ms = stop_ms
            if start_ms and end_ms >= start_ms:
                llm_ms += max(end_ms - start_ms, 50)

        if llm_ms == 0 and pre_times:
            llm_ms = max(stop_ms - pre_times[-1], 50)

    return {
        "output": out_tok,
        "input": in_tok,
        "cacheRead": cache_tok,
        "steps": len(planner_steps),
        "llmMs": llm_ms,
    }


def format_stats(stats: dict, live_step: dict | None = None) -> str:
    has_live = isinstance(live_step, dict) and bool(live_step.get("tps"))
    has_turn = isinstance(stats, dict) and bool(stats.get("output"))
    if not has_live and not has_turn:
        return "暂无速度数据。"

    lines = ["⚡ **Token 性能详情**"]
    if has_live:
        lines.append(
            f"- 最新单步速度：**`{live_step['tps']} tokens/s`**"
            f"（输出 `{int(live_step.get('output') or 0):,}` tok · 耗时 `{int(live_step.get('durationMs') or 0) / 1000:.2f}s`）"
        )
    if has_turn:
        cache = f"（缓存读取：{stats['cacheRead']:,}）" if stats.get("cacheRead") else ""
        lines.extend([
            f"- 模型：`{stats.get('model') or '未知'}`",
            f"- 整轮纯模型速度：**`{stats.get('genTps')} tokens/s`**（排除工具执行耗时）",
            f"- 整轮端到端速度：`{stats.get('overallTps')} tokens/s`",
            f"- 整轮输出 Tokens：`{stats.get('output', 0):,}`（推理步数：`{stats.get('steps', 1)}`）",
            f"- 整轮输入 Tokens：`{stats.get('input', 0):,}`{cache}",
            f"- 纯推理耗时：`{stats.get('llmDurationMs', 0) / 1000:.2f}s` ｜ 端到端总耗时：`{stats.get('durationMs', 0) / 1000:.2f}s`",
        ])
    return "\n".join(lines)


def handle_pre_invocation(payload: dict) -> dict:
    conv_id = payload.get("conversationId") or "default"
    (state_root() / "active_conv.txt").write_text(conv_id, encoding="utf-8")
    inv_num = payload.get("invocationNum", 0)

    if inv_num == 0:
        text = extract_user_text(payload.get("lastUserInput", ""))
        if re.match(r"^(?:!speed|/speed)\s*$", text):
            cur = load_json(state_path(conv_id))
            stats = cur.get("lastStats") or load_json(state_root() / "speed" / "latest.json")
            dash = load_json(state_root() / "context-dashboard" / f"{safe_id(conv_id)}.json")
            live_step = dash.get("lastSpeed") if isinstance(dash.get("lastSpeed"), dict) else None
            return ui_reply(format_stats(stats, live_step))

    p = state_path(conv_id)
    cur = load_json(p)
    t = now_ms()
    if inv_num == 0 or not cur.get("turnStartMs"):
        cur["turnStartMs"] = t
        cur["preTimes"] = [t]
    else:
        pts = cur.get("preTimes") or []
        pts.append(t)
        cur["preTimes"] = pts
    cur["generating"] = True
    cur["model"] = payload.get("modelName") or cur.get("model") or ""
    save_json(p, cur)
    return {}


def handle_stop(payload: dict) -> dict:
    conv_id = payload.get("conversationId") or "default"
    p = state_path(conv_id)
    cur = load_json(p)
    t = now_ms()
    turn_start = int(cur.get("turnStartMs") or t)
    duration_ms = max(t - turn_start, 50)
    pre_times = cur.get("preTimes") or []

    tok = collect_turn_metrics(payload.get("transcriptPath") or "", t, pre_times)
    llm_ms = max(int(tok["llmMs"] or duration_ms), 50)

    cur["generating"] = False
    cur["turnStartMs"] = 0
    cur["preTimes"] = []

    if tok["output"] > 0:
        stats = {
            "model": payload.get("modelName") or cur.get("model") or "auto",
            "output": tok["output"],
            "input": tok["input"],
            "cacheRead": tok["cacheRead"],
            "steps": tok["steps"],
            "llmDurationMs": llm_ms,
            "durationMs": duration_ms,
            "genTps": round(tok["output"] / (llm_ms / 1000.0), 1),
            "overallTps": round(tok["output"] / (duration_ms / 1000.0), 1),
            "updatedAt": t,
        }
        cur["lastStats"] = stats
        save_json(state_root() / "speed" / "latest.json", stats)
    save_json(p, cur)
    return {}


def main() -> None:
    payload = json.loads(sys.stdin.read() or "{}")
    event = payload.get("hookEventName", "")
    if event == "PreInvocation":
        out = handle_pre_invocation(payload)
    elif event == "Stop":
        out = handle_stop(payload)
    else:
        out = {}
    print(json.dumps(out, ensure_ascii=False))


if __name__ == "__main__":
    main()
