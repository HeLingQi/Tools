package main

import "sort"

type rule struct {
	en string
	zh string
}

// cliRules 用于非全屏普通命令行输出（如 --help、子命令列表、插件校验提示）。
var cliRules = sortRules([]rule{
	// 顶层标题与章节名
	{"Usage of agy:", "agy 用法:"},
	{"Usage of update:", "update 用法:"},
	{"Usage: agy acp [flags]", "用法: agy acp [参数]"},
	{"Usage: agy agent [flags]", "用法: agy agent [参数]"},
	{"Usage: agy changelog [flags]", "用法: agy changelog [参数]"},
	{"Usage: agy install [flags]", "用法: agy install [参数]"},
	{"Usage: agy mcp <subcommand> [flags] [args]", "用法: agy mcp <子命令> [参数] [目标]"},
	{"Usage: agy mic-serve [flags]", "用法: agy mic-serve [参数]"},
	{"Usage: agy models [flags]", "用法: agy models [参数]"},
	{"Usage: agy plugin <command> [arguments]", "用法: agy plugin <命令> [参数]"},
	{"Usage: agy remote-control <subcommand>", "用法: agy remote-control <子命令>"},
	{"Available subcommands:", "可用子命令:"},
	{"Flags:", "参数选项:"},
	{"Commands:", "子命令:"},

	// 顶层 Flags 描述
	{"Add a directory to the workspace (repeatable) (default [])", "添加目录到当前工作区（可重复指定）（默认 []）"},
	{"Agent for the current CLI session", "指定当前 CLI 会话使用的智能体"},
	{"Short alias for --continue", "--continue 的简写别名"},
	{"Continue the most recent conversation", "继续最近一次对话"},
	{"Resume a previous conversation by ID", "按会话 ID 恢复历史对话"},
	{"Auto-approve all tool permission requests without prompting", "自动批准所有工具权限请求（不弹窗询问）"},
	{"Auto-approve all tool permission requests", "自动批准所有工具权限请求"},
	{"Disable slash command and skill expansion in print mode", "在打印模式下禁用斜杠命令与技能展开"},
	{"Reasoning effort for the current CLI session (low|medium|high|xhigh|max)", "当前会话的模型推理强度 (low|medium|high|xhigh|max)"},
	{"Short alias for --prompt-interactive", "--prompt-interactive 的简写别名"},
	{"Input format for print mode (text, stream-json). stream-json reads one NDJSON message per line from stdin and runs a turn for each; it requires --output-format stream-json (default text)", "打印模式的输入格式 (text, stream-json)。stream-json 从标准输入按行读取 NDJSON 消息并逐轮执行，需配合 --output-format stream-json（默认 text）"},
	{"Optional JSON schema string or path to a schema file to enforce structured output (for stream-json, only applicable to the final result)", "用于强制结构化输出的可选 JSON Schema 字符串或文件路径（stream-json 下仅作用于最终结果）"},
	{"Override CLI log file path", "覆盖 CLI 日志文件路径"},
	{"Set the agent execution mode for this session (accept-edits, auto, plan)", "设置当前会话的执行模式 (accept-edits, auto, plan)"},
	{"Model for the current CLI session", "指定当前 CLI 会话使用的模型"},
	{"Create a new project for this session", "为当前会话创建新项目"},
	{"Output format for print mode (text, json, stream-json) (default text)", "打印模式的输出格式 (text, json, stream-json)（默认 text）"},
	{"Short alias for --print", "--print 的简写别名"},
	{"Run a single prompt non-interactively and print the response", "非交互式单次执行提示词并直接打印回复"},
	{"Optional time limit for print mode; 0 waits until the turn completes (default 0s)", "打印模式可选超时限制；0 表示等待本轮执行完成（默认 0s）"},
	{"Project ID or project name for the current CLI session", "指定当前会话的项目 ID 或项目名称"},
	{"Alias for --print", "--print 的别名"},
	{"Run an initial prompt interactively and continue the session", "带初始提示词启动交互会话并继续对话"},
	{"Run this session's conversations using remote agents; --project then names a remote project by ID or name, otherwise they open in this machine's default remote project", "使用远程智能体运行当前会话；此时 --project 按 ID 或名称指定远程项目，未指定则打开本机默认远程项目"},
	{"Create a remote connection for the CLI session on start up", "启动 CLI 会话时创建远程控制连接"},
	{"Run in a sandbox with terminal restrictions enabled", "在启用终端限制的安全沙盒中运行"},
	{"Settings for this session only, never saved: a JSON object of settings.json keys, inline or as a file path", "仅对本次会话生效且不落盘的临时设置：内联 settings.json 键值 JSON 或文件路径"},

	// 顶层与二级子命令描述
	{"Start the Agent Client Protocol (ACP) stdio server", "启动 Agent Client Protocol (ACP) 标准输入输出服务"},
	{"List available agents", "列出所有可用智能体"},
	{"Show changelog and release notes", "查看版本更新日志与发布说明"},
	{"Show help for subcommands", "显示子命令帮助信息"},
	{"Configure environment paths and shell settings", "配置环境变量 PATH 与 Shell 初始化设置"},
	{"Manage MCP servers (add, remove, list, enable, disable)", "管理 MCP 服务器（添加、移除、列出、启用、禁用）"},
	{"Serve this machine's microphone to a CLI on another host", "将本机麦克风转发共享给另一台主机上的 CLI"},
	{"List available models", "列出所有可用模型"},
	{"Manage plugins (install, uninstall, list, enable, disable)", "管理插件（安装、卸载、列出、启用、禁用）"},
	{"Alias for plugin", "plugin 子命令的别名"},
	{"Manage the remote-control background daemon (start, status, stop)", "管理远程控制后台守护进程（启动、状态、停止）"},
	{"Update CLI", "升级 CLI 到最新版本"},
	{"Show help", "显示帮助信息"},
	{"Show this help", "显示此帮助信息"},

	// plugin 子命令帮助
	{"List installed plugins", "列出已安装的插件"},
	{"Import plugins from gemini or claude", "从 Gemini 或 Claude 导入插件"},
	{"Install a plugin (supports plugin[@marketplace])", "安装插件（支持 plugin[@marketplace]）"},
	{"Uninstall a plugin", "卸载指定插件"},
	{"Enable a plugin", "启用指定插件"},
	{"Disable a plugin", "禁用指定插件"},
	{"Check a plugin's manifest and files", "校验插件清单文件（plugin.json）与目录结构"},
	{"Generate link to a marketplace", "生成插件市场链接"},
	{"Uninstall plugin ", "是否卸载插件 "},

	// mcp / remote-control / install / mic-serve / acp 子命令帮助
	{"Add or update an MCP server configuration", "添加或更新 MCP 服务器配置"},
	{"Remove an MCP server configuration", "移除 MCP 服务器配置"},
	{"List all configured MCP servers", "列出所有已配置的 MCP 服务器"},
	{"Enable an MCP server", "启用指定的 MCP 服务器"},
	{"Disable an MCP server", "禁用指定的 MCP 服务器"},
	{`Run "agy mcp <subcommand> --help" for flags, argument rules, and examples.`, `运行 "agy mcp <子命令> --help" 查看详细参数、规则与示例。`},
	{"Register and start the remote-control daemon", "注册并启动远程控制守护进程"},
	{"Show the daemon's status", "查看远程控制守护进程状态"},
	{"Stop the daemon and unregister it", "停止并注销远程控制守护进程"},
	{`Run "agy remote-control <subcommand> --help" for flags.`, `运行 "agy remote-control <子命令> --help" 查看可用参数。`},
	{"Custom directory target to configure PATH for", "指定要写入 PATH 的自定义目标目录"},
	{"Bypasses shell profile alias purging", "跳过清理 Shell 配置文件中的旧别名"},
	{"Bypasses shell profile PATH appending", "跳过向 Shell 配置文件追加 PATH"},
	{"Address to listen on; keep it on loopback (default 127.0.0.1:4713)", "监听地址；请保持在本地回环接口（默认 127.0.0.1:4713）"},
	{"Agent for the ACP session", "指定 ACP 会话使用的智能体"},
	{"Path where application data is stored (default antigravity-cli)", "应用数据存储目录（默认 antigravity-cli）"},
	{"Subdirectory under app_data_dir for CLI settings and logs", "app_data_dir 下存放 CLI 配置与日志的子目录"},
	{"Override ACP log file path", "覆盖 ACP 日志文件路径"},
	{"If true, disable telemetry", "若为 true 则禁用遥测上报"},
	{"Path where Gemini files are stored (default .gemini)", "Gemini 配置根目录路径（默认 .gemini）"},
	{"Include default customizations (default true)", "加载内置默认扩展配置（默认 true）"},
	{"Log in with Google interactively, then exit (ACP terminal auth)", "交互式完成 Google 登录认证后退出"},
	{"Serve each session from an isolated worker process", "使用独立工作进程隔离承载每个会话"},
	{"Use stdio JSON-RPC transport (default)", "使用标准输入输出 JSON-RPC 传输（默认）"},
})

