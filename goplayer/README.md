# GoPlayer

一个面向 RTSP/IPTV 的单二进制 Web 播放器。服务器负责拉取、转封装和音频转码，观众只需打开浏览器，输入观看密码即可播放。

项目基于 [go2rtc v1.9.14](https://github.com/AlexxIT/go2rtc) 精简，保留 RTSP、FFmpeg、MP4/MSE、HTTPS 和流管理相关代码。

## 功能

- HTTPS 直接监听，无需 Nginx
- 仅密码登录，成功后通过 HttpOnly Cookie 保持 30 天
- 从远程 TXT 自动拉取频道，保留源文件顺序
- 频道表本地缓存，远程源暂时不可用时仍可启动
- 每小时自动刷新频道表
- H.264 视频直通，MP2 音频转 AAC
- 修复带 B 帧 IPTV 源的视频时间轴漂移
- 双轨 MSE 播放和自动音画校准
- 手机竖屏、横屏和全屏方向锁定
- PWA 安装到手机/电脑桌面，以独立 App 窗口运行
- Linux/Windows amd64 静态二进制

## 要求

- Go 1.24（仅自行构建时需要）
- FFmpeg，运行时必须能通过 `ffmpeg` 命令找到
- TLS 证书和私钥
- 服务器能够访问频道表和其中的 RTSP 地址

Debian/Ubuntu 安装 FFmpeg：

```bash
apt update && apt install -y ffmpeg
```

## 配置

以下命令在 `Tools/goplayer` 目录下执行。首次获取源码：

```bash
git clone https://github.com/HeLingQi/Tools.git
cd Tools/goplayer
```

复制示例配置：

```bash
cp go2rtc.example.yaml go2rtc.yaml
```

至少修改以下内容：

```yaml
playlist:
  url: https://example.com/iptv.txt

api:
  tls_listen: "0.0.0.0:54321"
  tls_cert: /etc/letsencrypt/live/example.com/fullchain.pem
  tls_key: /etc/letsencrypt/live/example.com/privkey.pem
  password: 请改成强密码
```

频道表格式：

```text
CCTV-1 综合,rtsp://example.com/cctv1
CCTV-2 财经,rtsp://example.com/cctv2
```

支持 UTF-8、GBK/GB18030 编码和 CRLF 换行。重复频道名保留第一次出现的位置，使用最后一次出现的 RTSP 地址。

`playlist.cache.txt` 是运行时缓存，不要提交到 Git。

## 运行

```bash
chmod +x goplayer
./goplayer
```

浏览器打开：

```text
https://服务器地址:54321/
```

首次打开显示一个密码框，不需要账号。

登录后，Chrome 满足 PWA 条件时会显示“安装到桌面”提示。安装完成后可以从手机桌面直接启动，使用 Chrome 内核运行，默认横屏且没有浏览器地址栏。

PWA 安装要求使用 HTTPS；自签名证书通常不满足正式安装条件，公网部署请使用受信任 CA（例如 Let's Encrypt）签发的证书。

## systemd

仓库提供了 [`deploy/iptv.service`](deploy/iptv.service)，默认安装目录是 `/data/goplayer`：

```bash
cp deploy/iptv.service /etc/systemd/system/iptv.service
systemctl daemon-reload
systemctl enable --now iptv
systemctl status iptv
```

服务目录示例：

```text
/data/goplayer/
├── goplayer
├── go2rtc.yaml
└── playlist.cache.txt   # 首次成功拉取后自动生成
```

证书可以放在任意目录，只要 `go2rtc.yaml` 使用正确路径并允许服务进程读取。

更新二进制：

```bash
systemctl stop iptv
cp goplayer-linux-amd64 /data/goplayer/goplayer
chmod +x /data/goplayer/goplayer
systemctl start iptv
```

## 构建

```bash
# 测试
CGO_ENABLED=0 go test ./...

# Linux amd64
CGO_ENABLED=0 GOOS=linux GOARCH=amd64 \
  go build -trimpath -ldflags "-s -w" -o dist/goplayer-linux-amd64 .

# Windows amd64
CGO_ENABLED=0 GOOS=windows GOARCH=amd64 \
  go build -trimpath -ldflags "-s -w" -o dist/goplayer-windows-amd64.exe .
```

GitHub Actions 会自动执行测试并生成两个平台的构建产物。

## 播放与同步

播放器快捷键：

| 按键 | 功能 |
| --- | --- |
| `↑` / `↓` | 上一台 / 下一台 |
| 数字键 | 按频道序号选台 |
| `[` / `]` | 声音提前 / 延后 50ms |
| `L` | 显示/隐藏频道列表 |
| `F` | 全屏 |

部分 IPTV H.264 流包含 B 帧，PTS 按解码顺序到达时并不单调。播放器给 FFmpeg 增加 `setts=pts=DTS` 位流过滤器，在不重编码视频的前提下修正时间轴；音频仍由 FFmpeg 转为 AAC。

## 安全

- 对公网开放前必须修改默认密码
- 使用可信 CA 签发的证书
- 不要提交 `go2rtc.yaml`、证书、私钥和缓存文件
- RTSP 回推端口只监听 `127.0.0.1:8554`，不要改成公网地址
- 密码 Cookie 为 HttpOnly；HTTPS 下会自动设置 Secure

## 许可证

MIT。核心流媒体代码来自 go2rtc，版权和许可证信息见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
