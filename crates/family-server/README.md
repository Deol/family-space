## 家庭空间 NAS 服务

`family-server` 在 Linux 或 macOS 上运行，提供家庭历史记录、媒体和讨论的 HTTP API。每个数据根对应一个家庭。历史内容和原件通过本机 `family-migrate` 导入，HTTP 只允许写入文字评论和回复。成员管理只在 NAS 本机执行。

### 本机启动

从 FamilySpace 工程根目录构建。以下命令用新建的私有临时目录做本机试跑。正式运行时将 `root` 指向已挂载的持久数据卷，凭据文件保存在卷外的受保护目录。首次初始化前确认 `state` 和 `media` 为空。已有实例直接使用 `serve`，不要重复初始化。

```sh
cargo build --locked --release -p family-server -p family-migrate
bin="${CARGO_TARGET_DIR:-target}/release"
umask 077
root=$(mktemp -d)
keys=$(mktemp -d)
"$bin/family-server" --root "$root" init
"$bin/family-server" --root "$root" issue --name '家庭管理员' --role owner --out "$keys/owner"
"$bin/family-server" --root "$root" issue --name '家人' --role commenter --ttl-seconds 604800 --out "$keys/guest"
"$bin/family-server" --root "$root" serve --bind 127.0.0.1:8080
```

`serve` 在前台运行，省略 `--bind` 时也监听 `127.0.0.1:8080`。以下命令可在启动服务前运行，也可在另一终端设置相同的 `bin`、`root`、`keys` 后运行。用项目自带的公开样本验证导入。

```sh
"$bin/family-migrate" --root "$root" import --input native/media --manifest preflight/examples/two-sources.json
"$bin/family-migrate" --root "$root" list
```

将 `collection` 设为 `list` 返回的目标集合 ID，`member` 设为所选 `issue` 输出的 `member_id`。逐集合运行 `audit` 并检查来源、数量、缺失项和受众。默认隔离的集合对所有 HTTP 成员不可见。对缺少来源总数的样本，先查看 `publish --help`，仅在接受缺口后显式使用 `--accept-incomplete`。

```sh
"$bin/family-migrate" --root "$root" audit --collection "$collection"
"$bin/family-migrate" --root "$root" publish --collection "$collection"
"$bin/family-server" --root "$root" grant --member "$member" --collection "$collection"
```

### 授权与吊销

| 角色 | 可见集合 | 发表评论与回复 | 获取原件 |
| --- | --- | --- | --- |
| `owner` | 全部已发布集合 | 可以 | 逐集合单独授权 |
| `commenter` | 已发布且已授权 | 可以 | 逐集合单独授权 |
| `reader` | 已发布且已授权 | 禁止 | 逐集合单独授权 |

`issue` 从系统安全随机源读取 32 字节，明文凭据只写入 `--out` 指定的新文件，权限为 `0600`。文件内容是一行 Bearer 凭据，末尾有换行。数据库只保存凭据的 SHA-256 摘要。命令输出为 JSON，含 `member_id`、公开吊销标识 `token_id` 和 Unix 秒 `expires_at`。保留这组标识供后续管理。默认有效期 2,592,000 秒（30 天），`--ttl-seconds` 必须为正数。不要把凭据放进 URL、命令行参数、日志或聊天。

以下命令按需单独执行。`old_token_id` 取自原凭据发放时的 `token_id`。同一成员的各台设备可以使用独立凭据，角色与集合权限共享。

```sh
# 给现有成员加发第二份凭据
"$bin/family-server" --root "$root" issue --member "$member" --out "$keys/second-device"
# 单独吊销第一份凭据
"$bin/family-server" --root "$root" revoke --token-id "$old_token_id"
# 允许取原件。再次 grant 时省略 --allow-original 会收回原件权限
"$bin/family-server" --root "$root" grant --member "$member" --collection "$collection" --allow-original
# 删除集合授权。owner 仍可浏览该集合的记录和讨论
"$bin/family-server" --root "$root" revoke --member "$member" --collection "$collection"
# 停用成员及其所有凭据，不能再向此成员加发凭据
"$bin/family-server" --root "$root" revoke --member "$member"
```

### HTTP 接口

`GET /health` 校验数据库与媒体卷标，可用时返回 `200` 和 `{"ok":true}`，失败时返回 `503`。其他接口要求单个 `Authorization: Bearer …` 请求头。以下示例适用于本机回环地址和支持 `-H @-` 的 curl。关闭 shell 跟踪，不使用 curl 的详细输出或请求转储。

```sh
set +x
base=http://127.0.0.1:8080
curl -q -fsS --noproxy '*' "$base/health"
family_api() {
  sed 's/^/Authorization: Bearer /' "$keys/owner" | curl -q -fsS --noproxy '*' -H @- "$@"
}
family_api "$base/v1/collections"
family_api "$base/v1/collections/$collection/records?limit=10&offset=0"
```

