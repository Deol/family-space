# Family Space · 家庭空间

一个家庭共用一套本地服务。成员可以围绕同一条成长记录或其中某一张照片、某段录音、某个视频持续讨论。亲宝宝精选和旧相册备份单独保存，先前剪过的视频、挑过的照片和相应留言分别保留。

家庭历史优先从在线来源清点。[Android 前台采集器](tools/qbb-live/README.md)可驱动已登录客户端逐页访问，真机兼容性仍待核实。Rust 迁移器负责核对、入库和导出。服务和迁移器共用 SQLite 与原件卷。原生样例使用内置数据，尚未连接服务端。HTTP 服务在 NAS 的 TLS 入口后运行。当前媒体导入走本机 CLI，尚未提供手机在线上传、缩略图或转码服务。

## 项目入口

| 目录 | 用途 |
| --- | --- |
| [crates/family-core](crates/family-core/src/schema.sql) | 数据库约束、存储卷身份、时间解析、流式写入和 SHA-256 |
| [crates/family-server](crates/family-server/README.md) | HTTP API、成员凭据、授权、原件范围读取、评论和回复 |
| [crates/family-qbb](crates/family-qbb/README.md) | 亲宝宝本地媒体、JSON 和 CSV 适配器。文中的格式是本项目支持的输入约定 |
| [crates/family-migrate](docs/migration.md) | 扫描、预检、写入、缺口对账、发布、撤回可见性和独立导出 |
| [tools/comment-review](tools/comment-review/README.md) | macOS Vision 处理本地截图，经核对的留言与回复可直接合并到目标清单副本 |
| [deploy](deploy/README.md) | ARM64 镜像构建、Compose 部署、隔离验证 |
| [native](native/App.tsx) | NSH TSX 原生页面，AppKit、Win32、UIKit、Android Views 共用交互逻辑 |
| [preflight](preflight/examples/two-sources.json) | 原型时期的只读预检器与公开示例，独立于当前 Cargo workspace。正式迁移使用 `family-migrate` |

[历史评论自动合并和 REA 证据](docs/qbb-history.md) · [数据字段与保真规则](docs/storage.md) · [迁移操作手册](docs/migration.md) · [部署指南](deploy/README.md)

## 本机试跑

在 macOS 或 Linux 安装稳定版 Rust 与 C 编译器。SQLite 随 Rust 包编译。下列命令只使用项目附带的公开媒体与虚构记录，创建隔离目录。`list` 的结果中会出现两个尚未发布的集合。

```sh
cargo build --release --locked --workspace
bin="${CARGO_TARGET_DIR:-target}/release"
umask 077
root=$(mktemp -d)
"$bin/family-server" --root "$root" init
"$bin/family-migrate" --root "$root" import --input native/media --manifest preflight/examples/two-sources.json
"$bin/family-migrate" --root "$root" list
"$bin/family-server" --root "$root" serve --bind 127.0.0.1:8080
```

在另一个终端请求 `curl -fsS http://127.0.0.1:8080/health`。业务请求需要凭据。详细用法见 [服务端说明](crates/family-server/README.md)。家庭部署按受众划分集合。同一集合中的内容共享授权范围，混合受众请先在来源清单中分开。导入不会自动向家人开放内容。

## 验证

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`native/` 使用 NSH `0.10.0 (138a434)`。进入该目录运行 `nsh check .` 和 `nsh test . --release`。在 Mac 上可用 `nsh run --target macos` 打开原生窗口。界面可切换模拟成员、切换来源、对照片、视频和录音分别留言及回复，关闭后不会保存本次留言。四类无界面参数覆盖逻辑分支，真机能力另行验证。

## 数据边界

源码目录只放代码、说明和可公开的测试素材。将真实导出、证据截图、登录凭据、SQLite 和媒体卷放在工程之外。不要在 Issue、Git 日志或测试报告中粘贴家庭照片、敏感链接和评论原文。私有仓库也不承担数据备份。

原生运行时参考 [NSH](https://github.com/longbridge/nsh) 与 [Yuri](https://github.com/yee94/yuri) 的多端边界。附 [NSH 许可证](NSH-LICENSE-APACHE)。原生测试资源来自 MDN Interactive Examples 的 CC0 目录，分别为[照片](https://interactive-examples.mdn.mozilla.net/media/cc0-images/grapefruit-slice-332-332.jpg)、[视频](https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4)和[声音](https://interactive-examples.mdn.mozilla.net/media/cc0-audio/t-rex-roar.mp3)。`family-qbb/tests/fixtures` 中带媒体扩展名的小文件是几个字节的合成文本，用于清单适配测试。
