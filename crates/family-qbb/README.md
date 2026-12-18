# family-qbb

亲宝宝来源适配器将本地只读媒体快照与有权取得的 JSON 或 CSV 导出物转成 `family_core::Manifest`（版本 1，`source = "qbb"`）。在命令行使用 `family-migrate prepare`，Rust 集成调用下列入口。

```rust
pub fn prepare(
    root: &Path,
    instance: &str,
    metadata: Option<&Path>,
) -> anyhow::Result<family_core::Manifest>;
```

```rust
use std::path::Path;

// 只清点媒体：不会补造记录、评论、作者、时间或受众。
let media_only = family_qbb::prepare(Path::new("/path/to/亲宝宝"), "baby-one", None)?;

// 媒体 + 标准化 CSV 目录（或单个 .json 文件）。
let full = family_qbb::prepare(
    Path::new("/path/to/亲宝宝"),
    "baby-one",
    Some(Path::new("/path/to/export")),
)?;
let text = serde_json::to_string_pretty(&full)?;
```

`instance` 为同一宝宝空间的稳定实例代号，去掉首尾空白后必须非空、不含控制字符或路径分隔符。返回值总是 `version = 1`、单个 `Source`；同一输入重复调用得到字节一致的清单。

## 输入一：媒体根目录

Mac 版 PC 助手 1.0.5 的静态分析显示同步路径形如 `亲宝宝/<昵称>/<年-月>/<年-月-日>-<文件 ID 末六位>.<扩展名>`。本库递归清点用户明确选定的根目录，不跟随符号链接、不写任何文件、不联网：

```text
亲宝宝/
  小宝/2024-02/2024-02-29-000001.jpg     "photo-A"
  小宝/2024-02/2024-02-29-000002.MOV     "video-A"
  小宝/2024-02/notes.txt                 "not media"（计入 skipped 与缺口）
  小宝/2024-03/2024-03-01-ABC123.m4a     "audio-A"
  外婆/2024-02/2024-02-29-000001.jpg     "photo-B"（同日同尾号，独立身份）
```

- 每件媒体流式算 SHA-256、记录字节数、按**扩展名小写比较**推定 `kind`（photo / video / audio），`path` 与文件名大小写原样保留；读取前后核对长度与修改时间。
- 身份键 `local-<sha256(相对路径)>`，与 `preflight` 的临时键一致。相同日期、相同末六位、相同昵称、相同文本、相同哈希都**不会**触发合并或关联；相同哈希只说明字节相同。
- `day_hint` 只在「父目录等于 `YYYY-MM`、文件名 `YYYY-MM-DD-<6 位字母数字>`、日历日期合法」时给出，并留 `filename_date_hint` 缺口说明它只是设备本地日期线索，不是拍摄时刻、时区或身份键。
- 扩展名不认识的文件计入 `skipped`，逐项留 `unclassified_file` 缺口；**符号链接、越界路径、空文件、非 UTF-8 相对路径、疑似凭据/签名地址的路径都直接报错**，不静默略过。
- 类型只是扩展名推定，不做图片/视频解码、EXIF、时长或画质验证。

## 输入二：`metadata`

`None` 为仅媒体扫描，留 `metadata_absent` 缺口。传路径时可以是一个 `.json` 文件、一个 `.csv` 文件，或一个目录（按文件名排序处理其中的 `.json` / `.csv`；目录内的子目录、符号链接报错，其余文件留 `unknown_metadata_file` 缺口）。所有文件必须是 UTF-8，允许 UTF-8 BOM。

目录例（`tests/fixtures/csv/`，可直接使用）：

```text
assets.csv  records.csv  comments.csv  replies.csv
attachments.csv  reactions.csv  authors.csv  expected.csv
```

### A. 标准化 JSON 文档（显式对象字段映射）

`tests/fixtures/json/export.json` 是完整可运行示例（节选，键名大小写不敏感）：

