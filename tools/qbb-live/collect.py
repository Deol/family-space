"""Slow, serial traversal of the signed-in Android application's visible family timeline."""

import argparse
import collections
import fcntl
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from screen import PACKAGE, Pause, Screen, digest


def validated_network(output):
    # Android's default network must be validated. Never print SSIDs, addresses or network dumps.
    active = re.search(rb"Active default network:\s*(\d+)\b", output, re.IGNORECASE)
    if not active:
        return False
    for line in output.splitlines():
        if re.search(rb"\bnetwork\{" + active[1] + rb"\}", line) and re.search(
            rb"\bVALIDATED\b", line
        ):
            return True
    return False


class Android:
    def __init__(self, serial=None):
        self.prefix = ["adb"]
        phones = [
            line.split()[0]
            for line in self.cmd("devices").decode().splitlines()[1:]
            if line.split()[1:2] == ["device"]
        ]
        if serial:
            phones = [x for x in phones if x == serial]
        if len(phones) != 1:
            raise Pause("need_one_authorized_android_device")
        self.prefix += ["-s", phones[0]]
        self.identity = digest(phones[0])

    def cmd(self, *args):
        try:
            return subprocess.run(
                [*self.prefix, *map(str, args)],
                check=True,
                timeout=24,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
            ).stdout
        except (OSError, subprocess.SubprocessError) as exc:
            raise Pause("adb_unavailable_or_disconnected") from exc

    def foreground(self):
        focused = self.cmd("shell", "dumpsys", "window").decode(errors="replace")
        match = re.search(
            r"mCurrentFocus=Window\{[^\n]*?\scom\.dw\.btime/([\w.]+)\s*\}", focused
        )
        if not match:
            raise Pause("wrong_foreground")
        return match[1].removeprefix(PACKAGE).lstrip(".")

    def screen(self):
        activity = self.foreground()
        # No XML or screenshots are persisted on either endpoint by this transport.
        try:
            raw = self.cmd("exec-out", "uiautomator", "dump", "/dev/tty")
        except Pause:
            raw = b""
        if b"<hierarchy" not in raw:
            raw = self.cmd("shell", "-tt", "uiautomator", "dump", "/dev/tty")
        start = raw.find(b"<hierarchy")
        stop = raw.rfind(b"</hierarchy>")
        if start < 0 or stop < start:
            raise Pause("no_accessibility_tree")
        if self.foreground() != activity:
            raise Pause("foreground_changed")
        return Screen(raw[start : stop + len(b"</hierarchy>")], activity)

    def online(self):
        return validated_network(self.cmd("shell", "dumpsys", "connectivity"))

    def act(self, action, args):
        if action == "back":
            self.cmd("shell", "input", "keyevent", "KEYCODE_BACK")
        elif action == "tap":
            self.cmd("shell", "input", "tap", *args)
        elif action == "scroll":
            self.cmd("shell", "input", "swipe", *args, 500)
        else:
            raise Pause("unsupported_navigation")


def atomic(path, data):
    with tempfile.NamedTemporaryFile(
        mode="w", dir=path.parent, encoding="utf8", delete=False
    ) as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)


def join_rows(previous, page):
    """Stitch ordered overlapping windows. Do not treat repeated text as a global ID."""
    if not previous:
        return list(page), True
    if not page:
        return previous, False
    for n in range(min(len(previous), len(page)), 0, -1):
        if previous[-n:] == page[:n]:
            return previous + page[n:], True
    return previous + page, False


def action_rows(cards):
    return [c.anchor for c in cards]


