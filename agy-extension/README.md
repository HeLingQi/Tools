# agy-extension

Antigravity CLI (AGY) 扩展插件、子代理与精简开发规则集合。

## 目录结构

```text
agy-extension/
├── plugins/                    # 放到 ~/.gemini/config/plugins/
│   ├── context-dashboard/      # 双行上下文/额度/速度状态栏与 !ctx / !usage 仪表盘
│   ├── obfuscate/              # 敏感数据 AES-256 本地脱敏保险箱（!obfuscate）
│   ├── ponytail/               # 精简开发模式（lazy senior dev mode）与审查/审计套件
│   ├── token-speed/            # Token 吐字速度与真实用量统计（!speed）
│   ├── verify/                 # 会话收尾自动验证命令（!verify）
│   └── zh-cn/                  # 简体中文规范、/zh-help 速查与 agy-zh 终端汉化包装器
├── agents/                     # 子代理定义（放到 ~/.gemini/config/agents/）
│   ├── pi-sol.md               # 执行子代理（代码编写与配置落地）
│   └── pi-std.md               # 只读分析子代理（检索、依赖梳理与日志分析）
├── rules/                      # 全局规则（放到 ~/.gemini/config/rules/）
│   └── lean.md                 # 代码精简规则与 Go 专用禁令
├── import_manifest.json        # 第三方插件导入元数据（放到 ~/.gemini/config/）
└── README.md
```

## 扩展介绍

### 1. `context-dashboard`（上下文与额度仪表盘）
- **功能**：提供双行紧凑底部状态栏（模型、上下文占比、缓存命中率、`tok/s` 速度、`verify`/`obfuscate` 状态，以及 Gemini / Argon / Claude 的 5h 与周额度及重置倒计时）。
- **零 Token 快捷指令**：
  - `!ctx`（或 `/ctx`）：查看当前会话上下文、缓存命中率、速度、各模型组额度及活跃子代理。
  - `!usage` / `!usage 30d` / `!usage all`：统计本地 CLI 每日活动与按模型 Token 用量。

### 2. `obfuscate`（敏感数据本地保险箱）
- **功能**：`PreInvocation` 拦截明文私钥、API Key、JWT、身份证号、手机号、密码字段等并生成 `{{...}}` 占位符；`read_file` 影子脱敏、`PostToolUse` 全工具结果脱敏、`run_command` 内存还原并二次脱敏、`PostInvocation` 输出兜底扫描。保险箱以 AES-256-CBC 加密落盘。
- **命令**：
  - `!obfuscate`：查看开关状态与已登记占位符数量。
  - `!obfuscate on` / `!obfuscate off`：开启或关闭输入明文拦截。
  - `!obfuscate list`：仅在本地终端查看当前会话占位符映射。
  - `!值!`：在输入中手动标记需要脱敏的值。

### 3. `token-speed`（Token 速度与用量统计）
- **功能**：统计纯模型生成速度（`tok/s`）、端到端速度、缓存命中与真实 Token 用量，并附带单行聚合状态栏脚本。
- **命令**：`!speed` 或 `/speed` 零 Token 查看上一轮请求性能指标。

### 4. `verify`（收尾自动验证）
- **功能**：每轮任务结束时自动运行预设的验证命令，失败时最多自动触发一次修复。
- **命令**：
  - `!verify <shell命令>`：启用当前工作目录的收尾验证命令。
  - `!verify`：查看当前验证配置与状态。
  - `!verify off`：关闭当前会话收尾验证。

### 5. `zh-cn`（简体中文语言包与 `agy-zh` 包装器）
- **功能**：提供简体中文交互规范（`rules/AGENTS.md`）、`/zh-help` 命令行与快捷键中文速查、`SessionStart` 轻量提示条，以及 `wrapper/` 目录下的无侵入纯 Go PTY 终端汉化包装器 `agy-zh`（按东亚宽字符列宽守恒翻译界面短语，`--json` / `acp` 协议原样直通）。

### 6. `ponytail`（精简开发与审查套件）
- **功能**：约束代理输出最小可行变更，提供 `/ponytail`、`/ponytail-review`、`/ponytail-audit`、`/ponytail-debt`、`/ponytail-gain`、`/ponytail-help` 等技能与规则。

### 7. `agents/` 与 `rules/lean.md`
- **`pi-sol`**：开发实现子代理，直接落地代码编写与配置变更，遵循 `lean.md`。
- **`pi-std`**：只读分析子代理，仅用于检索、阅读与归纳，禁止修改文件。
- **`rules/lean.md`**：`always_on` 全局代码精简规则与 Go 专用禁令。

## 安装方式

将扩展、子代理与规则复制到 AGY 全局配置目录 `~/.gemini/config/`：

```bash
mkdir -p ~/.gemini/config/{plugins,agents,rules}
cp -r plugins/* ~/.gemini/config/plugins/
cp -r agents/* ~/.gemini/config/agents/
cp -r rules/* ~/.gemini/config/rules/
cp import_manifest.json ~/.gemini/config/
```

在 AGY 会话中启用双行聚合状态栏（推荐 `context-dashboard`）：

```text
/statusline ~/.gemini/config/plugins/context-dashboard/scripts/statusline.py
```

（可选）静态编译 `agy-zh` 终端汉化包装器：

```bash
cd ~/.gemini/config/plugins/zh-cn/wrapper
CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o ~/.local/bin/agy-zh .
```

## 运行测试

```bash
# context-dashboard Python 单元测试
python3 plugins/context-dashboard/tests/test_dashboard.py

# zh-cn/wrapper Go 单元测试
(cd plugins/zh-cn/wrapper && go test -v ./...)
```
