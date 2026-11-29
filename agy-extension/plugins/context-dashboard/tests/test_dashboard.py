#!/usr/bin/env python3
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

PLUGIN_DIR = Path(__file__).resolve().parent.parent
SCRIPTS_DIR = PLUGIN_DIR / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from core import compute_cache_rate, disp_width, group_quotas, identify_model, normalize_status


def run_cmd(script: Path, stdin_text: str = "", args: list[str] | None = None, env_extra: dict | None = None) -> subprocess.CompletedProcess:
    env = os.environ.copy()
    if env_extra:
        env.update(env_extra)
    return subprocess.run(
        [sys.executable, str(script), *(args or [])],
        input=stdin_text,
        text=True,
        capture_output=True,
        env=env,
        timeout=10,
    )


def test_models_and_cache() -> None:
    m1 = identify_model("gemini-4-carbon-medium")
    assert m1 and m1["display"] == "Gemini 4 Carbon (Medium)" and m1["quotaGroup"] == "gemini" and m1["verified15x"] is True
    assert m1["refTokens"] == 1048576

    m1b = identify_model("Gemini 4 Neon (High)")
    assert m1b and m1b["display"] == "Gemini 4 Neon (High)" and m1b["quotaGroup"] == "gemini" and m1b["verified15x"] is True
    assert m1b["refTokens"] == 1048576
    r_neon = compute_cache_rate({"id": "Gemini 4 Neon (High)"}, "1.5.14", 2000, 18000, 0, "working")
    assert abs(r_neon["percentage"] - 90.0) < 1e-6

    m2 = identify_model("MODEL_CLAUDE_4_5_SONNET_THINKING")
    assert m2 and m2["display"] == "Claude Sonnet 4.5 (Thinking)" and m2["refLabel"] == "200K" and m2["verified15x"] is True

    m3 = identify_model("claude-opus-5-5-high")
    assert m3 and m3["display"] == "Claude Opus 5.5 (High)" and m3["refLabel"] == "1M" and m3["verified15x"] is True

    m4 = identify_model("word/gemini-4-hydrogen-high")
    assert m4 and m4["verified15x"] is False

    m5 = identify_model("MODEL_CLAUDE_4_6_SONNET_THINKING_BYOK")
    assert m5 and m5["verified15x"] is False and "BYOK" in m5["display"]

    # 1.5.9 正常分离计数缓存率
    r_ok = compute_cache_rate({"id": "gemini-4-carbon-medium"}, "1.5.9", 200, 1800, 0, "idle")
    assert abs(r_ok["percentage"] - 90.0) < 1e-6

    # 忙碌状态下 0 读取返回 awaiting-stable-usage
    r_busy = compute_cache_rate({"id": "gemini-4-carbon-medium"}, "1.5.9", 200, 0, 0, "working")
    assert r_busy["percentage"] is None and r_busy["reason"] == "awaiting-stable-usage"

    # 就绪状态下 0 读取返回明确 0%
    r_zero = compute_cache_rate({"id": "gemini-4-carbon-medium"}, "1.5.9", 200, 0, 0, "idle")
    assert r_zero["percentage"] == 0.0

    # 非零缓存写入安全回退
    r_write = compute_cache_rate({"id": "gemini-4-carbon-medium"}, "1.5.9", 200, 1800, 50, "idle")
    assert r_write["percentage"] is None and r_write["reason"] == "unverified-cache-write"

    # bool 值不得被识别为有效整数计数器
    norm = normalize_status({
        "version": "1.5.9",
        "model": {"id": "gemini-4-argon-high"},
        "context_window": {
            "used_percentage": True,
            "current_usage": {"input_tokens": True, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 0},
        },
        "quota": {"\x1b[31mgemini-5h": {"remaining_fraction": 0.5, "reset_in_seconds": 600}},
    })
    assert norm["context"]["usedPercentage"] is None
    assert norm["inputTokens"] is None
    assert norm["cacheRate"]["percentage"] is None
    assert norm["quotas"][0]["id"] == "gemini-5h"

    # Argon 模型在无独立 Argon 桶时回退置顶 Gemini 桶
    gs = group_quotas(
        [{"id": "3p-5h", "remaining": 80.0}, {"id": "gemini-5h", "remaining": 60.0}],
        "Gemini 4 Argon (High)",
    )
    assert gs[0]["id"] == "gemini"


