package streams

import (
	"bytes"
	"io"
	"net/http"
	"os"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/HeLingQi/Tools/goplayer/internal/api"
	"github.com/HeLingQi/Tools/goplayer/internal/app"
	"golang.org/x/text/encoding/simplifiedchinese"
)

// 频道表源：yaml 配 playlist.url 指向 "名字,rtsp://..." 格式的 txt，
// 启动自动转成 ffmpeg 流（视频 copy + MP2 转 AAC），
// 拉取成功落盘缓存；之后拉取失败用缓存顶上，并按 playlist.refresh 定时刷新。
// 频道增删改动只需源文件更新，服务器自动跟上。

type Playlist struct {
	URL     string `yaml:"url"`
	Cache   string `yaml:"cache"`
	Refresh int    `yaml:"refresh"`
}

var playlistNames = map[string]struct{}{}
var playlistOrder []string // 保留 txt 源文件里的原始顺序
var playlistMu sync.RWMutex

func initPlaylist() {
	var cfg struct {
		Mod Playlist `yaml:"playlist"`
	}
	app.LoadConfig(&cfg)

	p := cfg.Mod

	// 始终提供有序列表接口：没有远程频道表时也会返回手工 streams
	api.HandleFunc("api/playlist", apiPlaylist)

	if p.URL == "" {
		return
	}
	if p.Cache == "" {
		p.Cache = "playlist.cache.txt"
	}
	if p.Refresh <= 0 {
		p.Refresh = 3600
	}

	// 有缓存先用缓存秒起（后台再刷新）；首次部署没有缓存就同步拉一次
	if data := readCache(p.Cache); data != nil {
		applyPlaylist(data)
		go refreshPlaylist(p)
	} else if data := fetchPlaylist(p.URL); data != nil {
		_ = os.WriteFile(p.Cache, data, 0644)
		applyPlaylist(data)
	}

	go func() {
		for range time.NewTicker(time.Duration(p.Refresh) * time.Second).C {
			refreshPlaylist(p)
		}
	}()
}

func refreshPlaylist(p Playlist) {
	data := fetchPlaylist(p.URL)
	if data == nil {
		return // 拉不动就继续用现有的
	}
	_ = os.WriteFile(p.Cache, data, 0644)
	applyPlaylist(data)
}

func readCache(name string) []byte {
	data, err := os.ReadFile(name)
	if err != nil {
		return nil
	}
	return data
}

func fetchPlaylist(rawURL string) []byte {
	req, err := http.NewRequest(http.MethodGet, rawURL, nil)
	if err != nil {
		log.Error().Err(err).Msg("[playlist] 频道表地址无效")
		return nil
	}
	req.Header.Set("User-Agent", "goplayer/1.0")

	resp, err := (&http.Client{Timeout: 15 * time.Second}).Do(req)
	if err != nil {
		log.Warn().Err(err).Msg("[playlist] 频道表拉取失败")
		return nil
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusOK {
		log.Warn().Int("code", resp.StatusCode).Msg("[playlist] 频道表拉取失败")
		return nil
	}

	data, err := io.ReadAll(io.LimitReader(resp.Body, 32<<20))
	if err != nil {
		log.Warn().Err(err).Msg("[playlist] 频道表读取失败")
		return nil
	}
	return data
}

func apiPlaylist(w http.ResponseWriter, r *http.Request) {
	playlistMu.RLock()
	order := append([]string(nil), playlistOrder...)
	playlistMu.RUnlock()

	// 手工 streams 不在远程频道表里，按名称排在源列表之后
	seen := make(map[string]struct{}, len(order))
	for _, name := range order {
		seen[name] = struct{}{}
	}
	var extra []string
	for _, name := range GetAllNames() {
		if _, ok := seen[name]; !ok {
			extra = append(extra, name)
		}
	}
	sort.Strings(extra)
	api.ResponseJSON(w, append(order, extra...))
}

func parsePlaylist(data []byte) ([]string, map[string]string) {
	// 用有序 slice 保留 txt 里的顺序，用 map 去重
	var order []string
	sources := map[string]string{}
	for _, line := range strings.Split(decodeText(data), "\n") {
		line = strings.TrimSpace(strings.TrimSuffix(line, "\r"))
		if line == "" || line[0] == '#' || line[0] == '/' {
			continue
		}
		name, url, ok := strings.Cut(line, ",")
		if !ok || !strings.HasPrefix(strings.TrimSpace(url), "rtsp://") {
			continue
		}
		n, u := strings.TrimSpace(name), strings.TrimSpace(url)
		if _, dup := sources[n]; !dup {
			order = append(order, n)
		}
		sources[n] = u
	}
	return order, sources
}

func applyPlaylist(data []byte) {
	order, seen := parsePlaylist(data)

	// 不用 Patch：模块初始化顺序在 ffmpeg 之前，生产者校验会失败；
	// NewStream 不校验、Dial 时才解析，正好
	streamsMu.Lock()
	for name, url := range seen {
		// setts=pts=DTS：IPTV 常见带 B 帧的源，PTS 按解码序乱序到达；把输出视频时间戳
		// 改写成 DTS（单调），否则 mp4 时间轴会按错误时长累加、越放越快导致音画漂移
		source := "ffmpeg:" + url + "#video=copy#audio=aac#raw=-bsf:v setts=pts=DTS"
		if s, ok := streams[name]; ok {
			if src := s.Sources(); len(src) == 1 && src[0] == source {
				continue // 源没变，不打扰正在观看的流
			}
			s.SetSource(source)
		} else {
			streams[name] = NewStream(source)
		}
	}
	for name := range playlistNames {
		if _, ok := seen[name]; !ok {
			delete(streams, name)
		}
	}
	playlistNames = make(map[string]struct{}, len(seen))
	for name := range seen {
		playlistNames[name] = struct{}{}
	}
	streamsMu.Unlock()

	playlistMu.Lock()
	playlistOrder = order
	playlistMu.Unlock()

	log.Info().Int("count", len(seen)).Msg("[playlist] 频道表已加载")
}

// 远程频道表常是 GBK 编码（国内 IPTV 列表常见），UTF-8 校验不过就按 GB18030 解
func decodeText(b []byte) string {
	b = bytes.TrimPrefix(b, []byte("\xef\xbb\xbf"))
	if utf8.Valid(b) {
		return string(b)
	}
	if s, err := simplifiedchinese.GB18030.NewDecoder().Bytes(b); err == nil {
		return string(s)
	}
	return string(b)
}
