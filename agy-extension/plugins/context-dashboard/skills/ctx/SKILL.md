---
name: ctx
description: 零 Token 查看当前会话上下文占用、缓存命中率、5h/周额度详情及本地每日/按模型 Token 用量统计（用法：!ctx、!usage、!usage 30d）。
---

# Context Dashboard（上下文与额度仪表盘）

## 零 Token 快捷指令

直接在 CLI 输入框发送以下命令（由 `PreInvocation` 钩子本地拦截渲染，不消耗模型 Token）：

- `!ctx`（或 `/ctx`）：查看当前会话的上下文窗口占用、当前请求缓存命中率、上一轮 `tok/s` 速度、Gemini / Argon / Claude 5h 与周额度详情及活跃子代理。
- `!usage`（或 `/usage`）：查看最近 7 天本地 CLI 每日活动趋势与按模型统计的 Token 用量排行。
- `!usage 30d` / `!usage all`：查看最近 30 天或全部本地历史日志的 Token 用量统计。

## 底部双行紧凑状态栏

状态栏脚本路径：`~/.gemini/config/plugins/context-dashboard/scripts/statusline.py`

- **第 1 行**：`当前模型 │ 上下文 % │ 缓存 % · 读取量 │ ⚡ tok/s │ verify │ obf │ 状态`
- **第 2 行**：按当前激活模型组优先排列 `Gemini`、`Argon`、`Claude` 的 `5h` 与 `周` 剩余额度及括号重置倒计时 `(2h15m)`。

可在 CLI 内通过 `/statusline off` 或 `/statusline on` 随时开关。
