---
name: zh-help
description: Antigravity CLI (agy) 简体中文全量速查指南。当用户输入 /zh-help，或询问 Antigravity CLI 的命令行参数、子命令、内置斜杠命令、快捷键、权限模式、界面汉化启动器 agy-zh 用法时使用此技能。
---

# Antigravity CLI (`agy`) 简体中文速查手册

当用户触发 `/zh-help` 或询问 CLI 相关用法时，根据用户问题直接输出清晰的中文参考表（若无特定子问题，输出最核心的「常用斜杠命令 + 快捷键 + `agy-zh` 启动方式」精简速查表）。

## 1. 终端界面汉化启动器（`agy-zh`）

- **常规中文界面启动**：直接运行 `agy-zh`（用法与所有参数同 `agy`，例如 `agy-zh -c`、`agy-zh --help`、`agy-zh plugin list`）。
- **替换默认 `agy` 别名（可选）**：在 `~/.bashrc` 或 `~/.zshrc` 中添加 `alias agy='agy-zh'`。
- **临时切换回原版英文流**：`AGY_ZH_RAW=1 agy-zh`。
- **机器可读输出自动保护**：传入 `--json`、`--output-format json`、`--output-format stream-json` 或 `acp` 子命令时，`agy-zh` 会自动旁路翻译，确保 JSON/RPC 协议零损透传。

## 2. 会话内常用斜杠命令（Slash Commands）

| 斜杠命令 | 中文说明 |
| :--- | :--- |
| `/help` | 查看当前会话所有可用斜杠命令列表 |
| `/zh-help` | 打开本简体中文速查指南 |
| `/clear` | 清空当前对话并开启新会话 |
| `/compact` | 压缩历史上下文以释放 Token 窗口 |
| `/rewind` | 回退会话到之前的某一步（支持还原对话与状态） |
| `/fork` | 从当前上下文分叉出一个独立新会话 |
| `/model` | 切换当前会话使用的模型 |
| `/effort` | 调整模型推理深度（`low` / `medium` / `high` / `xhigh` / `max`） |
| `/agents` | 查看与切换智能体配置 |
| `/skills` | 查看已加载的技能（Skills）列表 |
| `/plugin` | 管理插件（查看、启用、禁用、安装、卸载） |
| `/mcp` | 查看与管理 MCP 服务连接状态 |
| `/permissions` | 查看与编辑工具“始终允许（Always allow）”权限规则 |
| `/hooks` | 查看当前生效的生命周期钩子（Hooks） |
| `/tasks` | 查看和管理后台运行中的任务 |
| `/diff` | 查看当前工作区的文件修改差异 |
| `/context` | 查看当前上下文占用与注入详情 |
| `/usage` / `/credits` | 查看配额用量与额度统计 |
| `/settings` | 打开 CLI 交互式设置面板 |
| `/keybindings` | 查看或自定义键盘快捷键 |
| `/projects` | 打开项目列表并切换工作区项目 |
| `/add-workspace-dir` | 将额外目录挂载到当前工作区 |
| `/rename` / `/title` | 重命名当前会话标题 |
| `/copy` | 复制最近一次回复或指定片段到剪贴板 |
| `/search` | 搜索历史对话记录 |
| `/voice` | 开启麦克风语音输入或配置实时语音播报 |
| `/remote-control` | 管理远程控制会话连接 |
| `/exit` | 退出 Antigravity CLI |

## 3. 核心快捷键与执行模式

- **退出 CLI**：连按两次 `Ctrl+D`，或输入 `/exit`
- **中断当前生成/工具执行**：`Ctrl+C` 或 `Esc`
- **展开/折叠详细输出或思考过程**：`Ctrl+O`
- **三种执行模式（`--mode`）**：
  - `auto`：自动判断风险，常规操作自动执行，敏感操作询问确认
  - `accept-edits`：自动批准文件编辑操作
  - `plan`：只读规划模式，先制定方案不直接改代码

## 4. 命令行启动参数与子命令速查

### 常用启动参数
- `-c` / `--continue`：继续最近一次对话
- `--conversation <ID>`：按会话 ID 恢复历史对话
- `-p` / `--print "<提示词>"`：非交互单次执行并直接打印回复
- `-i` / `--prompt-interactive "<提示词>"`：带初始提示词进入交互界面
- `--model <模型>` / `--effort <级别>` / `--mode <模式>`：指定当次会话的模型、推理强度、执行模式
- `--sandbox`：启用终端沙盒限制运行命令
- `--dangerously-skip-permissions`：跳过所有权限确认自动放行（谨慎使用）
- `--add-dir <目录>`：追加额外工作区目录（可重复指定）

### CLI 子命令
- `agy plugin <list|install|uninstall|enable|disable|validate>`：管理插件
- `agy mcp <add|remove|list|enable|disable>`：管理 MCP 服务器
- `agy models` / `agy agents`：列出可用模型 / 智能体
- `agy remote-control <start|status|stop>`：管理远程控制后台守护进程
- `agy acp`：启动 Agent Client Protocol (ACP) 标准输入输出服务
- `agy changelog`：查看版本更新日志
- `agy update`：升级 CLI 到最新版本
