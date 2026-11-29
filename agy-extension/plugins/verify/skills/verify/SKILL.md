---
name: verify
description: 设置、查看或关闭当前会话的收尾自动验证命令（用法：!verify <shell命令> 或 /verify <shell命令>，关闭：!verify off）。
---

# 完成验证（Verify）

用于管理当前会话的收尾验证命令。每轮任务结束时自动运行该命令，若失败最多自动修复一次。

## 推荐零 Token 用法

直接在输入框发送：
- `!verify <shell命令>`：启用当前工作目录的收尾验证命令
- `!verify`：查看当前验证配置与状态
- `!verify off`：关闭当前会话的收尾验证

## 模型调用入口（当此技能被展开时）

如果用户通过自然语言或技能触发了配置请求，请根据 `<user_information>` 中的 `Conversation ID` 和 `Command Working Directory` 运行（需要在沙盒外更新状态目录时请求权限）：

```bash
python3 ~/.gemini/config/plugins/verify/scripts/verify_hook.py ctl --conv "<ConversationID>" --cwd "<WorkingDirectory>" <命令或off>
```
