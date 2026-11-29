---
name: speed
description: 查看上一轮模型生成的完整 Token 吞吐速度、缓存命中与耗时详情（用法：!speed 或 /speed）。
---

# Token 性能详情（Speed）

## 推荐零 Token 用法

直接在输入框发送 `!speed` 即可零 Token 查看上一轮生成的完整指标。

启用底部聚合状态栏（展示 `⚡ tok/s │ verify │ delegate │ obfuscate`）：
在 CLI 输入框执行一次：
```text
/statusline ~/.gemini/config/plugins/token-speed/scripts/statusline.py
```
