# 存储模型与历史保真

一个 `--root` 代表一个家庭。容器镜像只含程序。挂载目录 `state` 保存数据库、WAL 和共享内存文件，`media` 保存同卷暂存与原件。首次 `init` 需要两个空目录。后续打开时比较 SQLite 的 `instance.id` 和 `media/.family-volume`，缺卷、错卷或版本不符拒绝启动。按本地文件系统使用 SQLite WAL 和 `synchronous=FULL`。不要直接将活动数据库放在 SMB 或 NFS 上。

表和约束以 [schema.sql](../crates/family-core/src/schema.sql) 为准。SQLite 使用 UTF-8 和 STRICT 表，`user_version=1`。API 与迁移器使用参数绑定。结构化字段与原始时间同时保存。

| 表 | 关键字段 | 约束与含义 |
| --- | --- | --- |
| `collections` | `source, instance, state, policy_rev` | `source + instance` 唯一。一个来源集合共用同一读者范围，新集合处于隔离状态 |
| `assets` | `id, external_id, kind, filename, bytes, sha256, mime, captured_at, captured_nanos, capture_raw, capture_precision, capture_offset_min, day_hint` | 对象位于 `media/objects/<collection_id>/<前两位>/<sha256>`。同集合允许复用相同字节的对象，跨来源独立保存。业务身份不由哈希决定 |
| `records` | `external_id, kind, text, author_id, author_name, date_raw, recorded_at, recorded_nanos, date_precision, date_offset_min, published_raw, published_at, updated_raw, updated_at` | `post`、`posting`、`growth_day` 可以拥有独立讨论。发布时间和修改时间单独保留，不挪作拍摄时间 |
| `record_assets` | `record_id, position, asset_id` | 位置从 0 开始，两侧外键必须同集合。排序按原记录顺序 |
| `comments` | `origin, external_id, target_kind, target_id, parent_id, author_id, author_name, body, time_raw, created_at, created_nanos, time_offset_min, time_precision, updated_raw, updated_at, at_ms, attachment_id, metadata` | 记录或单项媒体恰选其一。生成列与复合外键强制父评论属于同一目标。附件键指向本集合媒体，原附件代号存在元数据中 |
| `pending_comments` | `external_id, payload, run_id` | 缺目标或缺父项时隔离，完整保留已解析的评论，不通过 API 公开。后续快照补齐并核对后移回正式关系 |
| `import_runs, import_gaps` | `manifest_hash, expected_json, result_json, code, entity, source_key, detail` | 每个来源独立提交。保留每次执行结果与差异，默认审核最近成功的完整输入，核对最新输入数和库内累计数 |
| `members, auth_tokens, collection_grants, audit_log` | `role, token_hash, expires_at, revoked_at, allow_original` | 历史作者代号与登录身份独立。每次请求复核授权，非公开集合不经 HTTP 发布 |

## Emoji 与表情含义

`body`、`text`、显示名、来源 ID 使用 SQLite `TEXT`。不按 UTF-16 单元截断，不做 Unicode 归一化或全半角转换。用户输入中的前后空格、换行、组合字符、肤色、旗帜、ZWJ 家庭和变体选择符都有回读测试。HTTP 新留言按 UTF-8 字节数限制为 16,384 字节，超限拒绝，历史导入不套用前台长度限制。JSON 和 CSV 来源中疑似凭据或带签名的地址会被适配器标记脱敏，出现这一类缺口必须回原始证据核对。

正文内的 `👩🏽‍🚀` 和 `[拥抱]` 保留原文。独立的 `emoji` 标量放在 `metadata.emoji`，读取评论的 API 会返回这个字段。点赞或反应列表保留在对应对象的 `metadata.reactions`，供离线导出回读。厂商贴纸依赖的原始图片需要另有授权文件和对应关系，不能按名称猜成标准表情。以后如果适配 MySQL，库、表、字段和客户端连接统一使用 `utf8mb4`，外部 ID 使用区分大小写的二进制排序规则，重跑同一套往返用例。

## 时间的精度和语义

- 时刻列是 UTC Unix 秒，`*_nanos` 保存秒内纳秒，`*_offset_min` 保留时区偏移，原始文本始终另存。10、13、16、19 位纯数字按秒、毫秒、微秒、纳秒解释，规则需对照实际来源单位。示例 `1735660800123` 还原为 `1735660800` 秒和 `123000000` 纳秒。
- `2025-04-12` 与 `20250412` 仅表示日历日。无时区的本地时刻保留原文，无法确定的绝对时刻为 `NULL`。`at_ms` 仅表示播放位置。源时间缺失时 `imported_at` 不参与填补。
- `actiTime` 为正数时没有明确记录日期才作为记录时刻。`updateTime` 单独记录，文件名中的本地日期仅作线索。照片解析 EXIF 的 `DateTimeOriginal`、`SubSecTimeOriginal`、`OffsetTimeOriginal`，不把定位信息提到公开列。视频及 M4A 的 `mvhd` 创建时间保留为容器线索，剪辑可能改变它。

## 写入和恢复边界

源文件以流式方式复制到目标同目录的临时文件，边写边算 SHA-256。校验字节和摘要后刷盘，以不可覆盖方式发布对象，最后在单个来源事务内登记媒体、记录、讨论和差异。失败或中止时已写对象可以在重试时校验复用。断点粒度是完整文件，单个未完成的大文件需重传。失败时可能留有未引用的对象或临时文件，不自动清理，避免误删。

需要保留账号和权限时，停止写入并停止服务，复制 `state/` 与 `media/` 到同一个备份快照，验证数据库与原件后再启用。离线导出的 `manifest.json` 与媒体可以重建内容，但不会备份授权、凭据和运行日志。恢复到其他环境时重新发放权限，复查旧的删除和撤权记录。
