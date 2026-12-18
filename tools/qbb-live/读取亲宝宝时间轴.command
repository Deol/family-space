#!/bin/zsh
set -eu
umask 077
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
here=${0:A:h}
base="$HOME/Library/Application Support/FamilySpace/qbb-live-data"
space=${FAMILY_UI_SPACE:-family-one}
if [[ -z "$space" || "$space" == *[^a-zA-Z0-9_-]* ]]; then
  print '空间代号只能含英文字母、数字、下划线和短横线。'
  exit 1
fi
bin="$here/macOS-arm64/family-migrate"
if [[ ! -x "$bin" ]]; then
  bin="${CARGO_TARGET_DIR:-$here/../../target}/release/family-migrate"
fi
if [[ ! -x "$bin" ]]; then
  print '请先在仓库根目录完成 cargo build --release --locked，或者使用含有 Mac 程序的运行包。'
  exit 1
fi
print '请保持已登录的亲宝宝停在指定家庭时间轴。首次从顶部开始，续跑可从上次停下的时间轴开始。'
print '每次只操作一处，遇到登录或访问限制暂停。按 Ctrl+C 停止。'
print "本地目录为 $base/$space"
exec python3 "$here/collect.py" collect --space "$space" --out "$base/$space" \
  --interval 6 --budget 0 --migrate "$bin"
