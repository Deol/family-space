# 亲宝宝历史迁移

**先清点线上历史。** 当前账号从未查看的旧记录也属于目标范围。优先取得覆盖完整日期区间的正式导出或使用平台许可的分页接口。Android 上可以通过[前台时间轴采集器](../tools/qbb-live/README.md)逐页遍历，记录哪些详情已访问、哪些没有可靠入口。设备缓存仅用于找线索，不决定扫描起点、终点、时间范围和总数。

[history 自动合并与时间核对](qbb-history.md)接收在线采集产生的资料或其他授权导出。界面观察、正式数据和离线辅助快照分别核对，无法可靠关联时保持分开。只有普通媒体目录或标准化 CSV 时，使用下方的 `scan` 与 `prepare`。工具不需要亲宝宝的账号密码。

## 准备三类输入

| 来源 | 如何取得 | 可核对到什么程度 |
| --- | --- | --- |
| 精选媒体 | 用[官网 PC 助手](https://www.qinbaobao.com/)按空间和月份同步到新的空目录，或使用手机「照片与视频」的批量下载。把异地成员有权补交的文件分批保存 | 手机 Android 11.17.1 提示每批 99 项照片或视频。Mac 助手 1.0.5 同步器有音频选项和计数，需核实实际落盘。剪辑版和旧手机原片分别保留 |
| 记录、评论、作者与时间 | 在「我的 → 通用设置 → 隐私 → 个人信息浏览与导出」申请，也可通过[官方隐私政策](https://t.qbb6.com/cnt0/html/app/privacy/index.html)列出的访问、复制和转移渠道询问其他家庭成员授权条件 | 需要记录 ID、媒体完整 ID 与顺序、作者代号、正文、父评论、目标、各时间的单位和时区、附件与来源总数。官方资料未承诺一次提供全部家庭历史 |
| 仅在页面可见的留言 | 保留展开评论及回复的截图或人工抄录。用[离线补录助手](../tools/comment-review/README.md)核准后合并 | OCR 只生成候选文字，无法判断未展开内容、缺失表情或真实作者。不可把文字框数当留言总数 |

PC 助手的文件名通常只含本地日期和文件 ID 尾号。日期可能来自记录时间或更新时间。同路径文件可能被跳过。目录中没有评论时，不从文件名、昵称和时间推断评论目标。个人资料导出也不能自动视作全空间导出。

一个 `instance` 代表同一个来源空间及同一套授权范围。按稳定代号区分不同宝宝或不同读者范围，避免把几个人的同名资料混在一起。极空间旧相册原片使用 `zspace` 来源，和亲宝宝精选保持独立。`scan --source zspace` 只读普通目录，极空间自身的相册关系与互动需要另有结构化证据。

## 先做预检

以下示例在仓库根目录使用 `cargo build --workspace --locked --release` 构建的程序。`input` 是只读快照根，`notes` 是 UTF-8 JSON 文件或 CSV 目录，`work` 是独立私有输出目录，均放在源码目录外。Mac 预编译包可直接用其中的 `family-migrate`。同一份原始相对路径要与清单保持一致。

```sh
umask 077
bin="${CARGO_TARGET_DIR:-target}/release"
input=/path/to/readonly-media
notes=/path/to/structured-records.json
work=/path/to/private-reports
instance=family-one
mkdir -p "$work"
"$bin/family-migrate" scan --source qbb --instance "$instance" --input "$input" --out "$work/media-only.json"
"$bin/family-migrate" prepare --instance "$instance" --input "$input" --metadata "$notes" --out "$work/complete.json"
"$bin/family-migrate" check --input "$input" --manifest "$work/complete.json"
```

仅有媒体时只需执行 `scan` 和针对其输出的 `check`。扫描给出临时来源键，建议先等正式文件映射和评论清单齐备再执行导入。先导入临时键后又把相同文件改成另一来源键，会产生两个逻辑条目，不会自动替换。`prepare` 的[输入示例和字段表](../crates/family-qbb/README.md)是适配器支持的格式。源端若给出其他字段，要先完成映射与样本对账。`check` 在独立临时库里校验一个自包含快照，成功只表明已提供的资料可解析入库。

对有截图证据的补录，可以把已核准项写入新的清单副本。合并时目标记录或媒体必须存在，同 ID 不同正文会拒绝覆盖。这个步骤不会修改亲宝宝或原清单。

```sh
python3 tools/comment-review/comment_review.py export "$work/review.json" \
  --manifest "$work/complete.json" --instance "$instance" --output "$work/reviewed.json"
"$bin/family-migrate" check --input "$input" --manifest "$work/reviewed.json"
```

原始文字和复核稿仅在本地保存。保留来源证据，未知原始 ID 的补录需要维护独立稳定的本地代号并标明其来源。不要用昵称合并成员。不同成员导出同一条历史时，先按可核实的跨账号 ID 合并清单，再核对可见计数，不能把多个视角的总量相加。

## 导入、撤回与增量补齐

`root` 已经通过 `family-server --root "$root" init` 初始化，输入不能包含应用的 `state` 或 `media`。在第一次真实迁移前用隔离根验证。多来源清单按来源独立提交，某个来源报错不会回滚此前已完成的其他来源。

```sh
root=/path/to/family-space
manifest="$work/complete.json"
"$bin/family-migrate" --root "$root" import --input "$input" --manifest "$manifest"
"$bin/family-migrate" --root "$root" list
```

`import` 输出新增媒体、记录、评论、复制对象数和差异数量。重复运行同一份清单会验证并复用已写好的对象，相同来源键和相同内容不会重复发布。内容冲突停止该来源，不覆盖已入库资料。核对时只用 `list` 返回的内部集合 ID。

```sh
collection=实际集合ID
"$bin/family-migrate" --root "$root" audit --collection "$collection" --gaps "$work/gaps-01.json"
"$bin/family-migrate" --root "$root" export --collection "$collection" --out "$work/export-01"
"$bin/family-migrate" check --input "$work/export-01" --manifest "$work/export-01/manifest.json"
```

| 检查结果 | 解释 |
| --- | --- |
| `storage_ok` | SQLite 快速检查、外键及文件大小与 SHA-256 通过。只能证明落盘与已取得文件一致，无法证明源端提供的是原画 |
| `coverage` | 媒体、记录和已正确关联的历史评论各有 `expected` 与 `received`。`unknown` 表示缺少来源总数，`count_mismatch` 表示有差异。待匹配回复和新服务上的留言分别统计 |
| `checks_match` | 对账所用的最新成功输入覆盖库内全部历史行，三组总数相符，无待匹配、跳过及已知缺口，存储检查也通过。仍需核对导出来源确实覆盖所有账号、日期和权限范围 |
| `pending_comments` | 只在清单、导出包和本机数据库中存在。补齐父项和目标后重新生成完整清单，保持相同来源键、正文、时间和署名即可恢复关联 |
| `gaps` | 按代码、对象和来源键记录日期精度、未知作者、未取得附件、可能脱敏和未映射字段等。多个差异可能对应同一个对象，不应直接从总数中扣除 |

导入完成后默认隔离。只有审计和受众范围符合预期时才发布，普通成员还需单独 `grant`。如果保留了日期精度或来源总数未知等缺口，确认接受这些限制后才能附 `--accept-incomplete`。文件损坏或数据库完整性失败时即使附带该选项也不能发布。**发布按整个集合生效，不自动继承亲宝宝逐条可见名单。**

```sh
"$bin/family-migrate" --root "$root" publish --collection "$collection"
"$bin/family-migrate" --root "$root" unpublish --collection "$collection"
```

上述命令是两个相反的操作。`unpublish` 收回 HTTP 可见性和该集合的成员授权，保留媒体、导入历史和新留言。需要补齐旧月份回复时先隔离，再重跑包含旧内容的完整快照，重做审核后恢复授权。该版本不执行物理清库、旧平台删除或自动追随源端修改。最终切换时还需在所有日期范围重新核对晚到评论、编辑和撤权。无法核实的部分继续列作缺口。
