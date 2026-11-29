#!/usr/bin/env python3
from datetime import datetime
import json
import math
import os
import re
import time
import unicodedata
from pathlib import Path

STATES = {"idle", "thinking", "working", "tool_use", "initializing"}
STATE_LABELS = {
    "idle": "就绪",
    "thinking": "思考中",
    "working": "生成中",
    "tool_use": "工具",
    "initializing": "启动中",
}
CLI_15X_RE = re.compile(r"^1\.5\.\d+(?:\.\d+)*$")
ANSI_OSC_RE = re.compile(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\|$)")
ANSI_CSI_RE = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
CTRL_RE = re.compile(r"[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]")

MODEL_ALIASES = {
    "model_placeholder_m318": "Gemini 3.8 Flash (High)",
    "model_placeholder_m319": "Gemini 3.8 Flash (Medium)",
    "model_placeholder_m320": "Gemini 3.8 Flash (Low)",
    "model_placeholder_m35": "Claude Sonnet 4.6 (Thinking)",
    "model_placeholder_m26": "Claude Opus 4.6 (Thinking)",
    "model_openai_gpt_oss_120b_medium": "GPT-OSS 120B (Medium)",
    "gemini-pro-orchestrator-g1-pro": "Orchestrator (Argon)",
}

EFFORT_LABELS = {
    "low": "Low",
    "medium": "Medium",
    "high": "High",
    "xhigh": "XHigh",
    "extra-high": "XHigh",
    "extrahigh": "XHigh",
    "extra": "XHigh",
    "max": "Max",
    "thinking": "Thinking",
    "tiered": "Tiered",
}

KNOWN_BUCKETS = {
    "gemini-5h": ("gemini", "Gemini", "5h", "36"),
    "gemini-weekly": ("gemini", "Gemini", "周", "36"),
    "gemini-argon-5h": ("gemini-argon", "Argon", "5h", "34"),
    "gemini-argon-wtu": ("gemini-argon", "Argon", "周", "34"),
    "gemini-argon-weekly": ("gemini-argon", "Argon", "周", "34"),
    "gemini-argon-wtu-weekly": ("gemini-argon", "Argon", "周", "34"),
    "3p-5h": ("3p", "Claude", "5h", "38;2;218;119;86"),
    "3p-weekly": ("3p", "Claude", "周", "38;2;218;119;86"),
}


def now_ms() -> int:
    return int(time.time() * 1000)


def state_root() -> Path:
    root = Path(os.environ.get("AGY_PI_EXT_DIR", Path.home() / ".gemini/antigravity-cli/cache/pi-ext"))
    (root / "context-dashboard").mkdir(parents=True, exist_ok=True)
    return root


def safe_id(conv_id: str) -> str:
    return re.sub(r"[^A-Za-z0-9_.-]", "_", conv_id or "default")[:96]


def load_json(p: Path) -> dict:
    if not p.exists():
        return {}
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except Exception:
        return {}