```json
{
  "format": "family-qbb/1",
  "expected": {"assets": 4, "records": 1, "comments": 3},
  "assets": [
    {"id": "file-90071992547409931",
     "path": "亲宝宝/小宝/2024-02/2024-02-29-000001.jpg",
     "record_id": "123456789012345678901234567890", "item_id": "item-001",
     "position": 0, "kind": "photo", "sha256": "0b25…", "bytes": 7,
     "author_id": "u-0001", "author_name": "妈妈",
     "quality": "platform_export", "captured_at": "2024-02-29T10:00:00+08:00"}
  ],
  "records": [
    {"id": "123456789012345678901234567890", "kind": "post",
     "text": "周末小记 🧡", "date": "2024-02-29",
     "published_at": "1719835200000", "updated_at": "2024-03-01 09:00:00",
     "author_id": "u-0001", "author_name": "妈妈"}
  ],
  "comments": [
    {"id": "c-1", "target_kind": "record",
     "target_id": "123456789012345678901234567890",
     "author_id": "u-0001", "author_name": "妈妈", "body": "这天真开心 😀",
     "time_raw": "2024-02-29T12:00:00+08:00",
     "replies": [
       {"id": "c-2", "author_id": "u-0002", "author_name": "外婆",
        "body": "我也记得那天 [微笑]", "time_raw": "2024-02-29"}
     ]},
    {"id": "c-3", "target_kind": "asset", "target_id": "file-90071992547409931",
     "author_id": "u-0002", "author_name": "外婆", "body": "这一片是我切的 👍🏽",
     "time_raw": "2024-02-29 12:05:00", "at_ms": 1234, "attachment_id": "att-1"}
  ],
  "attachments": [
    {"id": "att-1", "comment_id": "c-3", "kind": "voice",
     "path": "亲宝宝/小宝/2024-03/2024-03-01-ABC123.m4a", "body": "语音留言"}
  ],
  "reactions": [
    {"id": "like-1", "target_kind": "record",
     "target_id": "123456789012345678901234567890", "author_id": "u-0002", "emoji": "❤️"}
  ],
  "authors": [{"id": "u-0001", "name": "妈妈", "role": "母亲"}]
}
```

- `assets` / `files` / `file_map`：**显式完整文件映射**。`path` 必须是快照内真实存在的相对路径；给出 `id` 时替换临时键；给出 `sha256` / `bytes` / `kind` 时与实际文件核对，不符即报错。`record_id` + `item_id` + `position` 建立记录—条目—媒体关联并保留原始条目 ID（写进资产 `metadata.item_ids`）。
- `records`：`id` 必填，`kind` 只接受 `post` / `posting` / `growth_day`（默认 `post`）；`assets` 数组元素可以是媒体来源键或完整相对路径，否则留 `unmapped_item_path` 缺口。
- `comments` / `replies`：`target_kind` 只能是 `record` 或 `asset`；`replies` / `replyList` / `children` 可嵌套，父 ID 与目标由嵌套结构继承。目标缺失留缺口并排除评论，缺父项不会静默改成顶层，跨讨论与成环直接报错。
- `attachments` 用 `comment_id` 关联评论。`Comment.attachment_id` 指向对应的媒体来源键，原附件代号保留在 `metadata.source_attachment_id`，全部映射保留在 `metadata.attachments`。附件代号与文件代号不同。完整路径和媒体键冲突会停止导入。
- `reactions` / `likes`：核心清单 v1 没有点赞实体，只以白名单 `metadata.reactions` 保留原文并留 `reaction_not_native` 缺口，不生成评论、不推断全体点赞者。
- `authors` / `members`：核心清单没有成员实体，来源代号与显示名保留在各实体字段，名册留 `author_roster_not_native` 缺口；同名不同代号留 `ambiguous_author_name`，**不合并**。
- `expected` / `counts`：对象 `{assets,records,comments}` 或数组行；`null` / 空 CSV 单元格表示「未知」，不是 0。

顶层也接受数组（每个元素按 `actid` / 评论 / 文件映射 / 记录的特征判别），或 `data` / `list` / `result` / `items` 一层包装。不认识的顶层键、行字段留 `unknown_json_field` 缺口，不认识的结构直接报错。