class Walk:
    def __init__(self, phone, db, space, delay, budget, wait=time.sleep, refresh=True):
        self.phone = phone
        self.db = db
        self.space = space
        self.delay = delay
        self.budget = budget
        self.wait = wait
        self.actions = 0
        self.title = None
        self.refresh = refresh
        self.db.executescript("""
            PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS binding(single INTEGER PRIMARY KEY CHECK(single=1), identity TEXT);
            CREATE TABLE IF NOT EXISTS timeline(seq INTEGER PRIMARY KEY,anchor TEXT NOT NULL,
                fields TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'queued', result TEXT);
            CREATE TABLE IF NOT EXISTS observations(seq INTEGER, page INTEGER, payload TEXT NOT NULL,
                PRIMARY KEY(seq,page));
            CREATE TABLE IF NOT EXISTS issues(code TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS bookmark(single INTEGER PRIMARY KEY CHECK(single=1),
                first_seq INTEGER NOT NULL, window_hash TEXT NOT NULL);
        """)

    def read(self):
        for attempt in range(3):
            if not self.phone.online():
                raise Pause("default_network_unverified")
            screen = self.phone.screen()
            if (
                screen.kind == "timeline"
                and self.title
                and digest(screen.title) != self.title
            ):
                raise Pause("space_changed")
            if not screen.loading:
                return screen
            self.wait(self.delay * (2**attempt))
        raise Pause("loading_timeout")

    def move(self, current, action, args=()):
        if self.budget and self.actions >= self.budget:
            raise Pause("action_budget")
        if self.actions and self.actions % 60 == 0:
            self.wait(60)
        self.wait(self.delay)
        confirmed = self.read()
        if (
            current.signature() != confirmed.signature()
            or current.viewport != confirmed.viewport
        ):
            raise Pause("layout_changed")
        self.phone.act(action, args)
        self.actions += 1
        self.wait(2.0)
        return self.read()

    def observe(self, seq, page, view):
        data = {
            "observed_at": int(time.time()),
            "display_time": view.when,
            "text": view.description,
            "comments": view.comments,
            "end": view.end,
            "count": view.count,
            "issues": sorted(view.gaps),
        }
        with self.db:
            self.db.execute(
                "INSERT INTO observations VALUES(?,?,?)",
                (seq, page, json.dumps(data, ensure_ascii=False)),
            )

    def detail(self, timeline, card, seq):
        seen = set()
        gaps = set()
        rows = []
        stamp = description = ""
        expected = card.count
        view = self.move(timeline, "tap", card.tap)
        if view.kind != "detail":
            raise Pause("detail_not_opened")
        page = self.db.execute(
            "SELECT coalesce(max(page),0) FROM observations WHERE seq=?", (seq,)
        ).fetchone()[0]
        while True:
            if view.kind != "detail":
                raise Pause("detail_changed")
            if (
                view.description
                and card.fields["text"]
                and not view.description.startswith(card.fields["text"].rstrip(".…"))
            ):
                raise Pause("record_changed")
            page += 1
            self.observe(seq, page, view)
            gaps.update(view.gaps)
            stamp = stamp or view.when
            description = description or view.description
            if view.count is not None:
                if expected is not None and view.count != expected:
                    gaps.add("display_count_changed")
                expected = view.count
            signature = view.signature()
            if signature in seen:
                self.wait(self.delay)
                retry = self.read()
                if retry.signature() != signature:
                    view = retry
                    continue
                gaps.add("detail_stalled")
                break
            seen.add(signature)
            if view.more:
                # Expanding a thread can replace the whole visible window. Retain both observations.
                view = self.move(view, "tap", view.more[0])
                continue
            if view.comments:
                rows, overlap = join_rows(rows, view.comments)
                if not overlap:
                    gaps.add("uncertain_page_boundary")
            # Some clients count only the top-level messages. A scrollable view may
            # still have hidden replies below the last counted row.
            if view.end or (
                view.container.get("scrollable") != "true"
                and expected is not None
                and len(rows) >= expected
            ):
                break
            view = self.move(view, "scroll", view.swipe())
        if expected is None:
            gaps.add("unknown_comment_count")
        elif expected != len(rows):
            gaps.add("comment_count_mismatch")
        if any(n > 1 for n in collections.Counter(map(digest, rows)).values()):
            gaps.add("identical_visible_rows")
        if not stamp:
            gaps.add("record_time_missing")
        if not rows and card.previews:
            gaps.add("preview_not_resolved")
        if rows and not description and not stamp:
            gaps.add("detail_header_not_visible")
        result = {
            "description": description,
            "when": stamp,
            "comments": rows,
            "expected": expected,
            "issues": sorted(gaps),
            "observed_at": int(time.time()),
        }
        with self.db:
            self.db.execute(
                "UPDATE timeline SET status='visited', result=? WHERE seq=?",
                (json.dumps(result, ensure_ascii=False), seq),
            )
        back = self.move(view, "back")
        if back.kind != "timeline" or action_rows(back.cards) != action_rows(
            timeline.cards
        ):
            raise Pause("return_anchor_changed")
        return back

    def run(self):
        view = self.read()
        if view.kind != "timeline" or not view.cards:
            raise Pause("start_at_timeline_top")
        self.title = digest(view.title)
        identity = digest([self.space, self.phone.identity, self.title])
        with self.db:
            self.db.execute("INSERT OR IGNORE INTO binding VALUES(1,?)", (identity,))
            if (
                self.db.execute("SELECT identity FROM binding").fetchone()[0]
                != identity
            ):
                raise Pause("different_device_or_space")
        if (
            self.refresh
            and not self.db.execute("SELECT 1 FROM timeline LIMIT 1").fetchone()
        ):
            # Trigger the app's own pull-to-refresh while at the top, never clear app storage.
            x, high, _, low = view.swipe()
            view = self.move(view, "scroll", (x, low, x, high))
            if view.kind != "timeline" or not view.cards:
                raise Pause("refresh_not_ready")
        start = 0
        bookmark = self.db.execute(
            "SELECT first_seq,window_hash FROM bookmark"
        ).fetchone()
        if bookmark and bookmark[1] == digest(action_rows(view.cards)):
            start = bookmark[0]
        seen = set()
        while True:
            if view.kind != "timeline" or not view.cards:
                raise Pause("timeline_missing")
            anchors = action_rows(view.cards)
            if len(set(anchors)) != len(anchors):
                raise Pause("ambiguous_record_anchor")
            if tuple(anchors) in seen:
                raise Pause("timeline_stalled")
            seen.add(tuple(anchors))
            with self.db:
                self.db.execute(
                    "INSERT OR REPLACE INTO bookmark VALUES(1,?,?)",
                    (start, digest(anchors)),
                )
                for code in view.gaps:
                    self.db.execute("INSERT OR IGNORE INTO issues VALUES(?)", (code,))
                for index, card in enumerate(view.cards):
                    seq = start + index
                    old = self.db.execute(
                        "SELECT anchor FROM timeline WHERE seq=?", (seq,)
                    ).fetchone()
                    if old and old[0] != card.anchor:
                        raise Pause("timeline_order_changed")
                    fields = dict(
                        card.fields, previews=card.previews, expected=card.count
                    )
                    self.db.execute(
                        "INSERT OR IGNORE INTO timeline(seq,anchor,fields) VALUES(?,?,?)",
                        (seq, card.anchor, json.dumps(fields, ensure_ascii=False)),
                    )
            for index in range(len(anchors)):
                seq = start + index
                card = view.cards[index]
                status = self.db.execute(
                    "SELECT status FROM timeline WHERE seq=?", (seq,)
                ).fetchone()[0]
                if status != "visited" and card.tap:
                    view = self.detail(view, card, seq)
            if view.end:
                if self.db.execute("SELECT COUNT(*) FROM timeline").fetchone()[
                    0
                ] != start + len(anchors):
                    raise Pause("timeline_order_changed")
                return "visible_end"
            nxt = self.move(view, "scroll", view.swipe())
            if nxt.kind != "timeline":
                raise Pause("timeline_changed")
            new = action_rows(nxt.cards)
            if anchors == new and not nxt.end:
                for retry in range(2):
                    self.wait(self.delay * (2**retry))
                    nxt = self.read()
                    if nxt.kind != "timeline":
                        raise Pause("timeline_changed")
                    new = action_rows(nxt.cards)
                    if new != anchors or nxt.end:
                        break
            if anchors == new:
                if not nxt.end:
                    raise Pause("timeline_stalled")
                seen.discard(tuple(anchors))
            _, ok = join_rows(anchors, new)
            if not ok:
                raise Pause("timeline_anchor_lost")
            start += anchors.index(new[0])
            view = nxt

    def export(self, folder, reason):
        counts = collections.Counter()
        gaps = collections.Counter(
            r[0] for r in self.db.execute("SELECT code FROM issues")
        )
        lines = []
        for seq, anchor, fields, status, result in self.db.execute(
            "SELECT seq,anchor,fields,status,result FROM timeline ORDER BY seq"
        ):
            counts["cards"] += 1
            if status != "visited":
                gaps["not_visited"] += 1
                continue
            card = json.loads(fields)
            detail = json.loads(result)
            counts["visited"] += 1
            gaps.update(detail["issues"])
            key = f"ui-{seq}-{anchor[:20]}"
            comments = []
            for index, c in enumerate(detail["comments"]):
                # IDs are local occurrences. No reply edges or login identities are inferred.
                comments.append(
                    {
                        "commentId": f"{key}-row-{index}",
                        "author_name": c["author"] or None,
                        "content": c["body"],
                        "time_raw": c["time"] or None,
                    }
                )
            counts["visible_comments"] += len(comments)
            record = {
                "actid": key,
                "des": detail["description"] or card["text"],
                "author_name": card["author"] or None,
                "date": detail["when"] or card["date"] or None,
                "commentList": comments,
                "commentCount": detail["expected"],
            }
            lines.append(
                json.dumps(
                    {
                        "bid": "ui-" + self.space,
                        "origin": "android_visible_ui",
                        "observed_at": detail["observed_at"],
                        "issues": detail["issues"],
                        "records": [record],
                    },
                    ensure_ascii=False,
                )
            )
        report = {
            "reason": reason,
            "actions": self.actions,
            "remote_verified": False,
            "origin": "visible_ui",
            "scope": "unknown",
            "issues": dict(gaps),
            "observed": dict(counts),
        }
        atomic(folder / "visible.jsonl", "".join(line + "\n" for line in lines))
        atomic(folder / "coverage.json", json.dumps(report, indent=2) + "\n")
        return report


