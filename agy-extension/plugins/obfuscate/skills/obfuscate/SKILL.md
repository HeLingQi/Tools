---
name: obfuscate
description: 管理会话敏感数据脱敏保险箱（用法：!obfuscate [on|off|list]；手动标记敏感值写 !值!）。
---

# 敏感数据脱敏（Obfuscate）

## 推荐零 Token 用法

直接在输入框发送：
- `!obfuscate`：查看当前开关状态与已登记占位符数量
- `!obfuscate on` / `!obfuscate off`：开启或关闭输入敏感信息拦截（关闭后已有 `{{...}}` 占位符在 `run_command` 执行时仍会自动还原）
- `!obfuscate list`：仅在本地终端查看当前会话的占位符映射（不发送给模型）
- **手动标记**：输入中包含 `!密码!` 时自动识别并脱敏为 `{{MANUAL_1}}`。

当输入包含明文私钥、`sk-*`、`AKIA/LTAI/AKID`、`ghp_*`/`github_pat_*`/`apikey_*`、JWT（`eyJ...`）、有效 18 位身份证号、手机号、`host:port user/pass`、密码/授权/私钥类键值字段时，`PreInvocation` 会拦截请求以免明文发给模型，并直接回显脱敏后的 `{{...}}` 文本供复制重发。

全链路工具与输出保护：
- `read_file`：在 `PreToolUse` 检测文件含敏感信息时自动生成脱敏影子文件并改写读取路径，明文不进入会话日志与模型上下文。
- 普通 `run_command`、MCP 及其他工具：在 `PostToolUse` 中自动扫描工具 `result`，发现敏感信息即登记保险箱并用 `overwriteResult` 替换后再送入模型。
- 含占位符的 `run_command`：本地包装器在内存中还原真实值执行，并对 `stdout`/`stderr` 自动二次脱敏。
- `write_file` / `edit_file`：携带占位符时直接拒绝，需改走 `run_command` 执行脚本写入。

## 保险箱存放

- 占位符 ↔ 明文映射保存在插件目录 `.vault/<会话>.json`，内容以 AES-256-CBC 加密（密钥 `.obfuscate.key`，权限 0600，首次使用自动生成）。
- 旧版明文保险箱在该会话首次加载时自动加密重写，不保留明文副本。
- 密钥丢失或权限被放宽时，插件宁可本次不落盘（仅内存生效）也不会退回明文写入；`!obfuscate off` 状态变更同样需密钥可用才持久化。

## 已知边界

`read_file`、普通 `run_command`、MCP 等全部工具输出均已在进入模型前自动脱敏，从源头阻断明文入模。受限于 `agy` 流式渲染与落库机制，`PostInvocation` 无法原地回改已生成的助手回复正文，但会对模型输出和思考内容做兜底扫描，发现漏网明文时立即加密登记至保险箱并弹出本地告警。