### B. 常见本地 JSON（`actid` / `actiTime` / `itemList`）

`tests/fixtures/json/act-history.json`（节选）：

```json
{
  "data": [
    {
      "actid": 123456789012345678901234567890,
      "actiTime": 1719835200000,
      "content": "带日期的记录 👶",
      "authorId": "u-0001",
      "itemList": [
        {"itemId": "item-001", "path": "亲宝宝/小宝/2024-02/2024-02-29-000001.jpg", "sort": 0},
        {"itemId": "item-002", "path": "亲宝宝/小宝/2024-02/2024-02-29-000002.MOV", "sort": 1},
        {"itemId": "item-003", "tail": "000001"}
      ]
    },
    {"actid": "0000000000000000000000000000000001", "actiTime": 0,
     "updateTime": 1719835200, "date": "2024-03-01", "content": "回退时间的记录"}
  ]
}
```

- `actid` 可以是未加引号的超大数字；`serde_json` 的 `arbitrary_precision` 保留原始十进制字面量，**绝不经过 f64**。
- 正数 `actiTime` 保留在 `metadata.acti_time_raw`，缺少记录日期时用它填充 `date`。无有效记录时间时 `updateTime` 只保留为更新时间与目录日期线索，并记录 `time_fallback`。只有明确的发布时间才进入 `published_at`。按长度推断的数字时间记录 `timestamp_unit_assumed`。
- 每条记录内的 `commentList`、`comments` 或 `comment_list` 支持嵌套回复。`des` 可用作记录文字。独立的 `emoji` 字段以字符串保存在 `metadata.emoji`，正文中的 Unicode 序列原样保留。缺少父评论或目标的留言进入 `pending_comments`，仅供本机校对，之后重新准备完整快照可补齐。
- `itemList` 条目只有**完整相对路径**或**已显式映射的媒体 ID** 才建立关联；只有尾号、同日、近似文本的条目留 `item_without_path` 缺口。
- 未显式映射时，媒体仍是 `local-` 临时键；记录与媒体的关联只能证明「这两个本地文件同属一条导出记录」。

### C. 标准化 UTF-8 CSV 目录

一个文件一张表，列名大小写不敏感（下表用小写示意），空单元格视为 `null`。未认识的列留 `unknown_csv_column` 缺口；列数不一致、列名重复、列名含控制字符、空 CSV 文件报错。CSV 的 `records.csv` 不提供 `assets` 列（该列必须是 JSON 数组），记录—媒体关联通过 `assets.csv` 的 `record_id` 建立。

| 文件（别名） | 列 |
| --- | --- |
| `assets.csv`（`files.csv` / `file_map.csv`） | `id,path,record_id,item_id,position,kind,sha256,bytes,author_id,author_name,quality,captured_at` |
| `records.csv` | `id,kind,text,date,published_at,updated_at,author_id,author_name,status` |
| `comments.csv` / `replies.csv` | `id,target_kind,target_id,parent_id,author_id,author_name,body,time_raw,updated_at,at_ms,attachment_id,status,emoji` |
| `attachments.csv` | `id,comment_id,asset_id,kind,path,body,time_raw,emoji` |
| `reactions.csv`（`likes.csv`） | `id,target_kind,target_id,author_id,emoji,time_raw` |
| `authors.csv`（`members.csv`） | `id,name,role` |
| `expected.csv`（`counts.csv`） | `entity,count` |

真实示例（`tests/fixtures/csv/`）：

```csv
# assets.csv
id,path,record_id,item_id,position,kind,sha256,bytes,author_id,author_name,quality
file-90071992547409931,亲宝宝/小宝/2024-02/2024-02-29-000001.jpg,rec-csv-1,item-001,0,photo,0b25c99eeaffc9bffd69ad6b668d291acc0cef7268cbe5281774da53fd6c2eda,7,u-0001,妈妈,platform_export
```

