# vList Rust

按 [MoeClub/vList](https://github.com/MoeClub/vList/tree/60f54721cc2b2e375927cd490e1bf59cedcbf526) 根目录 `main.go` 移植，`index.html` 沿用该版本。只读本地目录服务，不包含独立的 `189List`。

## 构建和验证（Linux x86_64）

需要 Rust 2024 工具链、`x86_64-unknown-linux-musl` 目标和 musl-gcc。接口测试仅依赖 Python 3 标准库，使用临时目录和回环随机端口，对照上游版本时运行 `python3 test.py /path/to/go-binary --reference`，仅跳过 Rust 新增的安全断言。

```sh
cargo build --locked --release --target x86_64-unknown-linux-musl
bin=target/x86_64-unknown-linux-musl/release/vlist
python3 test.py "$bin"
"$bin" -h
"$bin" -w /srv/share -s /files -bind 127.0.0.1 -port 8888
```

访问 `http://127.0.0.1:8888/files/`。默认共享当前工作目录；请显式传 `-w` 指定专用目录，勿把配置、密钥或其他敏感文件放在共享目录。默认隐藏点文件不阻止直链访问。只对受信任的本地写入者开放目录写权限。

## 兼容配置

复制 `config.example.json` 到共享目录外，使用 `-c /绝对路径/config.json`。未指定时查找可执行文件旁的 `config.json`。命令行优先。`-i` 可指定外部模板，未指定时优先读取二进制旁的 `index.html`，否则使用内置页。支持上游页面的 `{{.RootPath}}`、`{{.CurrentPath}}`、`{{.RawData}}` 三个占位符，不实现完整 Go 模板语言。

- `WorkFolder`、`Endpoint`、`FolderSize` 对应 `-w`、`-s`、`-size`。目录大小按请求递归统计。
- `AuthItem`：`user:password@/private|user2:password2@/other`，按顺序匹配第一条目录规则，路径不含 Endpoint。Basic 认证应配合 HTTPS 使用，配置文件设为 0600。
- `RedirectItem`：`/links/site;https://example.org/`，可用 `|` 分隔多项。页面仅展示站内跳转路径，访问该路径通过鉴权后才返回目标地址。
- `HideFile`、`HideFolder` 仅从列表隐藏；`IgnoreFile`、`IgnoreFolder` 同时阻止访问。按文件名匹配正则，规则用 `|` 分隔。Rust 版拒绝符号链接，也拒绝被忽略目录的子路径；无效正则或认证配置会终止启动。
- `WebDAV` 支持只读 `OPTIONS`、`PROPFIND`，`-webdav=false` 关闭；`-i ''` 禁用网页。下载支持单段 Range、HEAD、条件请求；`?preview=1` 内联，`raw=1`、`download=1` 或 `attachment=1` 强制下载。不支持多段 Range。
- `-cert`、`-key` 指定 PEM 文件，默认检查启动工作目录的 `server.cert.pem` 和 `server.key.pem`。`-q` 关闭请求日志，`-d` 后台运行。
