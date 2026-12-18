# 亲宝宝历史评论与时间迁移

从[在线时间轴](../tools/qbb-live/README.md)或授权导出清点历史。`family-migrate history` 将结果合并成私有清单，可同时写入 NAS、重新读取原件并核对差异。JSON、JSONL、NDJSON 与兼容的明文 SQLite 可作为本地输入。缓存仅供辅助，缓存中没有的月份也要在线检查。PC 助手的媒体目录缺少可靠的评论、作者和时间映射，不能把媒体数量当作历史评论的总量。

## 从一个没有私人数据的例子开始

在仓库根目录构建 `cargo build --workspace --locked --release`，或在 Mac 运行包根目录设置 `bin="$PWD/macOS-arm64"`。下例只用随包的公开媒体和虚构记录，先展示漏掉一页回复的情况，再补齐并导入独立测试目录。

```sh
umask 077
bin=${bin:-"${CARGO_TARGET_DIR:-target}/release"}
lab=$(mktemp -d)
sample=crates/family-qbb/tests/fixtures/history
"$bin/family-migrate" history --instance sample --input native/media \
  --evidence "$sample/records.json" --out "$lab/before"
"$bin/family-server" --root "$lab/nas" init
"$bin/family-migrate" --root "$lab/nas" history --instance sample --input native/media \
  --evidence "$sample/records.json" --evidence "$sample/replies.json" \
  --out "$lab/after" --apply
```

第一次报告缺 1 条回复。第二次合计 1 条记录、3 件媒体、2 条留言，其中 1 条是回复，重跑到另一个报告目录不会新增内容。`--apply` 只写入隔离集合，使用已有家庭库时不要执行示例中的 `init`。既有集合如果已经发布，需要先按[迁移手册](migration.md)撤回可见性并确认后续重新授权范围。

## 填入自己的来源

