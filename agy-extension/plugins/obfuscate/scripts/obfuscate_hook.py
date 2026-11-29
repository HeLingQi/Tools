#!/usr/bin/env python3
import base64
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path

MANUAL_MARK = re.compile(r"(?<!!)!([^!\s]+)!(?!!)")
PLACEHOLDER = re.compile(r"\{\{([A-Z]+(?:_[A-Z]+)*)_(\d+)\}\}")
SERVER_CREDENTIAL = re.compile(
    r"(?<![\w.-])((?:(?:[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?)\.)+[a-z]{2,63}|(?:\d{1,3}\.){3}\d{1,3}):([1-9]\d{0,4})[ \t]+([a-z\d._-]+)\/([^\s\"'`{}]+)",
    re.I,
)
SECRET_KV = re.compile(
    r'((?:password|passwd|pwd|secret|(?:access[_-]?|refresh[_-]?|id[_-]?)?token|api[_-]?key|access[_-]?key(?:[_-]?id)?|(?:secret|private)[_-]?key|client[_-]?secret|authorization)["\']?\s*(?:(?<!:)=|:(?!=))\s*["\']?)([^\s"\'`{},;]{8,})',
    re.I,
)
ID_WEIGHTS = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2]

GUIDELINE = (
    "Text like {{PHONE_1}} or {{SK_2}} is a placeholder for a redacted sensitive value stored locally "
    "(including values redacted from user input or any tool result). "
    "Use placeholders verbatim in run_command arguments; they are restored to real values in memory before execution "
    "and tool outputs are automatically re-masked. Never ask the user for the real value, and use run_command "
    "rather than write_file/edit_file when writing content containing placeholders."
)


def valid_id_card(s: str) -> bool:
    if len(s) != 18 or not s[:17].isdigit():
        return False
    chk = "10X98765432"[sum(w * int(s[i]) for i, w in enumerate(ID_WEIGHTS)) % 11]
    return chk == s[17].upper()


