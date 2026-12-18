# 离线评论补录助手

只处理使用者明确指定的、已授权本机 PNG/JPG/JPEG 截图。macOS 自带 Swift/Vision 做 OCR，Python 标准库做审核与转换。全程离线：不访问亲宝宝、手机、照片图库、NAS 或网络，不自动截屏，不安装依赖，不写 Git。

## 文件

- `OCR.swift`：生成待核对稿；保留图片 SHA-256、字节数、尺寸、OCR 顺序、归一化位置、置信度和原文。
- `comment_review.py`：`new` / `ocr` / `verify` / `export`。
- `examples/review.synthetic.json`：虚构审核稿；其中 pending 条目字段完整，也必须被跳过。
- `examples/comments.expected.json`：上述样例应得到的 2 条 comments。
- `tests/run.sh` 编译 Swift 并运行审核稿和清单合并测试。

## 实测命令

以下在 macOS 26.5.1、Swift 6.3.2、Python 3.9.6 实测；不需要生成或读取任何图像。

```sh
cd tools/comment-review
./tests/run.sh

tmpdir=$(mktemp -d)
python3 comment_review.py verify examples/review.synthetic.json
python3 comment_review.py export examples/review.synthetic.json \
  --output "$tmpdir/comments.json"
cmp "$tmpdir/comments.json" examples/comments.expected.json
```

虚构样例导出 2 条，跳过 1 条 pending。已用 NSH 原生体验窗口的截图跑过 Vision 及图片摘要核对，识别出的文本框仍需逐项判断。

实际使用时，先编译，再对明确授权的截图生成待核对稿：

```sh
mkdir -p .build
swiftc -O -framework Vision -framework ImageIO -framework CoreGraphics \
  OCR.swift -o .build/comment-review-ocr

python3 comment_review.py ocr \
  --image /使用者明确指定的已授权截图.png \
  --output /私有目录/待核对稿.json
# 可重复 --language；默认 zh-Hans、en-US
```

也可运行 `python3 comment_review.py new --output /私有目录/人手补录.json` 建立空白审核稿。输出文件必须是新路径，权限为 `0600`，任何命令都不会覆盖已有文件。

## 人工核准

只编辑审核稿，不改 `format` / `schema_version`。每条记录需要：

1. `origin`：`ocr` 或 `manual`。`evidence_applies` 表示本条是否确实来自顶部证据图；OCR 条目必须为 `true`，人手条目默认 `false`，不要把无关补录挂到该图上。
2. `comment`：补齐 `id`、`target_kind`、`target_id`、`author_id`，按需填 `author_name`、`parent_id`、`body`、`time_raw`、`updated_at`、`at_ms`、`attachment_id`、`metadata`。这些值不会自动生成；OCR 草稿的评论 ID 和时间均为空。
3. `confirmation` 六项全部显式改为 `true`：`target`、`author`、`parent`、`time`、`emoji`、`replies`。其中 emoji 包括“确认没有 emoji”，replies 包括“确认不是回复”。
4. `time_precision` 分别填写 `time_raw` 和 `updated_at` 的精度，且必须与原文一致：
   - 空值：`unknown`；不要用导入时间或午夜补值。
   - 日期：`day`；RFC 3339：`second` / `fraction`，保留原时区原文。
   - 无时区本地时间：`local`；其他无法识别原文：`unparsed`。
   - 10/13/16/19 位 Unix 数字串：`second` / `millisecond` / `microsecond` / `nanosecond`。
5. 条目 `status` 改为 `approved`。顶部 `review.status` 也须为 `approved`，且 `coverage_confirmed=true`。`pending` / `rejected` 永不导出。

`at_ms` 原样作为清单的可选整数，不被当作评论创建时间。`metadata` 会原样进入清单，只放必要且非敏感的字段；其中 `offline_review` 为保留键。父评论只认人工填写的精确 `parent_id`，且必须也在本次核准集合内、目标一致、无循环；不会按昵称、相同时间或先后顺序猜关系。跨批次父评论需先把父评论补入同一审核稿。

`review.may_miss` 必须保留并确认，明确截图外/折叠/未加载评论、OCR 漏误识、emoji/附件及关系不确定性。导出后它会写入每条评论的 `metadata.offline_review`。

## 导出

```sh
python3 comment_review.py export /私有目录/待核对稿.json \
  --output /私有目录/comments.json

# 可选：再次由使用者明确指定原图，校验大小和 SHA-256；默认不读 source_path
python3 comment_review.py export /私有目录/待核对稿.json \
  --image /使用者明确指定的已授权截图.png \
  --output /私有目录/comments.json
```

默认输出 `manifest.rs` 的 `comments` 数组，`metadata.offline_review` 保留证据摘要、OCR 位置、置信度、原文和最终正文的 UTF-8 字节、时间精度、确认项和可能缺失清单。证据摘要不含本机 `source_path`。

也可以把核准内容直接合并进 `family-migrate` 生成的完整清单副本。工具按亲宝宝实例和精确目标 ID 匹配，同键同内容可重复导出，有冲突则停止。原清单保持只读，补录不会把未知的评论总量改成已知。

```sh
python3 comment_review.py export /私有目录/已核对.json \
  --manifest /私有目录/原清单.json --instance family-one \
  --output /私有目录/补录后清单.json
```

## 边界与局限

- OCR 顺序按 Vision 归一化上边缘从上到下、再从左到右，不保证等于真实发言顺序；置信度也不等于正确性。一个文本框不等于一条评论，不自动合并；`review_id` 只用于审核稿定位，不会成为清单评论 `id`。
- 终端只显示数量、状态和路径，不显示识别正文。请把审核稿和原图按同等敏感级别保护；输出文件权限为 `0600`，但审核稿本身没有数字签名。
- 一份 OCR 草稿对应一张图。多图合并需人工维护条目和证据关系，工具不自动拼接。
- 导出不读取审核稿里记录的 `source_path`，便于离线迁移；只有命令行再次传入 `--image` 才读取该明确路径。
- 没有核准条目、核准条件不完整或父评论不在本次集合时失败关闭，不生成部分清单；指定 `--image` 时证据摘要不一致也失败关闭。
- 未测量真实亲宝宝截图的识别准确率。尤其要比对表情、时间、作者和回复对象。