1. 通过[亲宝宝官方数据访问和转移渠道](https://t.qbb6.com/cnt0/html/app/privacy/index.html)申请能取得的记录、评论和回复明细、原目标、作者代号、精确时间与时区、完整文件标识、顺序和统计总数。请其他成员按需要补充其有权导出的资料。若旧设备已有可读取的本地备份副本，可先在本地检查它是否具备下表的列。工具不登录第三方账号，不处理登录凭据，也不读取运行中应用的私有目录。
2. 选择一个稳定且匿名的 `--instance` 作为目标集合代号。仅含一个明确空间时自动识别，多个空间时用 `--bid` 指定其准确来源 ID，逐空间执行。工具保存来源标识的摘要以防混库。摘要只作一致性检查，不是匿名化措施。旧版没有来源绑定的清单使用不同的实例代号。
3. `--input` 指向一份静止的只读媒体目录，只有评论资料时可使用空目录。每份本地资料使用一次 `--evidence`，多页资料可以合并成每行一页的 JSONL。每次 `--out` 指向一个新目录。报告和清单含有敏感内容，留在本地私有目录。第一次先不加 `--apply`，检查覆盖范围再正式写入。
4. 支持同一截止点的互补快照。对于旧记录追加的新评论，需要把旧月份的讨论页一并重新纳入。相同 ID 和同样的内容会去重。正文、时间、父项或来源范围互相矛盾时停止写入，保留原证据核对。导入已存历史后发现旧字段有变化时不自动覆盖，先在隔离新实例演练。

Docker 运行时在 `deploy/` 使用已初始化的持久目录。例如下面的资料包含一份本地历史快照和一组补充评论，实际文件名与位置由你指定。`--evidence` 可只使用一种来源。`migrate` 容器无网络，`/inbox` 为只读。

```sh
docker compose run --rm migrate history --instance family-one \
  --input /inbox/media --evidence /inbox/activity.sqlite \
  --evidence /inbox/pages.jsonl --out /reports/history-01 --apply
```

## 识别规则和证据强度

| 资料 | 处理方式 | 不能据此证明的内容 |
| --- | --- | --- |
| 记录页 | `bid` 加 `records` 或 `list` 数组，或带 `bid` 的单条 `actid` 记录。读取 `des`、`itemList`、`commentList` 和嵌套 `replyList` | 字段映射属于本工具支持的输入形式，未取得官方全量导出格式承诺 |
| 单独的评论页、回复页 | `page_kind` 取 `comments` 或 `replies`，显式提供 `bid`、`actid`、`list`。回复页另外带 `parentId`。支持 `total` 和 `hasMore`。独立评论可使用 `target_kind` 和 `target_id` 指明媒体或记录 | 无法从 `replyId` 单独确定它代表自身还是父项。父评论缺失时按原 ID 隔离，后续补齐。不会凭昵称、相同时间或同一天推断归属 |
| SQLite 记录候选 | 只读检查 `TbActivity` 普通表，要求 `bid, actid, local, actiTime, data`。仅解析 `local=0` 且 `data` 为可读 JSON 对象的记录。记录内外 ID 必须吻合。表时间和内层时间不同则保留两份并提示冲突 | 该表名与列组合是 APK 静态线索形成的候选，未获真机数据库确认。`local=0` 只是保守的读取条件。缓存条数不能证明完整远端历史 |
| SQLite 下载映射 | 用 `TbDownloadTask.task_id` 和 `TbDownloadFile.task_id` 按 `bid` 关联，只收 `act_id, item_id, fid, sort_index, local_path`。可接受的文件路径必须是当前快照下的精确相对路径 | 任务起止、更新时间和文件修改时间不代表拍摄或留言时间。绝对路径、授权地址和临时链接不作为媒体键 |
| `TbLocalComment` | 记录表存在的信号，不提取本地待发正文 | 缺少可靠的本地草稿与已发布评论判别依据。不能把本地发送队列直接写成家人的历史留言 |
| 媒体 | `itemList[].data` 可为 JSON 对象或 JSON 字符串。使用完整 `fid`，以精确相对路径或唯一 SHA-256 匹配。单独的 `assets` 映射可补充路径 | 无匹配文件保留缺口。目录内其他未绑定文件不会混入这个空间。文件名尾六位相同、日期相同均不足以自动认领 |

数据库只读打开，拒绝符号链接、同名视图、非 SQLite 源以及旁边仍有 WAL、SHM 或 journal 的副本。请使用由原持有方导出的自包含一致性快照，不要删掉日志来绕过检查。加密或不兼容格式需先取得系统支持的可读取导出。无法识别的行不计入已恢复。JSON 元数据只取已支持的字段，原始快照仍应单独保留。

### 时间与对账

- 记录时间按 `recordTime`、`actiTime`、`actTime`、`date`、`day` 选取有效值。发表、修改、拍摄、留言分别保存。留言优先保留 `time_raw` 或 `commentTime`，再参考明确的创建时刻。可识别的多个来源时间保留在 `metadata.source_clocks`。缺时区的本地时间、只有日期、完全缺失分别标记。数字时间按位数推断单位，保留原文。时区偏移、纳秒余数和 emoji 原文见[数据库字段](storage.md)。
- `coverage.json` 的 `linked.comments` 包括回复，`linked.replies` 为其中的子集。`expected` 需要外部提供该空间同一截止点的去重总量。`commentCount` 按记录下含回复的留言数比对，`replyNum` 按该留言的直接回复数比对。源平台的计数口径可能不同，`differences` 给出声明数和关联数供逐条核实。`duplicates` 是去重的重复留言观测次数。
- `scope=unknown` 表示总数未齐，`incomplete` 表示当前资料存在可见差异，`matched_declared_counts` 只说明所给统计和已关联数量吻合。`remote_verified` 始终为 `false`。另外核对 `times` 里的 `instant`、`day`、`local`、`unknown`、`unparsed`，不能把数量吻合直接当作时间完整。
- `manifest.json` 保存导入内容，`gaps.json` 保存已知差异。`--apply` 还会产生 `audit.json`、`storage-gaps.json`，分别给出持久库回读及完整性问题。清单生成成功和落盘成功是两个阶段。即使所有文件哈希都正确，仍要分别复核历史评论总数和时间精度。

## REA 静态证据备忘

使用 REA 6.5.0 在本地分析发行包。以下哈希只标识对应样本。没有运行第三方客户端或访问业务接口。

| 样本 | SHA-256 |
| --- | --- |
| Android 11.17.1，版本码 3901 | `98b0a81f04f92686aca4672af785a6d4e7ff1d3ee9f9edfd8efd1ed62a9aec51` |
| [官网](https://www.qinbaobao.com/) Mac 助手 1.0.5 DMG | `646b816328b3a20bc4b24427aac0cc48a23c8f17e7dfb737dc81d90d5dbb28b2` |
| Windows 助手 1.0.5 EXE | `0694fb1c841333d4920049ece0d08e91655a3c342a6541e6f96cb1bb688efa9c` |

**PC 助手。** `inspect-pe-resources` 核对 Windows 资源，分别对两份 `app.asar` 的同步块、应用入口和预加载脚本进行 `analyze-javascript-application`。每端解析 3 个脚本、访问 36,845 个 AST 节点。针对 `actiTime` 的 `trace-javascript-semantics` 找到 3 个属性种子，自动传播结果仍为 `ambiguous`。进一步对比两个包的 source map 和编译输出，`src/views/babyList/index.vue` 的 47,701 字符正文按换行标准化后一致，主进程 `downloadItem` 处理段也一致。

| 助手源码映射位置 | 观察与迁移影响 |
| --- | --- |
| `index.vue` 第 712–732、754–768、857–862 行 | 列表请求以 `actiTime` 升序，每次 200 条，后续从末行时间加一开始。相同时间跨页需要专门核对，无法由此证明线上实际漏项。新工具逐页按 ID 合并，不按时间去重 |
| 第 774–846 行 | 记录与媒体任务分开，任务中有 `actiTime`、`updateTime`、条目和文件 ID，文件名只保留设备本地日期和尾六位。描述文字构造后未加入下载队列。发布版此同步块没有保留源码中的列表调试输出 |
| 第 878–883、912–934、950–977、989–1017 行 | 路径存在时可跳过，部分异常也走完成处理。同步结束会清空 `lastActiTime` 和 `itemIndex`，另记 `lastBackupTime` 与 `lastSyncDoneTime`。后两者是操作时间 |
| `background.js` 的 `downloadItem` | 样本中看到媒体字节写流和成功回调，没有确认随文件输出评论、作者或原记录时刻。两端同步代码中未证实存在历史评论导出通道 |

**Android。** REA 的 `search-android-classes` 仅能枚举 7 个类，搜索 `Comment` 命中 0。`identify-flutter-build` 和 `inspect-dart-aot` 只提供部分词项，存在商城、社区等其他评论场景。没有据此推断家庭空间的数据模型。

直接复核该 APK 中解压后的 `classes.dex` 字符串字节位置。`TbActivity` 在 58,361,643，含 `bid, actid, local, type, actiTime, data, photo, video, audio` 的 SQL 片段在 57,856,483 附近。两个字符串分离，无法证明实际配对。`TbLocalComment` 在 58,362,461，`startUploadLocalComment` 在 58,806,171，`deleteAllCloudActivity` 在 58,473,956。这些信号提示本地队列和云端缓存都可能存在。`TbDownloadFile` 与 `TbDownloadTask` 则能看到完整建表语句，分别在 1,722,760 和 1,723,323。样本中还存在 `commentCount`、`replyList`、`replyNum`、`hasReplyMore` 和 `commentTime`，字段归属仍需真实导出验证。

**验证边界。** 按候选记录结构与下载表声明建立合成快照，用 REA `inspect-sqlite-database` 核对表和迁入后的 UTF-8 正文、前导零 ID、原时刻、纳秒和时区偏移。另用 401 条同毫秒记录、两处重复页边界、1 条后补回复测试缺口发现与重放，合并后得到 402 条留言及回复。该测试说明工具能处理这些输入，真实空间的总量只能通过授权快照和独立来源计数确认。
