package main

import (
	"bytes"
	"strings"
	"unicode/utf8"
)

// Translator 在不破坏 ANSI 控制序列和 UTF-8 字符边界的前提下翻译终端字节流。
type Translator struct {
	altScreen bool
	pending   []byte
}

func (t *Translator) WriteChunk(in []byte) []byte {
	if len(in) == 0 {
		return nil
	}
	buf := append(t.pending, in...)
	t.pending = nil

	// 剥离尾部不完整的 UTF-8 序列、未闭合 ANSI 序列或尚未闭合到边界的短文本片段。
	split := safeSplitIndex(buf)
	if split < len(buf) {
		t.pending = append(t.pending[:0], buf[split:]...)
		buf = buf[:split]
	}
	if len(buf) == 0 {
		return nil
	}
	return t.translateComplete(buf)
}

// Flush 在流结束或读取空闲超时（如无换行的交互式提示 "[y/N]: "）时强制冲刷挂起字节。
func (t *Translator) Flush() []byte {
	if len(t.pending) == 0 {
		return nil
	}
	buf := t.pending
	t.pending = nil
	return t.translateComplete(buf)
}

func (t *Translator) translateComplete(buf []byte) []byte {
	var out bytes.Buffer
	out.Grow(len(buf) + len(buf)/4)

	i := 0
	for i < len(buf) {
		if buf[i] == 0x1b {
			end := scanANSIEnd(buf, i)
			if end < 0 {
				out.WriteByte(buf[i])
				i++
				continue
			}
			seq := buf[i:end]
			t.updateScreenMode(seq)
			out.Write(seq)
			i = end
			continue
		}
		if buf[i] == '\r' || buf[i] == '\n' {
			out.WriteByte(buf[i])
			i++
			continue
		}
		start := i
		for i < len(buf) && buf[i] != 0x1b && buf[i] != '\r' && buf[i] != '\n' {
			i++
		}
		seg := string(buf[start:i])
		if t.altScreen {
			out.WriteString(translateTUISegment(seg))
		} else {
			out.WriteString(translateCLISegment(seg))
		}
	}
	return out.Bytes()
}

func (t *Translator) updateScreenMode(seq []byte) {
	switch string(seq) {
	case "\x1b[?1049h", "\x1b[?47h", "\x1b[?1047h":
		t.altScreen = true
	case "\x1b[?1049l", "\x1b[?47l", "\x1b[?1047l":
		t.altScreen = false
	}
}

func translateCLISegment(s string) string {
	for _, r := range cliRules {
		if strings.Contains(s, r.en) {
			s = strings.ReplaceAll(s, r.en, r.zh)
		}
	}
	return s
}

// translateTUISegment 执行单元格显示列宽守恒替换，补齐中英文列宽差值空格以保护边框对齐。
func translateTUISegment(s string) string {
	var b strings.Builder
	i := 0
	for i < len(s) {
		matched := false
		for _, r := range tuiRules {
			if strings.HasPrefix(s[i:], r.en) {
				b.WriteString(r.zh)
				pad := displayWidth(r.en) - displayWidth(r.zh)
				for range pad {
					b.WriteByte(' ')
				}
				i += len(r.en)
				matched = true
				break
			}
		}
		if !matched {
			_, size := utf8.DecodeRuneInString(s[i:])
			b.WriteString(s[i : i+size])
			i += size
		}
	}
	return b.String()
}

// safeSplitIndex 找到可安全立即处理的字节切分点：
// 切分在最后一个已闭合控制边界（\r、\n 或完整 ANSI 序列末尾）处，
// 使末尾尚未遇到边界的短文本片段（<128B）或未闭合转义序列（<256B）留待下一块拼接，
// 孤立按键回显则由外层 5ms 定时器调用 Flush 兜底输出。
func safeSplitIndex(buf []byte) int {
	n := len(buf)
	if n == 0 {
		return 0
	}

	lastBoundary := 0
	i := 0
	for i < n {
		if buf[i] == 0x1b {
			end := scanANSIEnd(buf, i)
			if end < 0 {
				if n-i < 256 {
					return i
				}
				i++
				lastBoundary = i
				continue
			}
			i = end
			lastBoundary = i
			continue
		}
		if buf[i] == '\r' || buf[i] == '\n' {
			i++
			lastBoundary = i
			continue
		}
		i++
	}

	// 末尾无换行的短纯文本先挂起等待后续分片；超长纯文本则在完整 UTF-8 字符边界处直接放行。
	if n-lastBoundary < 128 {
		return lastBoundary
	}
	for back := 1; back <= 3 && back <= n; back++ {
		b := buf[n-back]
		if b < 0x80 {
			break
		}
		if utf8.RuneStart(b) {
			if !utf8.FullRune(buf[n-back:]) {
				return n - back
			}
			break
		}
	}
	return n
}

// scanANSIEnd 返回从 pos(0x1b) 开始的 ANSI 序列结束下标；若序列尚未闭合则返回 -1。
// 当用于 Flush 阶段（调用方忽略 -1）时：不完整序列只在 translateComplete 中兜底推进。
func scanANSIEnd(buf []byte, pos int) int {
	n := len(buf)
	if pos+1 >= n {
		return -1
	}
	next := buf[pos+1]
	switch next {
	case '[': // CSI: ESC [ ... 终止于 0x40-0x7E
		for j := pos + 2; j < n; j++ {
			if buf[j] >= 0x40 && buf[j] <= 0x7e {
				return j + 1
			}
			if buf[j] < 0x20 || buf[j] > 0x3f {
				return j
			}
		}
		return -1
	case ']': // OSC: ESC ] ... 终止于 BEL(0x07) 或 ST(ESC \)
		for j := pos + 2; j < n; j++ {
			if buf[j] == 0x07 {
				return j + 1
			}
			if buf[j] == 0x1b {
				if j+1 >= n {
					return -1
				}
				if buf[j+1] == '\\' {
					return j + 2
				}
			}
		}
		return -1
	default:
		if next >= 0x20 && next <= 0x2f {
			for j := pos + 2; j < n; j++ {
				if buf[j] >= 0x30 && buf[j] <= 0x7e {
					return j + 1
				}
			}
			return -1
		}
		return pos + 2
	}
}

// displayWidth 计算终端显示列宽（CJK 表意文字、全角标点占 2 列，ASCII 与常规半角符号占 1 列）。
func displayWidth(s string) int {
	w := 0
	for _, r := range s {
		if isWideRune(r) {
			w += 2
		} else if r >= 0x20 {
			w += 1
		}
	}
	return w
}

func isWideRune(r rune) bool {
	return (r >= 0x1100 && r <= 0x115f) ||
		(r >= 0x2e80 && r <= 0x303e) ||
		(r >= 0x3040 && r <= 0xa4cf) ||
		(r >= 0xac00 && r <= 0xd7a3) ||
		(r >= 0xf900 && r <= 0xfaff) ||
		(r >= 0xfe10 && r <= 0xfe19) ||
		(r >= 0xfe30 && r <= 0xfe6f) ||
		(r >= 0xff01 && r <= 0xff60) ||
		(r >= 0xffe0 && r <= 0xffe6) ||
		(r >= 0x1f300 && r <= 0x1f9ff) ||
		(r >= 0x20000 && r <= 0x3fffd)
}