def save_json(p: Path, data: dict) -> None:
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(f"{p.name}.{os.getpid()}.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(p)


def clean_text(val: object, limit: int = 120) -> str:
    if not isinstance(val, str):
        return ""
    s = ANSI_OSC_RE.sub("", val)
    s = ANSI_CSI_RE.sub("", s)
    s = CTRL_RE.sub("", s)
    return re.sub(r"\s+", " ", s).strip()[:limit]


def valid_num(val: object) -> float | None:
    if isinstance(val, bool) or not isinstance(val, (int, float)):
        return None
    f = float(val)
    return f if math.isfinite(f) and f >= 0 else None


def valid_tok(val: object) -> int | None:
    # bool 是 int 子类，必须先排除以防 JSON 布尔值伪装成计数器
    if isinstance(val, bool) or not isinstance(val, int):
        return None
    return val if 0 <= val <= 9007199254740991 else None


def parse_iso_ms(ts: object) -> int | None:
    if not isinstance(ts, str) or not ts.strip():
        return None
    try:
        return int(datetime.fromisoformat(ts.strip().replace("Z", "+00:00")).timestamp() * 1000)
    except Exception:
        return None


def _title_word(part: str) -> str:
    return part[0].upper() + part[1:].lower() if re.match(r"^[a-z]", part, re.I) else part


def _fmt_effort(parsed: str | None, explicit: str | None) -> str:
    tok = (parsed if parsed and parsed != "n" else explicit or "").lower()
    if not tok or tok in ("n", "none", "default"):
        return ""
    return f" ({EFFORT_LABELS[tok]})" if tok in EFFORT_LABELS else ""


def identify_model(raw_model: object, explicit_effort: object = None) -> dict | None:
    raw = clean_text(raw_model, 256)
    if not raw:
        return None
    effort = clean_text(explicit_effort, 32)
    word_prefixed = raw.lower().startswith("word/")
    cand = raw[5:].strip() if word_prefixed else raw
    if not cand:
        return None
    cand = MODEL_ALIASES.get(cand.lower(), cand)

    m = re.match(r"^perplexity/(.+)$", cand, re.I)
    if m:
        slug = re.sub(r"@(?:default|\d{8})(?=$|[-_\s()])", "", m.group(1), flags=re.I).strip()
        if slug:
            norm = re.sub(r"-+$", "", re.sub(r"[\s()_]+", "-", re.sub(r"(\d)[._-](\d)", r"\1.\2", slug.lower())))
            em = re.match(r"^(.+?)-(n|extra-?high|extrahigh|xhigh|extra|high|medium|low|max|thinking)$", norm)
            base = em.group(1) if em else norm
            eff_lbl = _fmt_effort(em.group(2) if em else None, effort)
            words = [p if re.match(r"^\d+(?:\.\d+)?$", p) else _title_word(p) for p in base.split("-") if p]
            if words:
                return {
                    "key": f"perplexity-{'-'.join(w.lower() for w in words)}",
                    "quotaGroup": "3p",
                    "display": f"Perplexity {' '.join(words)}{eff_lbl}",
                    "refLabel": None,
                    "refTokens": None,
                    "verified132": False,
                    "verified133": False,
                    "verified15x": False,
                }

    m = re.match(
        r"^model_claude_(\d+(?:_\d+)?)_(opus|sonnet|haiku)(?:_\d{8})?"
        r"(?:_(thinking|high|medium|low|xhigh|max))?"
        r"(?:_(byok|open_router_byok|databricks))?$",
        cand,
        re.I,
    )
    if m:
        ver = m.group(1).replace("_", ".")
        fam = _title_word(m.group(2))
        sfx = _fmt_effort(m.group(3), effort)
        ext = bool(m.group(4))
        ext_lbl = f" ({m.group(4).upper().replace('_', ' ')})" if ext else ""
        ref_lbl = "200K" if ver == "4.5" else ("1M" if ver in ("4.6", "4.7", "4.8", "5.5") else None)
        return {
            "key": f"claude-{m.group(2).lower()}-{ver}",
            "quotaGroup": "3p",
            "display": f"Claude {fam} {ver}{sfx}{ext_lbl}",
            "refLabel": ref_lbl,
            "refTokens": None,
            "verified132": False,
            "verified133": False,
            "verified15x": not ext and not word_prefixed,
        }

    norm = re.sub(r"@(?:default|\d{8})$", "", cand, flags=re.I).lower()
    norm = re.sub(r"-+$", "", re.sub(r"[\s()_]+", "-", re.sub(r"(\d)[._-](\d)", r"\1.\2", norm)))

    m = re.match(r"^gemini-3\.8-flash(?:-(n|high|medium|low|tiered))?$", norm)
    if m:
        lbl = _fmt_effort(m.group(1), "" if m.group(1) == "tiered" else effort)
        eff = (m.group(1) or effort or "").lower()
        return {
            "key": "gemini-3.8-flash",
            "quotaGroup": "gemini",
            "display": f"Gemini 3.8 Flash{lbl}",
            "refLabel": "1,048,576",
            "refTokens": 1048576,
            "verified132": False,
            "verified133": not word_prefixed and eff == "high",
            "verified15x": not word_prefixed,
        }

    m = re.match(r"^gemini-4-(hydrogen|argon|carbon|neon)(?:-(n|extra-?high|xhigh|extra|high|medium|low|max))?$", norm)
    if m:
        tier = m.group(1)
        return {
            "key": f"gemini-4-{tier}",
            "quotaGroup": "gemini-argon" if tier == "argon" else "gemini",
            "display": f"Gemini 4 {_title_word(tier)}{_fmt_effort(m.group(2), effort)}",
            "refLabel": "1,048,576",
            "refTokens": 1048576,
            "verified132": False,
            "verified133": False,
            "verified15x": not word_prefixed,
        }

    if re.match(r"^orchestrator(?:-argon)?$", norm):
        return {
            "key": "orchestrator-argon",
            "quotaGroup": "gemini-argon",
            "display": "Orchestrator (Argon)",
            "refLabel": "1,048,576",
            "refTokens": 1048576,
            "verified132": False,
            "verified133": False,
            "verified15x": not word_prefixed,
        }

    m = re.match(
        r"^claude-(opus|sonnet|haiku)-(4(?:\.[5678])?|5\.5)"
        r"(?:-(thinking|extra-?high|xhigh|extra|high|medium|low|max))?(?:-\d{8})?$",
        norm,
    )
    if m:
        fam, ver, peff = m.group(1), m.group(2), m.group(3)
        is132 = not word_prefixed and fam == "sonnet" and ver == "4.6" and (not peff or peff == "thinking")
        ref_lbl = "200K" if ver == "4.5" else "1M"
        return {
            "key": f"claude-{fam}-{ver}",
            "quotaGroup": "3p",
            "display": f"Claude {_title_word(fam)} {ver}{_fmt_effort(peff, effort)}",
            "refLabel": ref_lbl,
            "refTokens": None,
            "verified132": is132,
            "verified133": is132,
            "verified15x": not word_prefixed,
        }

    m = re.match(r"^gpt-oss-120b(?:-(n|high|medium|low))?$", norm)
    if m:
        is132 = not word_prefixed and (not m.group(1) or m.group(1) == "medium")
        return {
            "key": "gpt-oss-120b",
            "quotaGroup": "3p",
            "display": f"GPT-OSS 120B{_fmt_effort(m.group(1), effort)}",
            "refLabel": "131,072",
            "refTokens": 131072,
            "verified132": is132,
            "verified133": is132,
            "verified15x": not word_prefixed,
        }

    if norm == "gemini-flash":
        return {
            "key": "gemini-flash",
            "quotaGroup": "gemini",
            "display": "Gemini Flash",
            "refLabel": None,
            "refTokens": None,
            "verified132": False,
            "verified133": False,
            "verified15x": False,
        }

    m = re.match(r"^gpt-(6\.1-sol|6-astra)(?:-(n|extra-?high|xhigh|extra|high|medium|low|max))?$", norm)
    if m:
        lbl = "GPT-6.1 Sol" if m.group(1) == "6.1-sol" else "GPT-6 Astra"
        return {
            "key": f"gpt-{m.group(1)}",
            "quotaGroup": "3p",
            "display": f"{lbl}{_fmt_effort(m.group(2), effort)}",
            "refLabel": None,
            "refTokens": None,
            "verified132": False,
            "verified133": False,
            "verified15x": False,
        }

    qgroup = (
        "gemini-argon"
        if re.search(r"\bargon\b", cand, re.I)
        else "gemini"
        if re.match(r"^(?:gemini\b|model_google_gemini_)", cand, re.I)
        else "3p"
        if re.match(r"^(?:claude\b|gpt\b|o[134](?:-|$)|perplexity\b)", cand, re.I)
        else None
    )
    return {
        "key": norm or cand.lower(),
        "quotaGroup": qgroup,
        "display": cand,
        "refLabel": None,
        "refTokens": None,
        "verified132": False,
        "verified133": False,
        "verified15x": False,
    }


def compute_cache_rate(model_obj: dict, version: object, inp: int | None, read: int | None, write: int | None, state: object) -> dict:
    if inp is None or read is None or write is None:
        return {"percentage": None, "reason": "missing-or-invalid-counts"}
    # 生成/工具执行中的 0 读取可能是请求计数器尚未刷新，避免把瞬态 0 误报为 0% 命中
    if read == 0 and state in ("thinking", "working", "tool_use", "initializing"):
        return {"percentage": None, "reason": "awaiting-stable-usage"}
    total = inp + read + write
    if total > 9007199254740991:
        return {"percentage": None, "reason": "unsafe-total"}
    if total == 0:
        return {"percentage": None, "reason": "empty-input"}
    if read == 0:
        return {"percentage": 0.0, "reason": None}
    if write != 0:
        return {"percentage": None, "reason": "unverified-cache-write"}
    ver = version if isinstance(version, str) else ""
    is132, is133 = ver == "1.3.2", ver == "1.3.3"
    is15x = bool(CLI_15X_RE.match(ver))
    if not (is132 or is133 or is15x):
        return {"percentage": None, "reason": "unverified-cli-version"}
    raw_id = model_obj.get("id")
    identity = raw_id.strip() if isinstance(raw_id, str) and raw_id.strip() else model_obj.get("display_name")
    ident = identify_model(identity, model_obj.get("effort"))
    ok = ident and (ident["verified15x"] if is15x else ident["verified133"] if is133 else ident["verified132"])
    if not ok:
        return {"percentage": None, "reason": "unverified-model"}
    return {"percentage": (read / total) * 100.0, "reason": None}


def find_conv_id(payload: dict, root: Path) -> str:
    for key in ("conversationId", "conversation_id", "sessionId", "session_id", "id"):
        val = payload.get(key)
        if isinstance(val, str) and val.strip():
            return clean_text(val, 96)
    conv = payload.get("conversation")
    if isinstance(conv, dict) and isinstance(conv.get("id"), str) and conv["id"].strip():
        return clean_text(conv["id"], 96)
    ac = root / "active_conv.txt"
    if ac.exists():
        try:
            s = ac.read_text(encoding="utf-8").strip()
            if s:
                return clean_text(s, 96)
        except Exception:
            pass
    return "default"


def normalize_status(payload: object) -> dict:
    if not isinstance(payload, dict):
        raise ValueError("Invalid status payload")
    ctx = payload.get("context_window") if isinstance(payload.get("context_window"), dict) else {}
    usage = ctx.get("current_usage") if isinstance(ctx.get("current_usage"), dict) else {}
    model = payload.get("model") if isinstance(payload.get("model"), dict) else {}

    model_lbl = clean_text(model.get("display_name") or model.get("id"), 256)
    ident = identify_model(model_lbl, model.get("effort"))
    inp = valid_tok(usage.get("input_tokens"))
    read = valid_tok(usage.get("cache_read_input_tokens"))
    write = valid_tok(usage.get("cache_creation_input_tokens"))
    out = valid_tok(usage.get("output_tokens"))
    tot_in = valid_tok(ctx.get("total_input_tokens"))
    tot_out = valid_tok(ctx.get("total_output_tokens"))
    used = valid_num(ctx.get("used_percentage"))
    rem = valid_num(ctx.get("remaining_percentage"))
    used_pct = used if used is not None else (100.0 - rem if rem is not None and rem <= 100.0 else None)
    cap = valid_tok(ctx.get("context_window_size"))

    raw_quotas = payload.get("quota") if isinstance(payload.get("quota"), dict) else {}
    quotas = []
    for k, raw_q in list(raw_quotas.items())[:16]:
        qid = clean_text(k, 64)
        if not qid:
            continue
        qobj = raw_q if isinstance(raw_q, dict) else {}
        frac = valid_num(qobj.get("remaining_fraction"))
        quotas.append({
            "id": qid,
            "remaining": frac * 100.0 if frac is not None and frac <= 1.0 else None,
            "resetInSeconds": valid_num(qobj.get("reset_in_seconds")),
            "resetTime": parse_iso_ms(qobj.get("reset_time")),
        })

    raw_subs = payload.get("subagents") if isinstance(payload.get("subagents"), list) else []
    subagents = []
    for item in raw_subs[:16]:
        if not isinstance(item, dict):
            continue
        name = clean_text(item.get("name"), 64) or None
        role = clean_text(item.get("role"), 64) or None
        sm_raw = item.get("model")
        sm_ident = identify_model(sm_raw)
        sub_model = clean_text(sm_ident["display"] if sm_ident else sm_raw, 120) or None
        st = clean_text(item.get("status"), 32).lower() or None
        if name or role or sub_model or st:
            subagents.append({"name": name, "role": role, "model": sub_model, "status": st})

    tw = payload.get("terminal_width")
    width = min(500, tw) if isinstance(tw, int) and not isinstance(tw, bool) and tw > 0 else 100
    st_raw = payload.get("agent_state")

    return {
        "model": clean_text(ident["display"] if ident else model_lbl, 120) or None,
        "modelRefLabel": ident["refLabel"] if ident else None,
        "state": st_raw if st_raw in STATES else None,
        "width": width,
        "context": {
            "usedPercentage": used_pct,
            "capacity": cap if cap and cap > 0 else None,
        },
        "cacheReadTokens": read,
        "cacheCreationTokens": write,
        "cacheRate": compute_cache_rate(model, payload.get("version"), inp, read, write, st_raw),
        "inputTokens": inp,
        "outputTokens": out,
        "totalInputTokens": tot_in,
        "totalOutputTokens": tot_out,
        "quotas": quotas,
        "subagents": subagents,
    }


def group_quotas(quotas: list[dict], model_str: str | None) -> list[dict]:
    groups: dict[str, dict] = {}
    for q in quotas:
        qid = q.get("id", "")
        gid, name, win, code = KNOWN_BUCKETS.get(qid, (qid, qid, None, "36"))
        if gid not in groups:
            groups[gid] = {"id": gid, "name": name, "code": code, "known": qid in KNOWN_BUCKETS, "windows": []}
        groups[gid]["windows"].append({**q, "window": win})

    ident = identify_model(model_str) if model_str else None
    target = ident["quotaGroup"] if ident else None
    # 当账号未单独下发 Argon 桶时，Orchestrator / Gemini 4 Argon 自动回退置顶 Gemini 额度桶
    active = target if target in groups else ("gemini" if target == "gemini-argon" and "gemini" in groups else None)
    order = {"gemini": 0, "gemini-argon": 1, "3p": 2}

    res = list(groups.values())
    for g in res:
        g["windows"].sort(key=lambda w: 0 if w["window"] == "5h" else (1 if w["window"] == "周" else 2))
    res.sort(key=lambda g: (0 if g["id"] == active else 1, 0 if g["known"] else 1, order.get(g["id"], 99), g["name"]))
    return res


def countdown(quota: dict, cur_ms: int | None = None) -> str | None:
    now = cur_ms if cur_ms is not None else now_ms()
    rt = quota.get("resetTime")
    secs = max(0.0, (rt - now) / 1000.0) if isinstance(rt, (int, float)) else quota.get("resetInSeconds")
    if secs is None:
        return None
    if secs < 60:
        return "<1m"
    if secs < 3600:
        return f"{math.ceil(secs / 60)}m"
    if secs < 86400:
        return f"{int(secs // 3600)}h{int((secs % 3600) // 60)}m"
    return f"{int(secs // 86400)}d{int((secs % 86400) // 3600)}h"


def compact_num(val: int | float | None) -> str:
    if val is None:
        return "--"
    if val >= 1_000_000:
        s = f"{val / 1_000_000:.1f}".rstrip("0").rstrip(".")
        return f"{s}M"
    if val >= 1_000:
        s = f"{val / 1_000:.1f}".rstrip("0").rstrip(".")
        return f"{s}K"
    return str(int(val))


def fmt_pct(val: float | None) -> str:
    if val is None:
        return "--"
    s = f"{val:.1f}".rstrip("0").rstrip(".")
    return f"{s}%"


def char_width(ch: str) -> int:
    if ch == "\ufe0f":
        return 0
    cat = unicodedata.category(ch)
    if cat in ("Mn", "Me", "Cf"):
        return 0
    cp = ord(ch)
    if cp >= 0x1F300 or unicodedata.east_asian_width(ch) in ("W", "F"):
        return 2
    return 1


def disp_width(text: str) -> int:
    return sum(char_width(c) for c in text)
