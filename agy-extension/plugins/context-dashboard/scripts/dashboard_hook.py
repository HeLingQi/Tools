#!/usr/bin/env python3
from datetime import datetime, timedelta
import json
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from core import (
    compact_num,
    countdown,
    fmt_pct,
    group_quotas,
    identify_model,
    load_json,
    now_ms,
    safe_id,
    save_json,
    state_root,
)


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


def md_bar(pct: float | None, size: int = 10) -> str:
    if pct is None:
        return "░" * size
    filled = min(size, max(0, round(pct / 100.0 * size)))
    return "█" * filled + "░" * (size - filled)


def read_last_planner_step(transcript_path: str) -> dict | None:
    if not transcript_path:
        return None
    p = Path(transcript_path)
    if not p.exists():
        return None
    try:
        lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
    except Exception:
        return None
    for line in reversed(lines):
        if not line.strip():
            continue
        try:
            obj = json.loads(line)
        except Exception:
            continue
        if isinstance(obj, dict) and obj.get("type") == "PLANNER_RESPONSE":
            return obj
    return None


def format_ctx_panel(payload: dict) -> str:
    root = state_root()
    conv_id = payload.get("conversationId") or "default"
    sid = safe_id(conv_id)

    snap = load_json(root / "context-dashboard" / f"{sid}.json")
    latest = load_json(root / "context-dashboard" / "latest.json")
    metrics = snap.get("metrics") if isinstance(snap.get("metrics"), dict) else None
    snap_ts = snap.get("updatedAt") or 0

    # 新会话若尚无独立状态栏快照，复用最近的账号级额度快照并从当前 transcript 补充请求统计
    quota_source = metrics or (latest.get("metrics") if isinstance(latest.get("metrics"), dict) else {})
    quota_ts = snap_ts or (latest.get("updatedAt") or 0)

    last_step = read_last_planner_step(payload.get("transcriptPath") or "")
    raw_model = (
        (metrics.get("model") if metrics else None)
        or (last_step.get("model") if last_step else None)
        or payload.get("modelName")
        or "未知"
    )
    ident = identify_model(raw_model)
    model_disp = ident["display"] if ident else str(raw_model)
    ref_lbl = (metrics.get("modelRefLabel") if metrics else None) or (ident["refLabel"] if ident else None)

    used_pct = metrics["context"].get("usedPercentage") if metrics else None
    cap = metrics["context"].get("capacity") if metrics else None
    inp = metrics.get("inputTokens") if metrics else None
    read = metrics.get("cacheReadTokens") if metrics else None
    out = metrics.get("outputTokens") if metrics else None
    write = metrics.get("cacheCreationTokens") if metrics else None
    cache_pct = metrics["cacheRate"].get("percentage") if metrics else None

    est_note = ""
    if metrics is None and last_step:
        s_in = int(last_step.get("input_tokens") or 0)
        s_read = int(last_step.get("cache_read_tokens") or 0)
        s_out = int(last_step.get("output_tokens") or 0)
        inp, read, out = s_in, s_read, s_out
        if s_in + s_read > 0 and ident and ident.get("verified15x"):
            cache_pct = s_read / (s_in + s_read) * 100.0
        if ident and ident.get("refTokens"):
            cap = ident["refTokens"]
            used_pct = (s_in + s_read) / cap * 100.0
            est_note = "（基于最近请求日志估算）"

    cap_text = compact_num(cap) if cap else (f"{ref_lbl} (规格参考)" if ref_lbl else "--")
    lines = [
        "📊 **Context Dashboard · 上下文与额度详情**",
        "",
        f"- **当前模型**：`{model_disp}`（窗口容量：`{cap_text}`）",
        f"- **上下文占用**：`{md_bar(used_pct)}` **`{fmt_pct(used_pct)}`**{est_note}",
        f"- **当前请求缓存**：**`{fmt_pct(cache_pct)}`**（缓存读取：`{compact_num(read)}` ｜ 新增输入：`{compact_num(inp)}` ｜ 输出：`{compact_num(out)}`{f' ｜ 缓存写入：`{compact_num(write)}`' if write else ''}）",
    ]

    last_speed = snap.get("lastSpeed") if isinstance(snap.get("lastSpeed"), dict) else None
    sp_cur = load_json(root / "speed" / f"{sid}.json").get("lastStats")
    if last_speed and last_speed.get("tps"):
        lines.append(
            f"- **最近单步速度**：纯模型 **`{last_speed['tps']} tok/s`**"
            f"（输出 `{last_speed.get('output', 0):,}` tok · 耗时 `{last_speed.get('durationMs', 0) / 1000:.1f}s`）"
        )
    elif isinstance(sp_cur, dict) and sp_cur.get("output"):
        lines.append(
            f"- **最近生成速度**：纯模型 **`{sp_cur.get('genTps')} tok/s`** ｜ 端到端 `{sp_cur.get('overallTps')} tok/s`"
            f"（输出 `{sp_cur.get('output', 0):,}` tok · 耗时 `{sp_cur.get('durationMs', 0) / 1000:.1f}s`）"
        )

    quotas = quota_source.get("quotas") if isinstance(quota_source, dict) else []
    cur_ms = now_ms()
    if quotas:
        age_s = max(0, int((cur_ms - quota_ts) / 1000)) if quota_ts else 0
        age_hint = f"（快照于 {age_s // 60}m 前更新）" if age_s >= 120 else ""
        lines.extend(["", f"### 账号共享额度{age_hint}", "", "| 额度组 | 窗口 | 剩余比例 | 状态 | 重置倒计时 |", "| :--- | :--- | :--- | :--- | :--- |"])
        for g in group_quotas(quotas, model_disp):
            for q in g["windows"]:
                rem = q.get("remaining")
                tag = "🔴 偏低" if rem is not None and rem < 30 else ("🟡 适中" if rem is not None and rem < 70 else "🟢 充足")
                if rem is None:
                    tag = "--"
                rst = countdown(q, cur_ms) or "--"
                lines.append(f"| **{g['name']}** | `{q.get('window') or q['id']}` | **`{fmt_pct(rem)}`** `{md_bar(rem, 6)}` | {tag} | `{rst}` |")
    else:
        lines.extend(["", "> 暂无实时额度快照：状态栏启用后将在首次终端刷新时自动采集。"])

    subs = metrics.get("subagents") if metrics else None
    if subs:
        lines.extend(["", f"### 活跃子代理（{len(subs)}）"])
        for s in subs:
            lbl = s.get("name") or s.get("role") or "subagent"
            m_info = f" · `{s['model']}`" if s.get("model") else ""
            st_info = f" — `{s['status']}`" if s.get("status") else ""
            lines.append(f"- **{lbl}**{m_info}{st_info}")

    return "\n".join(lines)