def test_statusline_and_hooks() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        ext_dir = Path(tmp) / "pi-ext"
        brain_dir = Path(tmp) / "brain"
        (ext_dir / "speed").mkdir(parents=True)
        (ext_dir / "verify").mkdir(parents=True)
        (ext_dir / "obfuscate").mkdir(parents=True)

        conv_id = "conv-test-01"
        (ext_dir / "active_conv.txt").write_text(conv_id, encoding="utf-8")
        (ext_dir / "speed" / f"{conv_id}.json").write_text(
            json.dumps({"generating": False, "lastStats": {"genTps": 42.6, "overallTps": 38.1, "output": 512, "durationMs": 13400}}),
            encoding="utf-8",
        )
        (ext_dir / "verify" / f"{conv_id}.json").write_text(
            json.dumps({"command": "pytest", "status": "通过"}),
            encoding="utf-8",
        )
        (ext_dir / "obfuscate" / f"{conv_id}.json").write_text(
            json.dumps({"enabled": True, "count": 3}),
            encoding="utf-8",
        )

        env = {"AGY_PI_EXT_DIR": str(ext_dir), "AGY_BRAIN_DIR": str(brain_dir)}
        status_script = SCRIPTS_DIR / "statusline.py"
        hook_script = SCRIPTS_DIR / "dashboard_hook.py"

        # 1. 预览与宽度自适应校验
        for w in (120, 75, 42):
            res = run_cmd(status_script, args=["--preview", "--no-color", "--width", str(w)], env_extra=env)
            assert res.returncode == 0, res.stderr
            lines = res.stdout.rstrip("\n").split("\n")
            assert len(lines) == 2
            for ln in lines:
                assert disp_width(ln) <= w, f"Line exceeded width {w}: {disp_width(ln)} -> {ln}"
            if w == 120:
                assert lines[0].startswith("Gemini 4 Carbon (Medium) │ ")
                assert "42.6 tok/s" in lines[0] and "verify:通过" in lines[0] and "obf:3" in lines[0]
                assert "↻" not in lines[1] and "(2h15m)" in lines[1]
                assert "Gemini" in lines[1] and "Argon" in lines[1] and "Claude" in lines[1]

        # 2. 非法输入校验（数组、坏 JSON、空非法文本）
        for bad in ("not-json", "[1, 2, 3]"):
            bad_res = run_cmd(status_script, stdin_text=bad, env_extra=env)
            assert bad_res.returncode == 1
            assert "上下文 --" in bad_res.stdout and "Traceback" not in bad_res.stdout

        # 3. 验证 working 状态下新请求也能实时结算 tok/s（且无速度时不显示 "... tok/s"）
        pre_in = {
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "conversationId": conv_id,
            "lastUserInput": "<USER_REQUEST>继续执行</USER_REQUEST>",
        }
        assert json.loads(run_cmd(hook_script, stdin_text=json.dumps(pre_in), env_extra=env).stdout) == {}
        # 模拟 2 秒前发起的模型请求刚完成一步，宿主仍处于多步循环的 working 状态，输出 120 tokens -> ~60 tok/s
        timing_p = ext_dir / "context-dashboard" / f"timing_{conv_id}.json"
        t_obj = json.loads(timing_p.read_text(encoding="utf-8"))
        t_obj["invStartMs"] -= 2000
        timing_p.write_text(json.dumps(t_obj), encoding="utf-8")

        live_payload = {
            "version": "1.5.9",
            "conversation_id": conv_id,
            "model": {"id": "claude-sonnet-4-6-thinking"},
            "agent_state": "working",
            "terminal_width": 120,
            "context_window": {
                "used_percentage": 28.5,
                "context_window_size": 1000000,
                "current_usage": {
                    "input_tokens": 500,
                    "output_tokens": 120,
                    "cache_read_input_tokens": 19500,
                    "cache_creation_input_tokens": 0,
                },
            },
            "quota": {
                "3p-5h": {"remaining_fraction": 0.25, "reset_in_seconds": 3600},
                "gemini-5h": {"remaining_fraction": 0.90, "reset_in_seconds": 7200},
            },
            "subagents": [{"name": "researcher", "model": "gemini-3.8-flash-high", "status": "working"}],
        }
        live_res = run_cmd(status_script, stdin_text=json.dumps(live_payload), args=["--no-color"], env_extra=env)
        assert live_res.returncode == 0
        l1, l2 = live_res.stdout.rstrip("\n").split("\n")
        assert l1.startswith("Claude Sonnet 4.6 (Thinking) │ ")
        assert "... tok/s" not in l1 and "42.6 tok/s" not in l1 and "tok/s" in l1
        assert l2.startswith("Claude ") and "25%!" in l2 and "(1h0m)" in l2

        # 验证借助 transcript.jsonl 时间戳排除慢工具耗时（PLANNER 5s -> GENERIC -> statusline 晚到 30s）
        tlog = brain_dir / conv_id / ".system_generated" / "logs" / "transcript.jsonl"
        tlog.parent.mkdir(parents=True)
        tlog.write_text(
            "\n".join([
                json.dumps({"type": "PLANNER_RESPONSE", "created_at": "2026-11-17T02:00:00Z", "model": "claude-sonnet-4-6-thinking", "input_tokens": 600, "cache_read_tokens": 19600, "output_tokens": 500}),
                json.dumps({"type": "GENERIC", "created_at": "2026-11-17T02:00:05Z"}),
            ]),
            encoding="utf-8",
        )
        timing_p.write_text(json.dumps({"invStartMs": 1794880830000, "invNum": 1, "transcriptPath": str(tlog)}), encoding="utf-8")
        live_payload["context_window"]["total_output_tokens"] = 620
        live_payload["context_window"]["current_usage"] = {
            "input_tokens": 600,
            "output_tokens": 500,
            "cache_read_input_tokens": 19600,
            "cache_creation_input_tokens": 0,
        }
        exact_res = run_cmd(status_script, stdin_text=json.dumps(live_payload), args=["--no-color"], env_extra=env)
        assert exact_res.returncode == 0
        assert "100.0 tok/s" in exact_res.stdout.splitlines()[0]

        # 3b. 新一步开始但 usage 尚未返回时，应实时显示计时 + 上步速度
        assert json.loads(run_cmd(hook_script, stdin_text=json.dumps({**pre_in, "invocationNum": 2}), env_extra=env).stdout) == {}
        t_obj = json.loads(timing_p.read_text(encoding="utf-8"))
        t_obj["invStartMs"] -= 3500
        timing_p.write_text(json.dumps(t_obj), encoding="utf-8")
        inflight_res = run_cmd(status_script, stdin_text=json.dumps(live_payload), args=["--no-color"], env_extra=env)
        assert inflight_res.returncode == 0
        inflight_l1 = inflight_res.stdout.splitlines()[0]
        assert "⚡ 3." in inflight_l1 and "100.0 tok/s" in inflight_l1

        # 3c. Stop 精确毫秒终点结算（即使 statusline 晚到且本步 output 与上步相同，靠 total_output_tokens 仍可立即结算）
        assert json.loads(run_cmd(hook_script, stdin_text=json.dumps({
            "hookEventName": "Stop",
            "conversationId": conv_id,
            "transcriptPath": str(tlog),
        }), env_extra=env).stdout) == {}
        t_obj = json.loads(timing_p.read_text(encoding="utf-8"))
        assert t_obj.get("stopMs", 0) >= t_obj["invStartMs"]
        t_obj["stopMs"] = t_obj["invStartMs"] + 2500
        timing_p.write_text(json.dumps(t_obj), encoding="utf-8")
        live_payload["agent_state"] = "idle"
        live_payload["context_window"]["total_output_tokens"] = 1120
        stop_res = run_cmd(status_script, stdin_text=json.dumps(live_payload), args=["--no-color"], env_extra=env)
        assert stop_res.returncode == 0
        assert "⚡ 200.0 tok/s" in stop_res.stdout.splitlines()[0]

        # 3d. 验证 token-speed 的 !speed 同步读取最新单步实时速度
        ts_hook = PLUGIN_DIR.parent / "token-speed" / "scripts" / "speed_hook.py"
        if ts_hook.exists():
            sp_res = run_cmd(ts_hook, stdin_text=json.dumps({
                "hookEventName": "PreInvocation",
                "invocationNum": 0,
                "conversationId": conv_id,
                "lastUserInput": "<USER_REQUEST>!speed</USER_REQUEST>",
            }), env_extra=env)
            assert sp_res.returncode == 0
            sp_md = json.loads(sp_res.stdout)["injectSteps"][0]["systemMessage"]["metadata"]["user_markdown"]
            assert "200.0 tokens/s" in sp_md

        ctx_hook_in = {
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "conversationId": conv_id,
            "lastUserInput": "<USER_REQUEST>!ctx</USER_REQUEST>",
        }
        ctx_res = run_cmd(hook_script, stdin_text=json.dumps(ctx_hook_in), env_extra=env)
        assert ctx_res.returncode == 0
        ctx_out = json.loads(ctx_res.stdout)
        assert ctx_out["terminationBehavior"] == "terminate"
        md = ctx_out["injectSteps"][0]["systemMessage"]["metadata"]["user_markdown"]
        assert "Claude Sonnet 4.6 (Thinking)" in md and "97%" in md and "200.0 tok/s" in md and "researcher" in md and "↻" not in md

        # 4. 构造本地 transcript 验证 !usage 增量统计
        today = "2026-11-16T08:00:00Z"
        tlog.write_text(
            "\n".join([
                json.dumps({"type": "PLANNER_RESPONSE", "created_at": today, "model": "gemini-4-carbon-medium", "input_tokens": 2000, "cache_read_tokens": 8000, "output_tokens": 500}),
                json.dumps({"type": "PLANNER_RESPONSE", "created_at": today, "model": "claude-sonnet-4-6-thinking", "input_tokens": 1000, "cache_read_tokens": 9000, "output_tokens": 400}),
            ]),
            encoding="utf-8",
        )
        usage_in = {
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "conversationId": conv_id,
            "lastUserInput": "<USER_REQUEST>!usage all</USER_REQUEST>",
        }
        u_res = run_cmd(hook_script, stdin_text=json.dumps(usage_in), env_extra=env)
        assert u_res.returncode == 0
        u_md = json.loads(u_res.stdout)["injectSteps"][0]["systemMessage"]["metadata"]["user_markdown"]
        assert "Gemini 4 Carbon (Medium)" in u_md and "Claude Sonnet 4.6 (Thinking)" in u_md and "20.9K" in u_md
        assert (ext_dir / "context-dashboard" / "usage_index.json").exists()

        # 普通用户输入必须零干扰放行
        pass_in = {
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "conversationId": conv_id,
            "lastUserInput": "<USER_REQUEST>帮我看看代码</USER_REQUEST>",
        }
        p_res = run_cmd(hook_script, stdin_text=json.dumps(pass_in), env_extra=env)
        assert json.loads(p_res.stdout) == {}


if __name__ == "__main__":
    test_models_and_cache()
    test_statusline_and_hooks()
    print("ALL TESTS PASSED")