```csv
# records.csv（表头故意大写，验证大小写不敏感）
ID,KIND,TEXT,DATE,PUBLISHED_AT,AUTHOR_ID,AUTHOR_NAME
rec-csv-1,post,"周末小记 🧡",2024-02-29,1719835200000,u-0001,妈妈
```

```csv
# comments.csv
id,target_kind,target_id,parent_id,author_id,author_name,body,time_raw,at_ms,attachment_id
c-csv-1,record,rec-csv-1,,u-0001,妈妈,"这天真开心 😀",2024-02-29T12:00:00+08:00,,
c-csv-2,asset,file-90071992547409931,,u-0002,外婆,"这一片是我切的 👍🏽",2024-02-29 12:05:00,1234,
```

```csv
# replies.csv
id,target_kind,target_id,parent_id,author_id,author_name,body,time_raw
c-csv-3,record,rec-csv-1,c-csv-1,u-0002,外婆,"我也记得那天 [微笑]",2024-02-29
```

```csv
# expected.csv（2 与清单 3 条评论不符 → count_mismatch 缺口）
entity,count
assets,4
records,1
comments,2
```

`attachments.csv`、`reactions.csv`、`authors.csv` 的样例行见 `tests/fixtures/csv/`；其中 `authors.csv` 故意让两个不同代号都叫「妈妈」并带未知列 `REMARK`，用于验证同名不合并与 `unknown_csv_column` 缺口；`misc.csv` 用于验证 `unknown_metadata_file` 缺口。

## 字段与保真规则

- **别名**：JSON 键与 CSV 列名按别名表大小写不敏感匹配，常见同义名如 `actid/recordId/id`、`fileId/asset_id`、`commentId`、`itemId/sort/position`、`content/text/body`、`createTime/published_at`、`nickName/author_name` 等。同一个别名出现仅大小写不同的两个键（如 `id` 与 `ID`）视为歧义并报错。**值一律区分大小写、原样保留**，包括路径、昵称、前导零 ID 和超过 JS 安全整数的数字 ID。
- **ID**：全部按字符串保存；数字经 `Number::to_string()` 保留原始字面量。不按同日、末六位、文件名、昵称、文本或哈希推断身份。同键内容冲突、同一显式键映射两个文件、摘要/长度/类型不符均报错。
- **时间**：`date`、`published_at`、`updated_at`、`captured_at`、`time_raw` 保留原文，绝不用导入时间填充，也不折算 UTC。分类结果写入实体 `metadata.time`（`precision` / `unit` / `timezone`，毫秒时另有 `unix_ms` / `unix_s` / `remainder_ms`），支持纯数字毫秒或秒（假设单位）、`YYYYMMDD`、`YYYY-MM-DD`、RFC 3339、无时区本地时间；低精度、时区未知、单位假设、无法识别分别留 `date_only` / `timezone_unknown` / `timestamp_unit_assumed` / `time_precision_unknown` 缺口。`at_ms` 只接受非负十进制整数，否则留 `at_ms_invalid` 并留空。
- **emoji 与表情语义**：正文、表情、ZWJ 序列、肤色修饰符、变体选择符原样保留，不归一化、不截断；疑似短码（`[微笑]`、`[:smile]`、`/微笑` 形式）留 `emoji_shortcode` 缺口，不推断语义。
- **作者**：`author_id` 原样保留；评论缺少作者代号时只用「该行独有」的 `unresolved-author-<sha256(来源文件:评论 ID)>` 占位并留 `author_id_missing`，同名成员绝不合并；角色/亲属称谓不推断为权限。
- **完整率分母**：`expected` 只来自显式 `expected.json` / `expected.csv`；没有分母留 `expected_unknown`，清单条数不能当分母；给出分母但与清单条数不符留 `count_mismatch`（含源端总数与本清单条数）。`skipped` 与未匹配关系另有缺口。
- **凭据与签名地址**：只把白名单标量写入清单，不整份复制原始对象。正文中疑似签名 URL、`token=`、`Cookie:`、`Authorization:` / `Bearer`、`X-Amz-`、`q-signature`、密钥等片段替换为 `[redacted]` 并留 `sensitive_value_redacted` 缺口（其余原文、emoji 保留）；身份键与路径出现此类片段直接报错。缺口说明只含键名与静态描述，不含绝对路径或取值。
- **关系**：记录、媒体、作者先建，再校验评论目标、父回复、跨讨论、成环和附件引用；允许回复先于父项到达。核心清单 `deny_unknown_fields` 的结构可直接反序列化本库产物。