下表路径均接在 `/v1/collections` 后面。`c`、`r`、`a` 分别取自集合、记录和媒体响应中的 `id`。这些是本机内部 ID，相同文件在不同集合中的记录、权限和讨论互相独立。

| 方法 | 后续路径 | 内容 |
| --- | --- | --- |
| GET | 空 | 集合列表，含 `id`、`source`、`allow_original`（0 或 1） |
| GET | `/{c}/records`、`/{c}/records/{r}` | 记录列表或单条详情，含正文、作者显示名和时间 |
| GET | `/{c}/records/{r}/assets` | 按 `position` 升序列出 `position` 和 `asset_id`，保留重复引用 |
| GET | `/{c}/assets`、`/{c}/assets/{a}` | 媒体列表或单件详情，含类型、大小、MIME 和时间 |
| GET、HEAD | `/{c}/assets/{a}/original` | 单独鉴权的原件流或响应头 |
| GET、POST | `/{c}/records/{r}/comments` | 整条记录的讨论 |
| GET、POST | `/{c}/assets/{a}/comments` | 单件媒体的讨论 |

所有列表支持 `limit`（默认 50，范围 1–100）和 `offset`（从 0 开始），返回 `{"items":[…],"next_offset":…}`，末页的 `next_offset` 为 `null`。详情直接返回对象。记录和媒体按已解析时间倒序，评论按时间正序，同一时间用内部 ID 排序。时间字段为 Unix 秒，另有纳秒、原始时间字符串及精度字段。无法解析的时间保留原文，绝对时间为 `null`。跨页期间数据有变化时建议按 ID 去重并重新拉取。

评论列表同时包含 `origin=import` 和 `origin=native`，按 `parent_id` 还原回复关系，父评论可能在其他页。`attachment_id` 指向同一集合的媒体，读取原件仍需相应权限。响应不包含服务端路径、原文件名、完整元数据、外部作者 ID 或凭据。正文和显示名按原文返回，客户端应当按纯文本展示。原件可能自带 EXIF、定位等私密信息。

POST 使用 `Content-Type: application/json` 和一个 `Idempotency-Key`（1–128 个可见 ASCII 字符，不含空格）。JSON 必填 `body`，UTF-8 最多 16,384 字节，禁止空白正文，保留原始空格、换行和 emoji。可选 `parent_id` 必须属于同一集合、同一类型、同一目标。媒体评论还可选非负整数 `at_ms` 表示播放位置。整个请求体上限为 64 KiB。

```sh
# asset 取自媒体列表。每次新留言生成一个新键，重试沿用原键和内容
request_id=$(uuidgen)
family_api -H 'Content-Type: application/json' -H "Idempotency-Key: $request_id" \
  --data '{"body":"这里笑了 👨‍👩‍👧‍👦","at_ms":1250}' \
  "$base/v1/collections/$collection/assets/$asset/comments"
```

首次写入返回 `201` 和评论对象。同一成员在同一集合以相同键、目标和内容重试返回 `200` 和原对象，改变内容或目标返回 `409`。每次重试都会重新鉴权。无效、过期或吊销的凭据返回 `401`，角色或原件权限不足返回 `403`，未发布、不可见或不存在的目标返回 `404`。参数或请求体错误返回 `400`、`413`、`415` 或 `422`。错误响应不回显请求内容。

原件支持 `Range: bytes=0-1023`、`bytes=1024-`、`bytes=-512`，成功返回 `206`、`Content-Range` 和 `Content-Length`。无 Range 返回 `200`。无效、多段或越界范围返回 `416` 和 `Content-Range: bytes */长度`。没有强校验器，携带 `If-Range` 时回退到完整响应。HEAD 不下发正文。服务按块读取文件，检查文件类型和长度，完整摘要校验用本机 `audit`。

### 运行边界与验证

- 服务只提供明文 HTTP。在 NAS 已有 TLS 反代后运行，限制后端端口访问，透传 `Authorization`、`Idempotency-Key` 和 `Range`。关闭此路由的共享缓存、请求头和正文记录，在反代设置连接数、超时和限流。跨容器监听地址需结合内网隔离配置。
- 使用支持 SQLite WAL 和文件锁的本机文件系统，数据目录仅允许受信任的本机账户写入。CLI 和服务可同时打开同一实例。每个请求单独检查授权并使用 SQLite 事务，写操作串行执行，数据库繁忙或卷异常时可能返回 `503`。已开始的传输每读取 1 MiB 或间隔 1 秒时，在下一个块之前重查权限，失效即中止。已经写入网络缓冲或客户端的部分无法追回。
- 当前没有在线上传、缩略图、转码、网页登录或远端账户同步。仅获浏览权限的成员能看文字、媒体信息和讨论，不能播放或下载原件。
- 在工程根目录运行 `cargo fmt -p family-server --check`、`cargo test -p family-server --locked` 和 `cargo clippy -p family-server --locked --all-targets -- -D warnings`。集成测试使用临时数据根，在随机回环端口启动独立子进程。
