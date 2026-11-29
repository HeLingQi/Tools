package main

import (
	"bytes"
	"strings"
	"testing"
)

func TestTUIRulesDisplayWidthInvariant(t *testing.T) {
	for _, r := range tuiRules {
		enW := displayWidth(r.en)
		zhW := displayWidth(r.zh)
		if zhW > enW {
			t.Errorf("TUI 规则违反列宽守恒不变量: %q (%d 列) -> %q (%d 列)", r.en, enW, r.zh, zhW)
		}
	}
}

func TestCLIHelpTranslation(t *testing.T) {
	var tr Translator
	in := "Usage of agy:\n  --continue                      Continue the most recent conversation\n\nAvailable subcommands:\n  plugin          Manage plugins (install, uninstall, list, enable, disable)\n"
	out := string(tr.WriteChunk([]byte(in))) + string(tr.Flush())

	for _, want := range []string{"agy 用法:", "继续最近一次对话", "可用子命令:", "管理插件（安装、卸载、列出、启用、禁用）"} {
		if !strings.Contains(out, want) {
			t.Fatalf("输出缺少预期译文 %q:\n%s", want, out)
		}
	}
	if !strings.Contains(out, "--continue") {
		t.Fatalf("命令行 flag 名称被意外篡改:\n%s", out)
	}
}

func TestTUIBorderWidthPreserved(t *testing.T) {
	var tr Translator
	// 进入备用屏幕后渲染带 Lipgloss 左右边框的对话框行
	frame := "\x1b[?1049h│ Allow creation of this file?       │\r\n│ Editor Mode › Insert First         │\x1b[?1049l"
	out := string(tr.WriteChunk([]byte(frame))) + string(tr.Flush())

	lines := strings.Split(strings.TrimSuffix(strings.TrimPrefix(out, "\x1b[?1049h"), "\x1b[?1049l"), "\r\n")
	origLines := []string{
		"│ Allow creation of this file?       │",
		"│ Editor Mode › Insert First         │",
	}
	for idx, line := range lines {
		if displayWidth(line) != displayWidth(origLines[idx]) {
			t.Fatalf("第 %d 行边框列宽不一致: got %d (%q), want %d (%q)",
				idx, displayWidth(line), line, displayWidth(origLines[idx]), origLines[idx])
		}
	}
	if !strings.Contains(lines[0], "是否允许创建此文件？") {
		t.Fatalf("TUI 审批提示未被汉化: %q", lines[0])
	}
	if !strings.Contains(lines[1], "编辑模式 › 优先插入") {
		t.Fatalf("TUI 长短语未被优先匹配汉化: %q", lines[1])
	}
}

func TestSplitANSIAndUTF8AcrossChunks(t *testing.T) {
	var tr Translator
	// 模拟在 ESC CSI 颜色序列中间及多字节 UTF-8 字符 "▾" (\xe2\x96\xbe) 中间发生 read 截断
	raw := []byte("\x1b[?1049h\x1b[38;2;255;120;0m▾ Thought\x1b[0m")
	var got bytes.Buffer
	for i := 0; i < len(raw); i += 2 {
		end := min(i+2, len(raw))
		got.Write(tr.WriteChunk(raw[i:end]))
	}
	got.Write(tr.Flush())

	out := got.String()
	if !strings.Contains(out, "\x1b[38;2;255;120;0m▾ 思考   \x1b[0m") {
		t.Fatalf("跨分片 ANSI/UTF-8 流还原或翻译错误: %q", out)
	}
}

func TestMalformedEscapeAndEmptyInput(t *testing.T) {
	var tr Translator
	if out := tr.WriteChunk(nil); out != nil {
		t.Fatalf("空输入应返回 nil, got %v", out)
	}
	// 孤立 ESC 字节后直接结束流（覆盖无效/残缺转义输入边界）
	got := append(tr.WriteChunk([]byte("hello\x1b")), tr.Flush()...)
	if string(got) != "hello\x1b" {
		t.Fatalf("孤立 ESC 透传异常: %q", string(got))
	}
	// 超过 256 字节未闭合的畸形 OSC 序列不应死循环或 panic
	badOSC := "\x1b]9;" + strings.Repeat("a", 300)
	got2 := append(tr.WriteChunk([]byte(badOSC)), tr.Flush()...)
	if string(got2) != badOSC {
		t.Fatalf("超长未闭合 OSC 透传不一致: len=%d want=%d", len(got2), len(badOSC))
	}
}

func TestShouldBypassTranslation(t *testing.T) {
	cases := []struct {
		args []string
		want bool
	}{
		{[]string{"--help"}, false},
		{[]string{"plugin", "list"}, false},
		{[]string{"plugin", "list", "--json"}, true},
		{[]string{"acp", "--stdio"}, true},
		{[]string{"-p", "hi", "--output-format", "json"}, true},
		{[]string{"-p", "hi", "--output-format=stream-json"}, true},
		{[]string{"-p", "hi", "--output-format=text"}, false},
	}
	for _, tc := range cases {
		if got := shouldBypassTranslation(tc.args); got != tc.want {
			t.Errorf("shouldBypassTranslation(%v) = %v, want %v", tc.args, got, tc.want)
		}
	}
}