## 缺口码

| 类别 | 码 |
| --- | --- |
| 覆盖与分母 | `metadata_absent`、`expected_unknown`、`count_mismatch`、`unclassified_files`、`unclassified_file`、`unknown_metadata_file` |
| 未知字段 | `unknown_json_field`、`unknown_csv_column`、`unknown_expected_entity` |
| 身份与关联 | `provisional_asset_id`、`unmapped_asset_path`、`unmapped_asset_id`、`unmapped_item_path`、`item_without_path`、`unmapped_record_link`、`unmatched_comment_target`、`missing_parent_comment`、`unmatched_reaction_target` |
| 时间 | `filename_date_hint`、`time_fallback`、`timestamp_unit_assumed`、`date_only`、`timezone_unknown`、`time_precision_unknown`、`at_ms_invalid` |
| 作者、表情、附件 | `author_id_missing`、`ambiguous_author_name`、`author_roster_not_native`、`author_role_not_native`、`emoji_shortcode`、`reaction_not_native`、`unmatched_attachment`、`unattached_attachment`、`unmatched_attachment_asset`、`unmapped_attachment_path` |
| 脱敏 | `sensitive_value_redacted` |

缺口按 `(code, entity, key)` 去重并排序；跨讨论、成环、坏摘要、越界、符号链接、空文件、非 UTF-8、未知顶层结构、大小写歧义、内容冲突属于**显式错误**，不进缺口。

## 假设与限制

输入格式是本项目约定，亲宝宝实际能提供的字段需要用导出物核对。Mac 助手用正数 `actiTime` 或回退的 `updateTime` 按设备本地日期格式化文件名。文件 ID 只保留末六位，已有同路径文件时可能跳过，部分异常也会计入完成。当前样本的媒体写盘链路未确认会输出记录文案、评论正文、作者或回复关系。

- 文件名日期只作 `day_hint`；不推断拍摄时刻、时区、质量档位或记录分组；同日同尾号不合并。
- 记录文案、评论、回复、作者、附件、点赞、可见范围、撤权历史都需要另取有依据的正式结构化导出或有权限成员提供的资料；只拿到媒体时覆盖率一律 `unknown`。
- `actid` / `actiTime` / `itemList` 等字段名来自静态分析的常见本地 JSON 假设；时间单位、时区、条目顺序仍以导出原文与缺口为准。
- 核心清单 v1 没有成员、点赞/表情、受众/权限快照实体；相应内容只保留白名单 metadata 或明确缺口，不自动赋权、不生成评论、不推断可见范围。
- 本库根据文件扩展名识别类型。迁移 CLI 在生成清单时另读照片 EXIF 和媒体容器时间线索。`quality` 只是来源明确给出的标签，画质和可播放性应另行验证。
- 适配器只读取本地快照。请将原始导出和生成的清单放在私有目录，不要提交到源码仓库。

## 验证

```sh
cargo test -p family-qbb --locked
cargo fmt -p family-qbb --check
cargo clippy -p family-qbb --all-targets --locked -- -D warnings
```

`tests/behavior.rs` 使用 `tests/fixtures/` 的小样例与 `tempfile` 临时目录，覆盖仅媒体扫描、同日同尾号碰撞、非法日历日期、符号链接/空文件/越界/凭据路径、标准化 JSON 完整映射、`actid` 常见 JSON、超大数值 ID、CSV 目录、嵌套回复、附件与表情、同名成员、分母与缺口、脱敏、未知数据显式化和确定性重复运行。
