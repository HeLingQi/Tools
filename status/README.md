# status

轻量级 Linux 单机监控探针。使用 Rust 编写，前端内嵌在可执行文件中。探针读取 `/proc` 和根分区统计信息。运行时不需要 PHP、Node.js 或数据库。

## 快速开始

在 Linux 上安装 Rust 稳定版工具链，然后运行：

```bash
git clone https://github.com/HeLingQi/Tools.git
cd Tools/status
cargo run --release --locked
```

浏览器打开 [http://127.0.0.1:18761/status](http://127.0.0.1:18761/status)。路径是 `/status`，末尾不加 `/`。默认只监听本机回环地址，无需 root 权限。

如果探针运行在远程服务器上，可以在本机建立 SSH 隧道，再打开上面的地址：

```bash
ssh -N -L 18761:127.0.0.1:18761 user@server
```

## 监控面板

- **系统信息**：操作系统、CPU 型号与核心数、运行时长、1 / 5 / 15 分钟负载、套接字数量。
- **资源使用**：CPU、物理内存、根分区和 Swap。桌面端额外显示 CPU 与内存的趋势、均值和峰值。
- **网络流量**：上下行速率曲线、各网卡的实时速率和累计收发量。

页面约每秒刷新一次，可暂停和继续。探针在服务器上每秒记录 CPU、内存占用率和非回环网卡合计收发速率。固定环形缓冲区最多保存最近 60 秒的 60 个样本，不写磁盘。刷新、恢复或从其他设备访问时自动加载历史。暂停只影响当前页面，服务重启后从头采样。

### 指标口径

| 指标 | 计算方式 |
| --- | --- |
| CPU 使用率 | 根据 `/proc/stat` 前八项计数的增量计算，空闲和 I/O 等待不计入忙碌时间。 |
| 已用内存 | `MemTotal - MemAvailable`，不是 `MemTotal - MemFree`。 |
| 根分区使用率 | 已用空间除以已用空间与普通用户可用空间之和，不计入预留空间。 |
| 实时网速 | 相邻两次采样的字节差除以实际时间间隔。总速率汇总除 `lo` 外的所有接口，包含虚拟网卡。 |
| 累计流量 | 内核维护的网卡收发计数，重启或重建网卡后可能重置，不代表运营商月度计费流量。 |

## 构建与测试

在 x86_64 Linux 上使用 musl 构建静态二进制，避免依赖目标机器的 glibc：

```bash
rustup target add x86_64-unknown-linux-musl
cargo test --locked
cargo build --release --locked --target x86_64-unknown-linux-musl
file target/x86_64-unknown-linux-musl/release/status
```

默认端口为 `18761`，也可以指定其他端口，例如 `./target/x86_64-unknown-linux-musl/release/status 18762`。集成测试需要本机端口 `18762` 空闲。

部署到相同架构的 Linux 主机时只需复制 `status`。修改 `index.html` 后需要重新编译并重启服务。

## 部署为 systemd 服务

将二进制安装到 `/usr/local/bin`：

```bash
sudo install -m 0755 target/x86_64-unknown-linux-musl/release/status /usr/local/bin/status
```

创建 `/etc/systemd/system/status.service`：

```ini
[Unit]
Description=status Linux server monitor
After=network.target

[Service]
DynamicUser=yes
ExecStart=/usr/local/bin/status
Restart=on-failure
RestartSec=3
NoNewPrivileges=yes
ProtectHome=yes
ProtectSystem=strict
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
```

启动前先停止手动运行的实例，避免端口冲突：

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now status.service
systemctl status status.service --no-pager
curl -fsS 'http://127.0.0.1:18761/status?method=sysinfo'
```

## Nginx 反向代理（可选）

探针没有内置鉴权。页面和 JSON 接口都会返回系统与网卡信息。建议使用 SSH 隧道，或将以下配置放入**已限制访问**的 HTTPS `server` 块中：

```nginx
location = /status {
    proxy_pass http://127.0.0.1:18761;
    proxy_read_timeout 10s;
}
```

`proxy_pass` 末尾不要加 `/`，以保留原始路径和查询参数。检查配置后再重载：

```bash
sudo nginx -t && sudo systemctl reload nginx
```

## HTTP 接口

| 路径 | 返回内容 |
| --- | --- |
| `GET /status` | HTML 监控面板 |
| `GET /status?method=sysinfo` | 当前系统快照（JSON） |
| `GET /status?method=sysinfo&history=1` | 返回快照和按时间从旧到新排列的 `history` 数组。`age_ms` 为距当前的毫秒数，`cpu` 和 `mem` 为百分比，`rx` 和 `tx` 为字节/秒。 |

所有访客共用每秒更新一次的快照。`sample_ms` 是采样时距探针启动的毫秒数；相同值表示同一次采样，服务重启后重新计时。JSON 中的 `stat` 是累计 CPU 时间计数，`netdev` 中的 `rx`、`tx` 是累计字节数。自行接入时需用相邻快照计算速率。`meminfo`、`diskinfo`、`loadavg` 和 `sockstat` 分别提供内存、根分区、负载和套接字信息。
