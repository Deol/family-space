# 从亲宝宝 Android 客户端逐页读取历史

这个工具让手机上已经登录的亲宝宝客户端访问目标家庭空间。首次从时间轴顶部下拉刷新，点开可识别的详情、展开更多回复、滚动评论，再返回时间轴继续向前访问。每次只操作一处。**不读取亲宝宝的数据库、缓存、密码、Cookie 或令牌。** 本机 `walk.sqlite` 是读取过程中产生的进度与观察记录。即使来源设备此前没有打开过老照片，采集范围仍由当前账号所能访问的时间轴决定。

已用 Android 11.17.1 安装包资源核对页面名称，并用合成界面树验证状态转换。实际家庭账号、真机控件树和平台返回范围尚未验证。工具校验系统默认网络已通过连接检查，无法从界面证明每次操作都触发了远端响应。应用可能复用已加载内容，部分版本可能不公开所需控件。遇到这种情况会保留缺口。

## 运行条件

使用有权读取的家庭账号，按[亲宝宝服务协议第 8.1 条](https://stlib.qbb6.com/cnt0/html/app/policy.html)确认自动化访问的许可范围。平台[PC 自动同步说明](https://stlib.qbb6.com/cnt0/html/app/notice/202606/20260618-1.html)只明确照片和视频。此工具使用 Android 正常界面，不直接调用未公开的业务接口。对外申请正式结构化导出可按[隐私政策](https://stlib.qbb6.com/cnt0/html/app/privacy/index.html)的访问、复制及转移渠道办理。

需要装有 Python 3.9 以上和 Android Platform Tools 的 Mac，以及已允许此 Mac 使用 USB 调试的 Android 手机。先在手机上完成登录，选定家庭，回到成长记录时间轴顶部。保持手机解锁、网络通畅，运行中避免触摸或切换应用。App 可能像日常浏览一样更新访问时间、未读或播放状态。遇到验证码、登录失效、权限变化、频率提示或页面变化时暂停，交由本人处理。

### Mac 运行包

双击「读取亲宝宝时间轴.command」启动。默认工作目录为 `~/Library/Application Support/FamilySpace/qbb-live-data/family-one/`。默认持续遍历，间隔至少 6 秒，每 60 个动作另外休息 60 秒。每次动作后等待页面更新，再次检查页面。动作次数包含点击、滑动和返回，实际网络请求由亲宝宝 App 决定。按 `Ctrl+C` 可停下。看到明确末尾时自动调用 `family-migrate history` 生成本地清单。双击入口不写真实 NAS，不发布内容。

### 从仓库运行

在仓库根目录运行 `cargo build --release --locked --workspace`。先用 `probe` 检查当前页是否可识别。它只输出页面类型、网络状态和可识别的数量，不显示姓名、正文、手机号或设备序列号。在详情页也可以单独运行 `probe` 以核对可见留言行数。

```sh
python3 tools/qbb-live/collect.py probe
```

以下是一个有限的试跑。`--space` 只用自定匿名代号，首次从顶部开始。多个设备连接时可指定 `--serial`。`--budget 0` 表示持续读取到明确末尾、遇到缺口需暂停或人工停止。指定 `--migrate` 后，在本轮动作额度用完或读到末尾时自动整理已访问记录。加 `--root` 可同时写入**已初始化的本机隔离库**。不要直接打开 NAS 网络共享里的 SQLite 文件。

```sh
work="$HOME/Library/Application Support/FamilySpace/qbb-live-data/family-one"
python3 tools/qbb-live/collect.py collect --space family-one --out "$work" \
  --budget 12 --interval 6 --migrate "${CARGO_TARGET_DIR:-target}/release/family-migrate"
```

重跑使用同一台设备、账号、空间、代号和工作目录。若上次停在详情里，先返回时间轴。程序识别上一次的时间轴窗口，或从相同的顶部顺序重新经过已完成项。详情中断时整条重新读取，原页面观察保留。已访问记录不会在同一轮自动重读。若有新记录改变排序、切换家庭、需要补扫早年记录上的新回复，请用一个全新的工作目录和代号重读。设备和标题摘要只能帮助发现切换，同名空间仍需本人确认。

## 如何验收

| 文件 | 用途 |
| --- | --- |
| `walk.sqlite` | 持久化已见卡片、尚未访问的预览、每屏已读取的内容与时间轴位置。仅保留在本地，按家庭数据保护 |
| `visible.jsonl` | 每条已进入详情的记录及界面可见留言。应用没有给出原始 ID 时，仅用带 `ui-` 的本地观察编号，不与其他导出自动合并 |
| `coverage.json` | 查看卡片数、已进详情数、留言行数和缺口。`visible_end` 只表示检测到当前视角的末尾。无进展不算到底，`remote_verified` 固定为 `false` |
| `history-*/manifest.json` | Rust 生成的待核对清单，保留界面来源、采集时刻及未证实的父回复和身份。原始留言时刻缺失时不会填入采集时间 |

未出现可识别的详情入口时记 `not_visited`。评论区显示数量与读取行数不同记 `comment_count_mismatch`。没有透露父评论 ID 的回复保留显示文字并记 `parent_not_identified`。重复文本不作为全局主键，滚动重叠仍可能造成歧义。相对时间、缺年份、没有时区、截断内容或文字中出现替代字符都要回原资料核实。界面无法提供的毫秒精度、唯一作者标识和媒体原件不会由工具补造。

脚本状态 0 表示到达明确末尾并且没有检测到界面缺口，2 表示暂停或有待核对项，1 表示本地读写等故障。`need_one_authorized_android_device` 表示没有唯一可用设备。`default_network_unverified` 表示无法确认 Android 默认网络在线。`timeline_stalled`、`timeline_anchor_lost`、`timeline_order_changed` 或 `layout_changed` 表示不能可靠前进。`detail_not_opened`、`unknown_layout` 和 `no_accessibility_tree` 等需真机检查，工具不会尝试盲点或越过验证。

`visible.jsonl` 可以稍后单独交给新版本的 `family-migrate history`，输入使用独立空目录，实例代号设为 `ui-` 加采集代号。保留原始报告，不能把用户可见内容等同于平台全部历史。若没有真实媒体 ID，不要把观察记录按日期直接附到 PC 同步文件上。最终核对须覆盖不同家庭成员、各月份、早年从未打开的记录、展开后的所有楼层和最近追加的回复。

## 复核开发版本

```sh
FAMILY_BIN="$PWD/target/release" python3 -m unittest discover -s tools/qbb-live -v
```

本地用例用合成界面树模拟网络、按钮、列表与翻页。其中一个用例调用真实 Rust CLI 两次并直接回读隔离 SQLite。模拟验证不能替代真机登录、滑动和界面字段核对。