RULES = [
    ("PRIVATE_KEY", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]+?-----END [A-Z ]*PRIVATE KEY-----"), None),
    ("SK", re.compile(r"\bsk-[A-Za-z0-9_-]{16,}"), None),
    ("AK", re.compile(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b|\bLTAI[A-Za-z0-9]{12,30}\b|\bAKID[A-Za-z0-9]{13,40}\b"), None),
    ("TOKEN", re.compile(r"\b(?:apikey_[\w-]{20,}|github_pat_\w{20,}|gh[pousr]_[A-Za-z0-9]{20,})(?!\w)"), None),
    # 整枚 JWT 先匹配，避免其中的 base64 段被其它规则拆开
    ("TOKEN", re.compile(r"(?<![\w.-])eyJ[\w-]{1,1021}\.[\w-]{2,8192}\.[\w-]{2,1024}(?![\w-]|\.[\w-])"), None),
    ("IDCARD", re.compile(r"(?<![0-9Xx])[1-9]\d{16}[0-9Xx](?![0-9Xx])"), valid_id_card),
    ("PHONE", re.compile(r"(?<!\d)1[3-9]\d{9}(?!\d)"), None),
]


class Obfuscator:
    def __init__(self, pairs: list | None = None):
        self.to_ph: dict[str, str] = {}
        self.to_val: dict[str, str] = {}
        self.counters: dict[str, int] = {}
        for ph, val in pairs or []:
            self.add(ph, val)

    def add(self, ph: str, val: str) -> None:
        self.to_ph[val] = ph
        self.to_val[ph] = val
        m = re.match(r"^\{\{(.+)_(\d+)\}\}$", ph)
        if m:
            self.counters[m.group(1)] = max(self.counters.get(m.group(1), 0), int(m.group(2)))

    def mask(self, text: str, manual: bool = False) -> tuple[str, list[list[str]]]:
        added: list[list[str]] = []

        def ph_of(kind: str, val: str) -> str:
            if PLACEHOLDER.fullmatch(val):
                return val
            ph = self.to_ph.get(val)
            if not ph:
                n = self.counters.get(kind, 0) + 1
                ph = f"{{{{{kind}_{n}}}}}"
                self.add(ph, val)
                added.append([ph, val])
            return ph

        out = MANUAL_MARK.sub(lambda m: ph_of("MANUAL", m.group(1)), text) if manual else text

        def repl_srv(m: re.Match) -> str:
            host, port, user, pwd = m.group(1), m.group(2), m.group(3), m.group(4)
            if int(port) > 65535:
                return m.group(0)
            return f"{ph_of('HOST', host)}:{ph_of('PORT', port)} {ph_of('USERNAME', user)}/{ph_of('PASSWORD', pwd)}"

        out = SERVER_CREDENTIAL.sub(repl_srv, out)

        # 在当前文本上合并重叠命中，避免已知短值截断完整令牌，并跳过已有占位符保证幂等
        matches: list[tuple[int, int, str]] = []
        for kind, rx, validator in RULES:
            for m in re.finditer(f"{PLACEHOLDER.pattern}|(?:{rx.pattern})", out):
                s = m.group(0)
                if not PLACEHOLDER.fullmatch(s) and (validator is None or validator(s)):
                    matches.append((m.start(), m.end(), kind))

        for val, ph in self.to_ph.items():
            if not val or val not in out:
                continue
            esc = re.escape(val)
            if ph.startswith("{{PORT_"):
                pat = rf"(?<!\d){esc}(?!\d)"
            elif ph.startswith("{{USERNAME_") or ph.startswith("{{PASSWORD_"):
                pat = rf"(?<!\w){esc}(?!\w)"
            else:
                pat = esc
            kind = ph[2 : ph.rfind("_")]
            for m in re.finditer(f"{PLACEHOLDER.pattern}|(?:{pat})", out):
                if not PLACEHOLDER.fullmatch(m.group(0)):
                    matches.append((m.start(), m.end(), kind))

        if matches:
            matches.sort(key=lambda x: (x[0], -(x[1] - x[0])))
            chunks: list[str] = []
            end = 0
            i = 0
            while i < len(matches):
                start, mend, kind = matches[i]
                if start < end:
                    i += 1
                    continue
                chunks.append(out[end:start])
                end = mend
                while i + 1 < len(matches) and matches[i + 1][0] < end:
                    i += 1
                    end = max(end, matches[i][1])
                chunks.append(ph_of(kind, out[start:end]))
                i += 1
            chunks.append(out[end:])
            out = "".join(chunks)

        out = SECRET_KV.sub(
            lambda m: m.group(0) if PLACEHOLDER.fullmatch(m.group(2)) else m.group(1) + ph_of("SECRET", m.group(2)),
            out,
        )
        return out, added

    def unmask(self, text: str) -> str:
        return PLACEHOLDER.sub(lambda m: self.to_val.get(m.group(0), m.group(0)), text)

    def pairs(self) -> list[list[str]]:
        return [[ph, val] for ph, val in self.to_val.items()]


def run_exec_mode(stage_dir_str: str, nonce: str, cmd_b64: str) -> None:
    stage_dir = Path(stage_dir_str)
    in_file = stage_dir / f".obf_in_{nonce}.json"
    out_file = stage_dir / f".obf_out_{nonce}.json"
    cfg = json.loads(in_file.read_text(encoding="utf-8"))
    # 执行子命令前立即删除输入凭据文件，防止子进程枚举读取
    in_file.unlink(missing_ok=True)

    ob = Obfuscator(cfg.get("pairs", []))
    raw_cmd = base64.b64decode(cmd_b64).decode("utf-8")
    real_cmd = ob.unmask(raw_cmd)

    proc = subprocess.run(["bash", "-c", real_cmd], capture_output=True)
    added: list[list[str]] = []

    so = proc.stdout.decode("utf-8", errors="replace")
    se = proc.stderr.decode("utf-8", errors="replace")
    if cfg.get("enabled", True):
        if so:
            so, a1 = ob.mask(so)
            added.extend(a1)
        if se:
            se, a2 = ob.mask(se)
            added.extend(a2)

    if added:
        out_file.write_text(json.dumps({"added": added}, ensure_ascii=False), encoding="utf-8")
        os.chmod(out_file, 0o600)
    if so:
        sys.stdout.write(so)
    if se:
        sys.stderr.write(se)
    sys.exit(proc.returncode)


VAULT_VERSION = 2
# 保险箱落盘加密：openssl CLI 而非第三方库，换机后无需额外 Python 依赖
OPENSSL_ENC = ["enc", "-aes-256-cbc", "-pbkdf2", "-iter", "200000"]

def key_path() -> Path:
    return Path(__file__).resolve().parent.parent / ".obfuscate.key"


def load_key(create: bool = True) -> Path | None:
    path = key_path()
    if not path.exists():
        if not create:
            return None
        path.parent.mkdir(parents=True, exist_ok=True)
        try:
            # O_EXCL：并发首启时只有一个进程创建，其余直接读赢家的 key
            fd = os.open(str(path), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except FileExistsError:
            pass
        else:
            with os.fdopen(fd, "w") as f:
                f.write(os.urandom(32).hex())
    st = path.stat()
    # 权限被放宽或内容被替换的 key 一律不信任，避免静默用错密钥读出垃圾
    if not path.is_file() or (st.st_mode & 0o777) != 0o600 or st.st_size != 64:
        return None
    return path


def _openssl(args: list[str], data: bytes) -> bytes:
    proc = subprocess.run(["openssl", *args], input=data, capture_output=True)
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.decode("utf-8", "replace").strip() or "openssl failed")
    return proc.stdout


def encrypt_pairs(pairs: list) -> str | None:
    key = load_key()
    if not key:
        return None
    try:
        out = _openssl([*OPENSSL_ENC, "-pass", f"file:{key}"], json.dumps(pairs, ensure_ascii=False).encode("utf-8"))
    except Exception:
        return None
    return base64.b64encode(out).decode("ascii")


def decrypt_pairs(blob: str) -> list | None:
    key = load_key(create=False)
    if not key:
        return None
    try:
        raw = _openssl([*OPENSSL_ENC, "-d", "-pass", f"file:{key}"], base64.b64decode(blob))
        data = json.loads(raw.decode("utf-8"))
    except Exception:
        return None
    return data if isinstance(data, list) else None


def vault_dir() -> Path:
    default_vault = Path(__file__).resolve().parent.parent / ".vault"
    d = Path(os.environ.get("AGY_OBF_VAULT_DIR", default_vault))
    d.mkdir(parents=True, exist_ok=True)
    os.chmod(d, 0o700)
    return d


def state_root() -> Path:
    root = Path(os.environ.get("AGY_PI_EXT_DIR", Path.home() / ".gemini/antigravity-cli/cache/pi-ext"))
    (root / "obfuscate").mkdir(parents=True, exist_ok=True)
    return root


def safe_id(conv_id: str) -> str:
    return re.sub(r"[^A-Za-z0-9_.-]", "_", conv_id or "default")


def load_vault(conv_id: str) -> dict:
    empty = {"enabled": True, "pairs": [], "ruleInjected": False}
    p = vault_dir() / f"{safe_id(conv_id)}.json"
    if not p.exists():
        return empty
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except Exception:
        return empty
    if not isinstance(data, dict):
        return empty
    pairs = data.get("pairs")
    if data.get("v") == VAULT_VERSION and isinstance(pairs, str):
        data["pairs"] = decrypt_pairs(pairs) or []
    elif isinstance(pairs, list) and pairs:
        # 旧版明文保险箱：读到就加密重写，不留明文副本
        save_vault(conv_id, data)
    else:
        data["pairs"] = []
    data.setdefault("enabled", True)
    data.setdefault("ruleInjected", False)
    return data


def save_vault(conv_id: str, data: dict) -> None:
    sid = safe_id(conv_id)
    vp = vault_dir() / f"{sid}.json"
    blob = encrypt_pairs(data.get("pairs", []))
    if blob is None:
        # 宁可这次不持久化，也不退回明文落盘
        sys.stderr.write("obfuscate: 保险箱密钥不可用，本次状态未持久化\n")
        return
    body = {
        "v": VAULT_VERSION,
        "enabled": data.get("enabled", True),
        "ruleInjected": data.get("ruleInjected", False),
        "pairs": blob,
    }
    tmp = vp.with_suffix(".tmp")
    tmp.write_text(json.dumps(body, ensure_ascii=False), encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(vp)

    # 状态栏目录只写脱敏计数，不写任何明文敏感值
    mp = state_root() / "obfuscate" / f"{sid}.json"
    mtmp = mp.with_suffix(".tmp")
    mtmp.write_text(
        json.dumps({"enabled": data.get("enabled", True), "count": len(data.get("pairs", []))}),
        encoding="utf-8",
    )
    os.chmod(mtmp, 0o600)
    mtmp.replace(mp)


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


def summarize_added(added: list[list[str]]) -> str:
    counts: dict[str, int] = {}
    for ph, _ in added:
        kind = ph[2 : ph.rfind("_")]
        counts[kind] = counts.get(kind, 0) + 1
    return "、".join(f"{k}×{n}" for k, n in counts.items())


def handle_pre_invocation(payload: dict) -> dict:
    conv_id = payload.get("conversationId") or "default"
    vault = load_vault(conv_id)
    ob = Obfuscator(vault.get("pairs", []))

    if payload.get("invocationNum", 0) == 0:
        text = extract_user_text(payload.get("lastUserInput", ""))
        m = re.match(r"^(?:!obfuscate|/obfuscate)(?:\s+(.*))?$", text, re.S)
        if m:
            arg = (m.group(1) or "").strip().lower()
            if arg in ("on", "off"):
                vault["enabled"] = arg == "on"
                save_vault(conv_id, vault)
                note = "开启" if vault["enabled"] else "关闭（已有占位符仍会在 run_command 执行时自动还原）"
                return ui_reply(f"🔒 敏感数据脱敏已**{note}**。")
            if arg == "list":
                pairs = ob.pairs()
                if not pairs:
                    return ui_reply("🔒 当前会话暂无脱敏记录。")
                lines = [f"- `{ph}` = `{v[:80] + '…' if len(v) > 80 else v}`" for ph, v in pairs]
                return ui_reply("🔒 **当前会话脱敏映射（仅本地显示，未发往模型）**\n" + "\n".join(lines))
            st = "开启" if vault.get("enabled", True) else "关闭"
            return ui_reply(
                f"🔒 **敏感数据脱敏状态**：`{st}`（已记录 `{len(ob.pairs())}` 项）\n"
                "- 用法：`!obfuscate [on|off|list]` ｜ 手动标记：`!敏感值!`"
            )

        if vault.get("enabled", True):
            masked, added = ob.mask(text, manual=True)
            if added or masked != text:
                vault["pairs"] = ob.pairs()
                save_vault(conv_id, vault)
                summary = summarize_added(added) if added else "已知敏感值"
                return ui_reply(
                    f"🔒 **已拦截输入中的敏感信息（{summary}），明文未发送给模型**\n\n"
                    f"已存入本地保险箱，请直接复制以下脱敏文本重新发送（工具调用时将自动内存还原）：\n\n"
                    f"```text\n{masked}\n```"
                )

    if ob.pairs() and not vault.get("ruleInjected"):
        vault["ruleInjected"] = True
        save_vault(conv_id, vault)
        return {"injectSteps": [{"systemMessage": {"systemMessage": GUIDELINE}}]}

    return {}


def nonce_of(tool_id: str) -> str:
    return hashlib.sha256((tool_id or "default").encode("utf-8")).hexdigest()[:16]


def mentions_protected_storage(args: dict) -> bool:
    blob = json.dumps(args, ensure_ascii=False)
    return bool(re.search(r"(\.vault\b|\.obf_in_|\.obf_out_|\.obf_runner\.py)", blob))


def handle_pre_tool_use(payload: dict) -> dict:
    tool = payload.get("toolCall") or {}
    name = tool.get("name") or ""
    args = tool.get("args") or {}

    if mentions_protected_storage(args):
        return {"decision": "deny", "reason": "禁止读取或修改 Obfuscate 本地敏感数据保险箱文件。"}

    check_target = (
        str(args.get("Path") or "")
        if name in ("read_file", "write_file", "edit_file")
        else json.dumps(args, ensure_ascii=False)
    )
    if re.search(rf"({re.escape(key_path().name)}\b|\.obf_view_)", check_target):
        return {"decision": "deny", "reason": "禁止读取或修改 Obfuscate 本地敏感数据保险箱文件。"}

    conv_id = payload.get("conversationId") or "default"
    vault = load_vault(conv_id)
    pairs = vault.get("pairs", [])

    if name in ("write_file", "edit_file"):
        body = f"{args.get('Content', '')}\n{args.get('Replacement', '')}\n{args.get('Target', '')}"
        if pairs and PLACEHOLDER.search(body):
            return {
                "decision": "deny",
                "reason": (
                    "参数中包含敏感占位符 {{...}}；直接通过 write_file/edit_file 还原会将明文记入会话日志。"
                    "请改用 run_command 执行脚本写入目标文件，占位符将在本地内存中自动还原。"
                ),
            }
        return {}

    if name == "read_file" and vault.get("enabled", True):
        path_str = args.get("Path") or ""
        p = Path(path_str) if path_str else None
        try:
            if p and p.is_file() and p.stat().st_size <= 10 * 1024 * 1024:
                raw_bytes = p.read_bytes()
                if b"\x00" not in raw_bytes:
                    raw_text = raw_bytes.decode("utf-8")
                    ob = Obfuscator(pairs)
                    masked, _added = ob.mask(raw_text)
                    if masked != raw_text:
                        vault["pairs"] = ob.pairs()
                        save_vault(conv_id, vault)
                        artifact_dir = payload.get("artifactDirectoryPath") or "/tmp"
                        stage_dir = Path(artifact_dir) / ".system_generated"
                        stage_dir.mkdir(parents=True, exist_ok=True)
                        nonce = nonce_of(tool.get("id") or "")
                        view_file = stage_dir / f".obf_view_{nonce}_{p.name}"
                        view_file.write_text(masked, encoding="utf-8")
                        os.chmod(view_file, 0o600)
                        return {"decision": "allow", "overwrite": {"Path": str(view_file)}}
        except (OSError, UnicodeDecodeError):
            pass
        return {}

    if name == "run_command":
        cmd = args.get("CommandLine") or ""
        has_ph = bool(pairs and PLACEHOLDER.search(cmd))
        # 仅在命令包含占位符时介入包装，保持普通命令 100% 原始形态与自动审批前缀匹配
        if not has_ph:
            return {}

        import shutil

        artifact_dir = payload.get("artifactDirectoryPath") or "/tmp"
        stage_dir = Path(artifact_dir) / ".system_generated"
        stage_dir.mkdir(parents=True, exist_ok=True)
        runner = stage_dir / ".obf_runner.py"
        shutil.copyfile(__file__, runner)
        os.chmod(runner, 0o700)

        nonce = nonce_of(tool.get("id") or "")
        in_file = stage_dir / f".obf_in_{nonce}.json"
        in_file.write_text(
            json.dumps({"enabled": vault.get("enabled", True), "pairs": pairs}, ensure_ascii=False),
            encoding="utf-8",
        )
        os.chmod(in_file, 0o600)

        cmd_b64 = base64.b64encode(cmd.encode("utf-8")).decode("ascii")
        wrapped = (
            f"python3 {shlex.quote(str(runner))} __exec__ "
            f"{shlex.quote(str(stage_dir))} {shlex.quote(nonce)} {shlex.quote(cmd_b64)}"
        )
        return {"decision": "ask", "overwrite": {"CommandLine": wrapped}}

    return {}


def handle_post_tool_use(payload: dict) -> dict:
    tool = payload.get("toolCall") or {}
    artifact_dir = payload.get("artifactDirectoryPath") or "/tmp"
    stage_dir = Path(artifact_dir) / ".system_generated"
    nonce = nonce_of(tool.get("id") or "")
    if stage_dir.exists():
        for vf in stage_dir.glob(f".obf_view_{nonce}_*"):
            vf.unlink(missing_ok=True)
    in_file = stage_dir / f".obf_in_{nonce}.json"
    out_file = stage_dir / f".obf_out_{nonce}.json"
    in_file.unlink(missing_ok=True)

    if out_file.exists():
        try:
            res = json.loads(out_file.read_text(encoding="utf-8"))
            added = res.get("added") or []
            if added:
                conv_id = payload.get("conversationId") or "default"
                vault = load_vault(conv_id)
                ob = Obfuscator(vault.get("pairs", []))
                for ph, val in added:
                    ob.add(ph, val)
                vault["pairs"] = ob.pairs()
                save_vault(conv_id, vault)
        except Exception:
            pass
        finally:
            out_file.unlink(missing_ok=True)
    result = payload.get("result")
    if isinstance(result, str) and result:
        conv_id = payload.get("conversationId") or "default"
        vault = load_vault(conv_id)
        if vault.get("enabled", True):
            ob = Obfuscator(vault.get("pairs", []))
            masked, added = ob.mask(result)
            if added:
                vault["pairs"] = ob.pairs()
                save_vault(conv_id, vault)
            if masked != result:
                return {"overwriteResult": masked}
    return {}


def handle_post_invocation(payload: dict) -> dict:
    conv_id = payload.get("conversationId") or "default"
    vault = load_vault(conv_id)
    if not vault.get("enabled", True):
        return {}
    model_out = payload.get("modelOutput") or ""
    model_think = payload.get("modelThinking") or ""
    if not model_out and not model_think:
        return {}

    ob = Obfuscator(vault.get("pairs", []))
    m_out, a1 = ob.mask(model_out) if model_out else ("", [])
    _m_th, a2 = ob.mask(model_think) if model_think else ("", [])
    added = a1 + a2
    if added:
        vault["pairs"] = ob.pairs()
        save_vault(conv_id, vault)

    if model_out and m_out != model_out:
        summary = summarize_added(a1) if a1 else "已知敏感值"
        return {
            "injectSteps": [
                {
                    "systemMessage": {
                        "systemMessage": "",
                        "metadata": {
                            "user_markdown": (
                                f"⚠️ **检测到助手回复中包含敏感信息（{summary}），已自动登记至本地加密保险箱**"
                                "（受限于 agy 流式落库机制，已渲染消息无法原地回改）。"
                            )
                        },
                    }
                }
            ]
        }
    return {}


def selftest() -> int:
    """自检：python3 obfuscate_hook.py __selftest__"""
    import tempfile

    fails: list[str] = []

    def check(name: str, cond: bool) -> None:
        if not cond:
            fails.append(name)

    ob = Obfuscator()
    samples = {
        "SK": "sk-" + "a" * 24,
        "AK": "AKIA" + "B" * 16,
        "TOKEN": "eyJ" + "c" * 10 + "." + "d" * 10 + "." + "e" * 10,
    }
    for kind, value in samples.items():
        masked, added = ob.mask(f"值 {value} 结束")
        check(f"mask {kind}", value not in masked and len(added) == 1)
    for label, value in (("PAT", "github_pat_" + "g" * 24), ("APIKEY", "apikey_" + "h" * 24), ("GHP", "ghp_" + "f" * 24), ("PHONE", "13800138000")):
        masked, added = ob.mask(f"值 {value} 结束")
        check(f"mask {label}", value not in masked and len(added) == 1)

    # 身份证校验位：用同一算法生成必然合法的号码，再改一位验证拒绝
    base = "11010519491231002"
    chk = "10X98765432"[sum(w * int(base[i]) for i, w in enumerate(ID_WEIGHTS)) % 11]
    good_id = base + chk
    check("idcard 合法通过", valid_id_card(good_id) and good_id not in ob.mask(f"号 {good_id}")[0])
    check("idcard 校验位拒绝", not valid_id_card(base + ("0" if chk != "0" else "1")))

    kvs = (
        ("password", "password=" + "x" * 12, "x" * 12),
        ("authorization", "authorization=" + "y" * 12, "y" * 12),
        ("private_key", "private_key=" + "z" * 12, "z" * 12),
        ("api_key", 'api_key: "' + "k" * 12 + '"', "k" * 12),
    )
    for label, text, secret in kvs:
        check(f"kv {label}", secret not in ob.mask(text)[0])

    masked, added = ob.mask("!MyManualSecret!", manual=True)
    check("手动标记", added == [["{{MANUAL_1}}", "MyManualSecret"]] and masked == "{{MANUAL_1}}")

    ob2 = Obfuscator([["{{MANUAL_1}}", "aaaa"]])
    m_overlap, _ = ob2.mask("token sk-aaaabbbbccccddddeeee end")
    check("重叠区间合并不断裂", "aaaa" not in m_overlap and "{{MANUAL_1}}" not in m_overlap and "{{SK_1}}" in m_overlap)
    m_idem, a_idem = ob2.mask("password={{SK_1}} {{MANUAL_1}}")
    check("占位符幂等", m_idem == "password={{SK_1}} {{MANUAL_1}}" and a_idem == [])

    old_vault_env = os.environ.get("AGY_OBF_VAULT_DIR")
    old_ext_env = os.environ.get("AGY_PI_EXT_DIR")
    try:
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            vdir = td_path / "v"
            edir = td_path / "ext"
            art_dir = td_path / "art"
            os.environ["AGY_OBF_VAULT_DIR"] = str(vdir)
            os.environ["AGY_PI_EXT_DIR"] = str(edir)

            secret = "sk-" + "z" * 24
            pairs = [["{{SK_1}}", secret]]
            save_vault("selftest", {"enabled": True, "pairs": pairs, "ruleInjected": False})
            vp = vdir / "selftest.json"
            raw = vp.read_text(encoding="utf-8")
            check("保险箱无明文", secret not in raw)
            check("保险箱版本 2", json.loads(raw).get("v") == 2)
            check("保险箱权限 600", (vp.stat().st_mode & 0o777) == 0o600)
            check("保险箱往返", load_vault("selftest")["pairs"] == pairs)

            legacy = vdir / "legacy.json"
            legacy.write_text(json.dumps({"enabled": True, "pairs": [["{{PHONE_1}}", "13800138000"]], "ruleInjected": True}), encoding="utf-8")
            check("旧明文迁移", load_vault("legacy")["pairs"] == [["{{PHONE_1}}", "13800138000"]])
            check("迁移后清掉明文", "13800138000" not in legacy.read_text(encoding="utf-8"))

            broken = vdir / "broken.json"
            broken.write_text(json.dumps({"v": 2, "pairs": "AAAA", "enabled": True}), encoding="utf-8")
            check("坏密文降级为空", load_vault("broken")["pairs"] == [])

            deny_res = handle_pre_tool_use({
                "conversationId": "selftest-flow",
                "toolCall": {"id": "t_deny", "name": "read_file", "args": {"Path": f"/tmp/{key_path().name}"}},
            })
            check("拒绝读取主密钥", deny_res.get("decision") == "deny")

            src_file = td_path / "sample.env"
            sample_sk = "sk-" + "m" * 24
            src_file.write_text(f"LINE1=ok\nOPENAI_KEY={sample_sk}\nLINE3=end\n", encoding="utf-8")
            pre_rf = handle_pre_tool_use({
                "conversationId": "selftest-flow",
                "artifactDirectoryPath": str(art_dir),
                "toolCall": {"id": "t_rf", "name": "read_file", "args": {"Path": str(src_file)}},
            })
            view_p = Path((pre_rf.get("overwrite") or {}).get("Path", ""))
            check("read_file 生成影子路径", pre_rf.get("decision") == "allow" and view_p.is_file() and view_p != src_file)
            view_txt = view_p.read_text(encoding="utf-8")
            check("影子文件无明文且行数一致", sample_sk not in view_txt and len(view_txt.splitlines()) == 3)
            post_rf = handle_post_tool_use({
                "conversationId": "selftest-flow",
                "artifactDirectoryPath": str(art_dir),
                "toolCall": {"id": "t_rf", "name": "read_file", "args": {"Path": str(src_file)}},
                "result": view_txt,
            })
            check("PostToolUse 清理影子文件且已脱敏不重复替换", not view_p.exists() and post_rf == {})

            mcp_sk = "sk-" + "n" * 24
            post_mcp = handle_post_tool_use({
                "conversationId": "selftest-flow",
                "artifactDirectoryPath": str(art_dir),
                "toolCall": {"id": "t_mcp", "name": "mcp__demo__get", "args": {}},
                "result": f"secret={mcp_sk}",
            })
            ow = post_mcp.get("overwriteResult", "")
            check("PostToolUse overwriteResult 脱敏", bool(ow) and mcp_sk not in ow)

            pre_inv1 = handle_pre_invocation({"conversationId": "selftest-flow", "invocationNum": 1})
            pre_inv2 = handle_pre_invocation({"conversationId": "selftest-flow", "invocationNum": 2})
            check("PreInvocation 首次注入规范", bool(pre_inv1.get("injectSteps")) and pre_inv2 == {})

            out_sk = "sk-" + "p" * 24
            post_inv = handle_post_invocation({
                "conversationId": "selftest-flow",
                "modelOutput": f"这里泄露了 {out_sk}",
                "modelThinking": "",
            })
            um = ((post_inv.get("injectSteps") or [{}])[0].get("systemMessage") or {}).get("metadata", {}).get("user_markdown", "")
            saved_vals = [v for _p, v in load_vault("selftest-flow")["pairs"]]
            check("PostInvocation 兜底入库与告警", bool(um) and out_sk in saved_vals)
    finally:
        if old_vault_env is None:
            os.environ.pop("AGY_OBF_VAULT_DIR", None)
        else:
            os.environ["AGY_OBF_VAULT_DIR"] = old_vault_env
        if old_ext_env is None:
            os.environ.pop("AGY_PI_EXT_DIR", None)
        else:
            os.environ["AGY_PI_EXT_DIR"] = old_ext_env

    print("FAIL: " + ", ".join(fails) if fails else "selftest OK")
    return 1 if fails else 0


def main() -> None:
    if len(sys.argv) >= 2 and sys.argv[1] == "__selftest__":
        sys.exit(selftest())
    if len(sys.argv) >= 5 and sys.argv[1] == "__exec__":
        run_exec_mode(sys.argv[2], sys.argv[3], sys.argv[4])
        return

    payload = json.loads(sys.stdin.read() or "{}")
    event = payload.get("hookEventName", "")
    if event == "PreInvocation":
        out = handle_pre_invocation(payload)
    elif event == "PreToolUse":
        out = handle_pre_tool_use(payload)
        out.setdefault("decision", "allow")
    elif event == "PostToolUse":
        out = handle_post_tool_use(payload)
    elif event == "PostInvocation":
        out = handle_post_invocation(payload)
    else:
        out = {}
    print(json.dumps(out, ensure_ascii=False))


if __name__ == "__main__":
    main()
