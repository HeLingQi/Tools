#!/bin/sh
# 消费 stdin 传入的上下文 JSON，仅向用户界面渲染单行中文就绪提示，systemMessage 留空避免占用模型上下文 token
cat >/dev/null
printf '%s\n' '{"injectSteps":[{"systemMessage":{"systemMessage":"","metadata":{"user_markdown":"> **简体中文包已启用** · 输入 `/zh-help` 查看中文命令与快捷键速查，终端使用 `agy-zh` 启动可开启界面汉化。"}}}]}'