USER_MODEL_RE = re.compile(r"`Model Selection` from [^\n]+? to ([A-Za-z0-9][A-Za-z0-9 .()/_-]{1,64}?)\.(?:\s|<|$)")


def parse_transcript_summary(log_file: Path) -> list[list]:
    # 按 (日期, 原始模型名) 聚合单个会话文件，避免在缓存中存储逐行记录
    agg: dict[tuple[str, str], list[int]] = {}
    cur_model = ""
    try:
        with log_file.open("r", encoding="utf-8", errors="replace") as f:
            for line in f:
                if "Model Selection" in line and '"USER_INPUT"' in line:
                    try:
                        uo = json.loads(line)
                        for m_sel in USER_MODEL_RE.finditer(str(uo.get("content") or "")):
                            cand = m_sel.group(1).strip()
                            ident = identify_model(cand)
                            if ident and ident.get("quotaGroup"):
                                cur_model = cand
                    except Exception:
                        pass
                    continue
                if '"PLANNER_RESPONSE"' not in line:
                    continue
                try:
                    obj = json.loads(line)
                except Exception:
                    continue
                if not isinstance(obj, dict) or obj.get("type") != "PLANNER_RESPONSE":
                    continue
                in_tok = int(obj.get("input_tokens") or 0)
                cache_tok = int(obj.get("cache_read_tokens") or 0)
                out_tok = int(obj.get("output_tokens") or 0)
                if in_tok == 0 and cache_tok == 0 and out_tok == 0:
                    continue
                ts = str(obj.get("created_at") or "")
                day = ts[:10] if len(ts) >= 10 and ts[4] == "-" and ts[7] == "-" else ""
                if not day:
                    continue
                m_raw = str(obj.get("model") or cur_model or "未记录模型 (旧日志)")
                bucket = agg.setdefault((day, m_raw), [0, 0, 0, 0])
                bucket[0] += in_tok
                bucket[1] += cache_tok
                bucket[2] += out_tok
                bucket[3] += 1
    except Exception:
        return []
    return [[day, m_raw, v[0], v[1], v[2], v[3]] for (day, m_raw), v in agg.items()]


