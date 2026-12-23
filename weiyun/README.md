# 腾讯微云 CLI · Rust

Linux 命令行客户端，直接调用微云 MCP，支持文件操作和读写 FUSE 挂载。`wy:/` 表示当前 Token 的授权根。沿用原 Go 版命令、TOML 配置与缓存格式，无需数据库或常驻 Web 服务。

## 构建和测试

在 `Tools/weiyun` 目录使用 Rust 2024 工具链。Linux x86_64 安装 musl 编译器、`fuse3` 后执行：

```bash
rustup target add x86_64-unknown-linux-musl
cargo test --locked
cargo test --locked fuse_roundtrip -- --ignored
cargo clippy --all-targets --locked -- -D warnings
cargo build --release --locked --target x86_64-unknown-linux-musl
bin=target/x86_64-unknown-linux-musl/release/weiyun
"$bin" --help
```

`fuse_roundtrip` 需要可用的 `/dev/fuse` 和 `fusermount3`。测试使用本地模拟微云，不访问真实账号。`tests/vectors.json` 保存原协议的 11 组上传校验向量。

## 配置

打开[腾讯微云授权页面](https://www.weiyun.com/authorize)，登录并完成授权后，复制页面提供的 MCP Token。客户端中的 `wy:/` 对应该 Token 的授权根目录。

```bash
mkdir -p ~/.config/weiyun
# 仅首次安装时复制，不要覆盖已有凭据
(umask 077; cp -n configs/config.example.toml ~/.config/weiyun/config.toml)
```

将复制的 Token 填入 `~/.config/weiyun/config.toml` 的 `token` 字段，`cookie` 可选。默认目录为 `$XDG_CONFIG_HOME/weiyun`，未设置则使用 `~/.config/weiyun`。也可用 `--config /opt/weiyun/config.toml` 指定配置。拒绝未知字段、符号链接和权限过宽的配置文件。不要提交真实配置或缓存。

## 命令

```bash
weiyun ls wy:/
weiyun mkdir wy:/资料
weiyun cp ./report.pdf wy:/资料/
weiyun cp wy:/资料/report.pdf ./year.pdf
weiyun mv wy:/资料/report.pdf wy:/资料/年报.pdf
weiyun mv wy:/资料/年报.pdf wy:/归档/年报.pdf
weiyun share wy:/归档/年报.pdf
weiyun rm wy:/归档/年报.pdf
weiyun mount wy:/ /mnt/weiyun --cache-dir /opt/weiyun/cache
```

- `ls` 输出 `d`、目录名或 `f`、字节数、文件名，以制表符分隔。使用 `--` 传递以 `-` 开头的文件名。
- `cp` 只支持本地与远端间的单文件传输。下载仅接受校验过地址的 HTTPS 链接，不经代理，校验长度后原子发布，不覆盖本地文件。上传按 512 KiB 计算微云专用 SHA-1 中间状态，按服务端指定范围上传，不支持空文件。
- `mv` 支持同目录改名、跨目录同名移动。上传、移动和改名会检查同名冲突；上游没有原子条件写入，无法消除其他客户端同时修改造成的竞态。
- `share` 创建无密码链接。`rm` 默认进入回收站，`rm -f` 为永久删除，必须在真实终端输入完整的 `DELETE` 确认。禁止删除或移动授权根。

## 挂载与恢复

挂载点必须是现有空目录，且不能与缓存目录互相包含。前台运行，使用 `Ctrl-C` 或 `SIGTERM` 退出；先关闭打开的文件。正常卸载需要 `fusermount3`。目录信息缓存 60 秒，下载链接缓存 15 分钟。按需读取 1 MiB 稀疏块，连续读时合并预读，使用本地缓存文件分段读取，不依赖 Go 版的 splice 通道。

默认缓存位于 `${XDG_CACHE_HOME:-~/.cache}/weiyun/mounts/<Token指纹>/<远端根指纹>`。缓存目录权限 `0700`，文件 `0600`，独占锁防止重复挂载。切换版本前先确认没有打开的文件、未回写的数据或其他缓存使用者。保留 `identity.json`、`manifests/`、`data/` 和 `recovery/`，不要清空已有缓存。

支持创建、随机写、截断、`fsync`、目录增删、无覆盖重命名和移入回收站。修改稀疏文件前会补齐原数据，截断至零除外。写回前检查远端版本，失败时保留脏数据；旧会话的脏文件不会仅因重启而上传。删除本地未同步文件时保留恢复记录。挂载不提供永久删除、覆盖重命名、硬链接、符号链接或权限修改。

如果本地写入中断（例如缓存磁盘已满），该文件不会在关闭时自动上传，当前挂载会拒绝对它继续写入。先备份缓存并核对本地文件，解决磁盘问题后再重启。上传结果包含文件 ID 时，只有目录回查的 ID 和大小均匹配才标为已同步。

已有 systemd 服务可以保留原来的 `/opt/weiyun/weiyun` 路径与参数。首次部署可参考 `scripts/install-service.sh`；它会处理已有挂载，不要用作在线热更新。`docs/` 下保留原 Go 版设计供协议对照。