def prepare(folder, space, program, root=None):
    # UI-only observations never claim file ownership or reuse a provider's record identifiers.
    if not (folder / "visible.jsonl").stat().st_size:
        raise Pause("no_visited_records")
    empty = folder / "empty-media"
    empty.mkdir(mode=0o700, exist_ok=True)
    if empty.is_symlink() or any(empty.iterdir()):
        raise Pause("unsafe_media_directory")
    result = folder / ("history-" + str(time.time_ns()))
    cmd = [
        str(program.resolve()),
        "history",
        "--instance",
        "ui-" + space,
        "--input",
        str(empty),
        "--evidence",
        str(folder / "visible.jsonl"),
        "--out",
        str(result),
    ]
    if root:
        cmd.extend(["--root", str(root), "--apply"])
    run = subprocess.run(cmd, capture_output=True, check=False)
    if run.returncode:
        raise Pause("history_check_failed")
    return result.name


def main():
    parser = argparse.ArgumentParser(
        description="读取已登录的 Android 家庭时间轴。默认只检查当前页。"
    )
    parser.add_argument("command", choices=["probe", "collect"])
    parser.add_argument("--serial")
    parser.add_argument("--space", help="匿名空间代号，不填姓名")
    parser.add_argument("--out", type=Path, help="私有工作目录，可重复使用以续跑")
    parser.add_argument("--interval", type=int, default=6)
    parser.add_argument(
        "--budget",
        type=int,
        default=60,
        help="默认 60 个动作。0 表示持续遍历并每 60 个动作休息一分钟",
    )
    parser.add_argument(
        "--migrate", type=Path, help="可见末尾或本轮预算用完后，自动处理已访问的记录"
    )
    parser.add_argument(
        "--root", type=Path, help="配合 --migrate 写入已初始化的本机隔离库"
    )
    args = parser.parse_args()
    if not 4 <= args.interval <= 3600 or not 0 <= args.budget <= 5000:
        parser.error("间隔为 4 至 3600 秒，每轮最多 5000 个界面动作或 0 持续遍历")
    if args.root and not args.migrate:
        parser.error("--root 需要 --migrate")
    if args.migrate and (
        not args.migrate.is_file() or not os.access(args.migrate, os.X_OK)
    ):
        parser.error("请指定可执行的 family-migrate 文件")
    os.umask(0o077)
    phone = Android(args.serial)
    if args.command == "probe":
        s = phone.screen()
        print(
            json.dumps(
                {
                    "screen": s.kind,
                    "network_validated": phone.online(),
                    "cards": len(s.cards),
                    "detail_controls": sum(bool(c.tap) for c in s.cards),
                    "rows": len(s.comments),
                    "expand_controls": len(s.more),
                    "has_title": bool(s.title),
                    "end": s.end,
                }
            )
        )
        return 0
    if (
        not args.space
        or not re.fullmatch(r"[a-zA-Z0-9_-]{1,48}", args.space)
        or not args.out
    ):
        parser.error("需要 --space 匿名代号和 --out 私有工作目录")
    folder = args.out
    if folder.is_symlink():
        raise Pause("unsafe_work_directory")
    folder.mkdir(parents=True, exist_ok=True, mode=0o700)
    if (
        folder.stat().st_mode & 0o077
        or folder.stat().st_uid != os.getuid()
        or (folder / "walk.sqlite").is_symlink()
    ):
        raise Pause("unsafe_work_directory")
    if (
        (folder / ".lock").is_symlink()
        or (folder / "walk.sqlite").exists()
        and not (folder / "walk.sqlite").is_file()
    ):
        raise Pause("unsafe_work_directory")
    with (folder / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        db = sqlite3.connect(folder / "walk.sqlite")
        try:
            walk = Walk(phone, db, args.space, args.interval, args.budget)
            try:
                reason = walk.run()
            except Pause as exc:
                reason = str(exc)
            except KeyboardInterrupt:
                reason = "interrupted"
            if reason == "different_device_or_space":
                raise Pause(reason)
            report = walk.export(folder, reason)
            if (
                reason in ("visible_end", "action_budget")
                and args.migrate
                and report["observed"].get("visited")
            ):
                report["history_directory"] = prepare(
                    folder, args.space, args.migrate, args.root
                )
            print(json.dumps(report))
            return (
                0
                if reason == "visible_end"
                and report["observed"].get("visited")
                and not report["issues"]
                else 2
            )
        finally:
            db.close()


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Pause as exc:
        print(
            json.dumps({"reason": str(exc), "remote_verified": False}), file=sys.stderr
        )
        sys.exit(2)
    except (OSError, sqlite3.Error, ValueError):
        print("读取或保存失败，检查设备和工作目录。", file=sys.stderr)
        sys.exit(1)