def collect_local_usage(days: int | None) -> str:
    brain_dir = Path(os.environ.get("AGY_BRAIN_DIR", Path.home() / ".gemini/antigravity-cli/brain"))
    if not brain_dir.exists():
        return "未找到本地会话日志目录。"

    idx_path = state_root() / "context-dashboard" / "usage_index.json"
    idx_data = load_json(idx_path)
    entries = idx_data.get("files") if idx_data.get("v") == 3 and isinstance(idx_data.get("files"), dict) else {}
    dirty = False
    seen_keys = set()

    cutoff_day = None
    if days is not None:
        cutoff_day = (datetime.now().astimezone() - timedelta(days=max(1, days) - 1)).strftime("%Y-%m-%d")

    daily: dict[str, list[int]] = {}
    models: dict[str, list[int]] = {}
    active_convs = 0

    for conv_dir in brain_dir.iterdir():
        if not conv_dir.is_dir():
            continue
        log_file = conv_dir / ".system_generated" / "logs" / "transcript.jsonl"
        try:
            st = log_file.stat()
        except OSError:
            continue

        key = conv_dir.name
        seen_keys.add(key)
        cached = entries.get(key)
        if isinstance(cached, dict) and cached.get("mtime_ns") == st.st_mtime_ns and cached.get("size") == st.st_size:
            rows = cached.get("rows") or []
        else:
            rows = parse_transcript_summary(log_file)
            entries[key] = {"mtime_ns": st.st_mtime_ns, "size": st.st_size, "rows": rows}
            dirty = True

        conv_matched = False
        for row in rows:
            if not isinstance(row, list) or len(row) != 6:
                continue
            day, m_raw, in_tok, cache_tok, out_tok, steps = row
            if cutoff_day and day < cutoff_day:
                continue
            conv_matched = True
            db = daily.setdefault(day, [0, 0, 0, 0])
            db[0] += in_tok
            db[1] += cache_tok
            db[2] += out_tok
            db[3] += steps

            ident = identify_model(m_raw)
            m_lbl = ident["display"] if ident else m_raw
            mb = models.setdefault(m_lbl, [0, 0, 0, 0])
            mb[0] += in_tok
            mb[1] += cache_tok
            mb[2] += out_tok
            mb[3] += steps

        if conv_matched:
            active_convs += 1

    # 清理已删除会话的索引项
    stale_keys = [k for k in entries if k not in seen_keys]
    for k in stale_keys:
        del entries[k]
        dirty = True
    if dirty or idx_data.get("v") != 3:
        save_json(idx_path, {"v": 3, "files": entries})

    scope_lbl = f"最近 {days} 天" if days is not None else "全部历史"
    if not daily:
        return f"📈 **本地 Token 用量统计（{scope_lbl}）**\n\n暂无符合时间范围的会话请求记录。"

    tot_in = sum(v[0] for v in daily.values())
    tot_cache = sum(v[1] for v in daily.values())
    tot_out = sum(v[2] for v in daily.values())
    tot_steps = sum(v[3] for v in daily.values())
    tot_all = tot_in + tot_cache + tot_out
    cache_share = (tot_cache / (tot_in + tot_cache) * 100.0) if (tot_in + tot_cache) > 0 else None

    lines = [
        f"📈 **Context Dashboard · 本地 Token 用量统计（{scope_lbl}）**",
        "",
        f"- **活跃会话**：`{active_convs}` 个 ｜ **推理步数**：`{tot_steps:,}` 步",
        f"- **总吞吐量**：**`{compact_num(tot_all)}`**（新增输入：`{compact_num(tot_in)}` ｜ 缓存读取：`{compact_num(tot_cache)}` `{fmt_pct(cache_share)}` ｜ 输出：`{compact_num(tot_out)}`）",
        "",
        "### 每日活动趋势",
        "",
        "| 日期 | 活跃度 | 新增输入 | 缓存读取 | 输出 | 步数 |",
        "| :--- | :--- | ---: | ---: | ---: | ---: |",
    ]

    max_day_tok = max((v[0] + v[1] + v[2]) for v in daily.values()) or 1
    for day in sorted(daily.keys(), reverse=True)[:14]:
        v = daily[day]
        day_tot = v[0] + v[1] + v[2]
        bar = md_bar(day_tot / max_day_tok * 100.0, 8)
        lines.append(f"| `{day}` | `{bar}` | `{compact_num(v[0])}` | `{compact_num(v[1])}` | `{compact_num(v[2])}` | `{v[3]}` |")

    lines.extend([
        "",
        "### 按模型统计排行",
        "",
        "| 模型 | 步数 | 新增输入 | 缓存读取 | 缓存占比 | 输出 |",
        "| :--- | ---: | ---: | ---: | ---: | ---: |",
    ])

    sorted_models = sorted(models.items(), key=lambda kv: kv[1][0] + kv[1][1] + kv[1][2], reverse=True)
    for m_lbl, v in sorted_models[:12]:
        m_share = (v[1] / (v[0] + v[1]) * 100.0) if (v[0] + v[1]) > 0 else None
        lines.append(
            f"| **{m_lbl}** | `{v[3]}` | `{compact_num(v[0])}` | `{compact_num(v[1])}` | `{fmt_pct(m_share)}` | `{compact_num(v[2])}` |"
        )

    return "\n".join(lines)


