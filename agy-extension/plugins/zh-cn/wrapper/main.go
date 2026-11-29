package main

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"time"
)

func main() {
	bin, err := resolveAgyBinary()
	if err != nil {
		fmt.Fprintf(os.Stderr, "agy-zh: %v\n", err)
		os.Exit(1)
	}
	args := os.Args[1:]

	// 机器可读协议（JSON/ACP）或用户显式指定原样输出时，直接 exec 原二进制避免污染协议流。
	if os.Getenv("AGY_ZH_RAW") == "1" || shouldBypassTranslation(args) {
		if err := syscall.Exec(bin, append([]string{bin}, args...), os.Environ()); err != nil {
			fmt.Fprintf(os.Stderr, "agy-zh: exec %s: %v\n", bin, err)
			os.Exit(1)
		}
	}

	if isTerminal(os.Stdout.Fd()) {
		os.Exit(runWithPTY(bin, args))
	}
	os.Exit(runWithPipes(bin, args))
}

func resolveAgyBinary() (string, error) {
	if custom := os.Getenv("AGY_BIN"); custom != "" {
		return custom, nil
	}
	selfPath, _ := os.Executable()
	selfInfo, _ := os.Stat(selfPath)

	var candidates []string
	for _, dir := range filepath.SplitList(os.Getenv("PATH")) {
		if dir != "" {
			candidates = append(candidates, filepath.Join(dir, "agy"))
		}
	}
	if home, err := os.UserHomeDir(); err == nil {
		candidates = append(candidates, filepath.Join(home, ".local", "bin", "agy"))
	}

	for _, cand := range candidates {
		info, err := os.Stat(cand)
		if err != nil || info.IsDir() || info.Mode()&0111 == 0 {
			continue
		}
		// 跳过指向包装器自身的软链或同名文件，防止 alias/PATH 覆盖后递归自调用。
		if selfInfo != nil && os.SameFile(selfInfo, info) {
			continue
		}
		return cand, nil
	}
	return "", errors.New("未找到原版 agy 可执行文件，可通过 AGY_BIN 指定路径")
}

func shouldBypassTranslation(args []string) bool {
	for i := 0; i < len(args); i++ {
		a := args[i]
		if a == "acp" || a == "--json" {
			return true
		}
		if a == "--output-format" && i+1 < len(args) {
			if args[i+1] == "json" || args[i+1] == "stream-json" {
				return true
			}
		}
		if strings.HasPrefix(a, "--output-format=") {
			v := strings.TrimPrefix(a, "--output-format=")
			if v == "json" || v == "stream-json" {
				return true
			}
		}
	}
	return false
}

func runWithPTY(bin string, args []string) int {
	master, slave, err := openPTY()
	if err != nil {
		return runWithPipes(bin, args)
	}
	defer master.Close()

	syncWinsize(os.Stdout.Fd(), master.Fd())
	winch := make(chan os.Signal, 1)
	signal.Notify(winch, syscall.SIGWINCH)
	defer signal.Stop(winch)
	go func() {
		for range winch {
			syncWinsize(os.Stdout.Fd(), master.Fd())
		}
	}()

	var origTerm *termios
	if isTerminal(os.Stdin.Fd()) {
		origTerm, _ = makeRaw(os.Stdin.Fd())
		defer restoreTerm(os.Stdin.Fd(), origTerm)
	}

	cmd := exec.Command(bin, args...)
	cmd.Stdin = slave
	cmd.Stdout = slave
	cmd.Stderr = slave
	cmd.SysProcAttr = &syscall.SysProcAttr{
		Setsid:  true,
		Setctty: true,
		Ctty:    0,
	}
	if err := cmd.Start(); err != nil {
		_ = slave.Close()
		restoreTerm(os.Stdin.Fd(), origTerm)
		fmt.Fprintf(os.Stderr, "agy-zh: %v\n", err)
		return 1
	}
	// 父进程必须立即关闭 slave，才能在子进程退出时让 master 收到 EOF/EIO。
	_ = slave.Close()

	go func() {
		_, _ = io.Copy(master, os.Stdin)
	}()

	streamTranslate(master, os.Stdout)
	return waitExitCode(cmd)
}

func runWithPipes(bin string, args []string) int {
	cmd := exec.Command(bin, args...)
	cmd.Stdin = os.Stdin
	stdoutPipe, err := cmd.StdoutPipe()
	if err != nil {
		fmt.Fprintf(os.Stderr, "agy-zh: %v\n", err)
		return 1
	}
	stderrPipe, err := cmd.StderrPipe()
	if err != nil {
		fmt.Fprintf(os.Stderr, "agy-zh: %v\n", err)
		return 1
	}
	if err := cmd.Start(); err != nil {
		fmt.Fprintf(os.Stderr, "agy-zh: %v\n", err)
		return 1
	}

	var wg sync.WaitGroup
	wg.Add(2)
	go func() {
		defer wg.Done()
		streamTranslate(stdoutPipe, os.Stdout)
	}()
	go func() {
		defer wg.Done()
		streamTranslate(stderrPipe, os.Stderr)
	}()
	wg.Wait()
	return waitExitCode(cmd)
}

func streamTranslate(r io.Reader, w io.Writer) {
	type chunk struct {
		data []byte
		err  error
	}
	ch := make(chan chunk, 8)
	go func() {
		defer close(ch)
		buf := make([]byte, 8192)
		for {
			n, err := r.Read(buf)
			if n > 0 {
				cp := make([]byte, n)
				copy(cp, buf[:n])
				ch <- chunk{data: cp}
			}
			if err != nil {
				ch <- chunk{err: err}
				return
			}
		}
	}()

	var tr Translator
	timer := time.NewTimer(time.Hour)
	timer.Stop()
	defer timer.Stop()

	for {
		select {
		case c, ok := <-ch:
			if !ok {
				if out := tr.Flush(); len(out) > 0 {
					_, _ = w.Write(out)
				}
				return
			}
			if len(c.data) > 0 {
				if out := tr.WriteChunk(c.data); len(out) > 0 {
					_, _ = w.Write(out)
				}
				if !timer.Stop() {
					select {
					case <-timer.C:
					default:
					}
				}
				if len(tr.pending) > 0 {
					timer.Reset(5 * time.Millisecond)
				}
			}
			if c.err != nil {
				// Linux PTY 在 slave 关闭时返回 EIO，属于正常流结束。
				if out := tr.Flush(); len(out) > 0 {
					_, _ = w.Write(out)
				}
				return
			}
		case <-timer.C:
			if out := tr.Flush(); len(out) > 0 {
				_, _ = w.Write(out)
			}
		}
	}
}

func waitExitCode(cmd *exec.Cmd) int {
	err := cmd.Wait()
	if err == nil {
		return 0
	}
	var exitErr *exec.ExitError
	if errors.As(err, &exitErr) {
		if status, ok := exitErr.Sys().(syscall.WaitStatus); ok && status.Signaled() {
			return 128 + int(status.Signal())
		}
		return exitErr.ExitCode()
	}
	return 1
}