// tuiRules 用于全屏 TUI 模式（\x1b[?1049h）。
// 约束：
// 1. 仅收录高特异性固定 UI 短语，避免误匹配代码或模型正文；
// 2. 每条译文的终端显示列宽必须 <= 原文显示列宽（由单元测试强制校验），
//    替换后自动补齐差值空格，确保 Lipgloss 边框与多栏对齐严格不变。
var tuiRules = sortRules([]rule{
	{"Compact the conversation now (summarize history to free up the context window).", "立即压缩当前对话（总结历史记录以释放上下文窗口）"},
	{"Reflect on recent successes or corrections to capture reusable skills or rules.", "回顾近期执行经验或纠偏记录以沉淀可复用的技能与规则"},
	{"Keep typing to filter files or directories", "继续输入以筛选文件或目录"},
	{"Yes, and always allow non-workspace access", "是，且始终允许工作区外访问"},
	{"Switch between conversation and grouped view", "在平铺会话列表与分组视图间切换"},
	{"No installed plugins match your search.", "没有匹配搜索条件的已安装插件"},
	{"Clear conversation and start a new one", "清空当前对话并开启新会话"},
	{"Dictate a prompt using your microphone", "使用麦克风语音输入提示词"},
	{"Move cursor forward / backward by word", "按单词向前 / 向后移动光标"},
	{"Move cursor to beginning / end of text", "移动光标到文本开头 / 末尾"},
	{"Nothing has been written to your file yet.", "当前文件尚未写入任何内容"},
	{"Are you sure you want to sign out?", "确定要退出当前账号登录吗？"},
	{"Use /help to see all commands.", "输入 /help 查看所有命令"},
	{"Allow creation of this file?", "是否允许创建此文件？"},
	{"Conversation Picker Grouping", "会话选择器分组方式"},
	{"Agent never asks for review.", "智能体从不请求人工确认"},
	{"No matching resources found.", "未找到匹配的资源"},
	{"Editor Mode › Insert First", "编辑模式 › 优先插入"},
	{"Type to search projects...", "输入关键词搜索项目..."},
	{"⚠ Overwrite settings.json?", "⚠ 覆盖 settings.json？"},
	{"No MCP servers configured.", "尚未配置任何 MCP 服务"},
	{"Yes, and always allow '", "是，且始终允许 '"},
	{"No, and always deny for ", "否，且始终拒绝 "},
	{"Press Enter to return.", "按 Enter 键返回"},
	{" (ctrl+o to expand)", " (ctrl+o 展开详情)"},
	{"Initializing agent", "正在初始化智能体"},
	{"Manage MCP servers", "管理 MCP 服务器"},
	{"Open Browser Again", "重新打开浏览器"},
	{"Confirm Disconnect", "确认断开连接"},
	{" · esc to discard ", " · esc 放弃输入 "},
	{" — enter to show ", " — 回车查看 "},
	{"Plan mode is on.", "规划模式已开启"},
	{"Installed plugins:", "已安装插件:"},
	{"Available models", "可用模型列表"},
	{"Finishing up...", "正在收尾..."},
	{"Accept edits", "自动接受编辑"},
	{"Editor Mode", "编辑模式"},
	{"New Project", "新建项目"},
	{"Sign out...", "退出登录..."},
	{"Checking...", "正在检查..."},
	{"Thinking...", "思考中..."},
	{"▾ Thought", "▾ 思考"},
	{"▸ Thought", "▸ 思考"},
	{"Auto mode", "自动模式"},
})

// 长短语优先匹配，避免子串规则截断包含它的完整句子（如 "Editor Mode" 与 "Editor Mode › Insert First"）。
func sortRules(rs []rule) []rule {
	sort.SliceStable(rs, func(i, j int) bool {
		return len(rs[i].en) > len(rs[j].en)
	})
	return rs
}