def main() -> None:
    try:
        payload = json.loads(sys.stdin.read() or "{}")
    except Exception:
        payload = {}

    if not isinstance(payload, dict):
        print("{}")
        return

    event = payload.get("hookEventName")
    if event not in ("PreInvocation", "Stop"):
        print("{}")
        return

    root = state_root()
    conv_id = payload.get("conversationId")
    clean_cid = conv_id.strip() if isinstance(conv_id, str) and conv_id.strip() else "default"
    sid = safe_id(clean_cid)
    timing_path = root / "context-dashboard" / f"timing_{sid}.json"

    if event == "Stop":
        # 在响应结束瞬间记录精确毫秒终点，消除 statusline 防抖延迟误差
        cur_timing = load_json(timing_path)
        if cur_timing.get("invStartMs"):
            cur_timing["stopMs"] = now_ms()
            if payload.get("transcriptPath"):
                cur_timing["transcriptPath"] = payload["transcriptPath"]
            save_json(timing_path, cur_timing)
        print("{}")
        return

    try:
        (root / "active_conv.txt").write_text(clean_cid, encoding="utf-8")
    except Exception:
        pass

    inv_num = int(payload.get("invocationNum") or 0)
    if inv_num == 0:
        text = extract_user_text(payload.get("lastUserInput", ""))
        if re.match(r"^(?:!ctx|/ctx|!context|/context)\s*$", text, re.I):
            print(json.dumps(ui_reply(format_ctx_panel(payload)), ensure_ascii=False))
            return

        m_usage = re.match(r"^(?:!usage|/usage)(?:\s+(all|\d+d))?\s*$", text, re.I)
        if m_usage:
            arg = (m_usage.group(1) or "7d").lower()
            days = None if arg == "all" else int(arg[:-1])
            print(json.dumps(ui_reply(collect_local_usage(days)), ensure_ascii=False))
            return

    # 每次真正调用模型前记录精确起始毫秒与日志路径，供 statusline 零竞态结算单步 tok/s
    save_json(
        timing_path,
        {
            "invStartMs": now_ms(),
            "invNum": inv_num,
            "transcriptPath": payload.get("transcriptPath") or "",
        },
    )
    print("{}")


if __name__ == "__main__":
    main()
