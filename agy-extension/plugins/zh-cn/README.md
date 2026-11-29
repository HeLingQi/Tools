# Antigravity CLI 简体中文语言包 (`zh-cn`)

本插件由两部分组成，兼顾官方插件规范与终端原生 TUI 汉化：

1. **官方原生插件包**（`~/.gemini/config/plugins/zh-cn/`）
   - `rules/AGENTS.md`：全局简体中文回复、总结与术语保留规范
   - `skills/zh-help/SKILL.md`：CLI 参数、子命令、内置斜杠命令与快捷键中文速查（会话内输入 `/zh-help` 触发）
   - `hooks.json`：新会话启动时在界面顶部显示轻量中文提示条（不消耗模型上下文 Token）

2. **无侵入 PTY 终端流汉化包装器**（`~/.local/bin/agy-zh`，源码位于 `./wrapper/`）
   - 基于纯 Go 静态编译（零 GLIBC 依赖），不修改 `~/.local/bin/agy` 原版二进制，`agy update` 升级后无需重打补丁
   - 自动汉化 `agy --help` 及各子命令帮助输出
   - 在 Bubbletea 全屏 TUI 模式下采用**东亚宽字符显示列宽守恒算法**，仅翻译高特异性固定界面短语并自动平衡空格列宽，不破坏终端边框与代码内容
   - 自动识别 `--json`、`--output-format json/stream-json`、`acp` 等机器协议场景并原样直通

## 使用方法

```bash
# 使用中文界面启动 Antigravity CLI
agy-zh

# 查看汉化后的命令行帮助
agy-zh --help
agy-zh plugin --help

# 如需默认替代 agy，可加入 ~/.bashrc 或 ~/.zshrc：
alias agy='agy-zh'

# 临时跳过终端流汉化（直通原版英文输出）：
AGY_ZH_RAW=1 agy-zh
```

## 重新构建包装器

```bash
cd ~/.gemini/config/plugins/zh-cn/wrapper
CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o ~/.local/bin/agy-zh .
```
