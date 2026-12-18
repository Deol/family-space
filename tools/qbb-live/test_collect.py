import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path
from xml.etree import ElementTree as ET

from collect import Walk, join_rows, prepare, validated_network
from screen import PACKAGE, PREFIX, Pause, Screen


def node(parent, name="", text="", tap=False, top=200, cls="android.widget.TextView"):
    return ET.SubElement(
        parent,
        "node",
        {
            "resource-id": PREFIX + name if name else "",
            "text": text,
            "class": cls,
            "package": PACKAGE,
            "clickable": str(tap).lower(),
            "bounds": f"[30,{top}][650,{top + 54}]",
        },
    )


def make(
    kind="timeline",
    cards=(),
    rows=(),
    end=False,
    more=False,
    title="小朋友",
    note="",
    when="2025年4月12日",
    extra="",
):
    root = ET.Element("hierarchy")
    app = node(root, "root")
    node(app, "title_bar_title", title)
    container = node(app, kind + "_list" if kind == "timeline" else "comment_list")
    container.set("bounds", "[0,100][720,1300]")
    if extra:
        node(app, "notice", extra)
    if kind == "timeline":
        for i, (desc, total) in enumerate(cards):
            card = node(container)
            node(card, "tv_month", "4")
            node(card, "tv_day", "12")
            content = node(card, "acti_content")
            node(content, "act_description", desc)
            node(content, "act_owner", "妈妈")
            node(content, "act_praise", "点赞", True, 350)
            node(content, "tv_say", "我也说一句", True, 370)
            if total is not None:
                more_node = node(content, "act_comment_zone")
                node(
                    more_node,
                    "",
                    f"全部评论({total})",
                    True,
                    410 + 300 * i,
                    PACKAGE + ".view.activity.ActivityCommentMoreItemView",
                )
    else:
        if note:
            head = node(container)
            node(head, "act_description", note)
            node(head, "act_time", when)
        for name, body, date in rows:
            row = node(container, "comment_zone")
            node(row, "tv_name", name)
            node(row, "tv_time", date)
            node(row, "tv_comment", body, True)
        if more:
            node(container, "more_reply_tv", "展开更多回复", True, 810)
    if end:
        node(container, "footer", "没有更多内容啦")
    return Screen(
        ET.tostring(root, encoding="utf-8"),
        "MainHomeTabActivity" if kind == "timeline" else "CommentActivity",
    )


class Device:
    identity = "unit"

    def __init__(self, first, steps):
        self.current = first
        self.steps = list(steps)
        self.sent = []

    def screen(self):
        return self.current

    def online(self):
        return True

    def act(self, action, args):
        expected, self.current = self.steps.pop(0)
        assert expected == action, (expected, action)
        self.sent.append((action, args))


class TestWalk(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.db = sqlite3.connect(self.root / "checkpoint")
        self.addCleanup(self.db.close)
        self.waits = []

    def walk(self, phone, budget=20):
        return Walk(phone, self.db, "lab", 6, budget, self.waits.append, refresh=False)

    def test_refresh_replaces_stale_top_before_enumerating(self):
        cached = make(cards=[("旧的", 0)])
        fresh = make(cards=[("新出现的", 1)], end=True)
        phone = Device(
            cached,
            [
                ("scroll", fresh),
                (
                    "tap",
                    make("detail", note="新出现的", rows=[("家人", "新留言", "刚刚")]),
                ),
                ("back", fresh),
            ],
        )
        walk = Walk(phone, self.db, "lab", 6, 10, self.waits.append)
        self.assertEqual(walk.run(), "visible_end")
        self.assertGreater(phone.sent[0][1][3], phone.sent[0][1][1])
        walk.export(self.root, "visible_end")
        self.assertNotIn("旧的", (self.root / "visible.jsonl").read_text())
        self.assertIn("新出现的", (self.root / "visible.jsonl").read_text())

    @unittest.skipUnless(
        os.environ.get("FAMILY_BIN"), "set FAMILY_BIN to the release directory"
    )
    def test_live_to_history_quarantine(self):
        bin_dir = Path(os.environ["FAMILY_BIN"])
        root = self.root / "store"
        subprocess.run([bin_dir / "family-server", "--root", root, "init"], check=True)
        start = make(cards=[("小花", 2)], end=True)
        body = "这朵花很好看 🌻👩🏽‍🚀"
        phone = Device(
            start,
            [
                (
                    "tap",
                    make(
                        "detail",
                        note="小花",
                        rows=[
                            ("妈妈", body, "2026-12-19 08:01"),
                            ("叔叔", "我也喜欢", "昨天"),
                        ],
                    ),
                ),
                ("back", start),
            ],
        )
        walk = self.walk(phone)
        walk.export(self.root, walk.run())
        for _ in range(2):
            out = self.root / prepare(
                self.root, "lab", bin_dir / "family-migrate", root
            )
            self.assertFalse(
                json.loads((out / "coverage.json").read_text())["remote_verified"]
            )
            self.assertTrue(json.loads((out / "audit.json").read_text())["storage_ok"])
        # The importer subprocess exited; this isolated DB is closed and checkpointed.
        self.assertFalse((root / "state/family.sqlite3-wal").exists())
        db = sqlite3.connect(
            (root / "state/family.sqlite3").as_uri() + "?mode=ro&immutable=1", uri=True
        )
        self.addCleanup(db.close)
        self.assertEqual(
            db.execute("select state from collections").fetchone()[0], "quarantined"
        )
        rows = db.execute(
            "select body,time_raw,created_at,metadata from comments order by external_id"
        ).fetchall()
        self.assertEqual(len(rows), 2)
        self.assertEqual(rows[0][:3], (body, "2026-12-19 08:01", None))
        self.assertEqual(rows[1][1:3], ("昨天", None))
        self.assertFalse(json.loads(rows[0][3])["visible_ui"]["reply_link_verified"])

    def test_fresh_timeline_pages_replies_and_display_precision(self):
        first = make(cards=[("游园", 3), ("小记", None)])
        a = ("妈妈", "🎈👨‍👩‍👧‍👦", "2025-04-12 08:21")
        b = ("外婆 回复 妈妈", "已经到底了", "昨天")
        c = ("家人", "💙", "3分钟前")
        second = make(cards=[("小记", None), ("第一天", 1)], end=True)
        device = Device(
            first,
            [
                ("tap", make("detail", note="游园", rows=[a], more=True)),
                ("tap", make("detail", note="游园", rows=[a, b])),
                ("scroll", make("detail", rows=[b, c], end=True)),
                ("back", first),
                ("scroll", second),
                ("tap", make("detail", note="第一天", rows=[a])),
                ("back", second),
            ],
        )
        walk = self.walk(device)
        report = walk.export(self.root, walk.run())
        self.assertEqual(report["reason"], "visible_end")
        self.assertEqual(
            report["observed"], {"cards": 3, "visited": 2, "visible_comments": 4}
        )
        self.assertFalse(report["remote_verified"])
        self.assertEqual(report["issues"]["not_visited"], 1)
        self.assertEqual(report["issues"]["parent_not_identified"], 1)
        self.assertEqual(self.waits.count(6), 7)
        rows = [
            json.loads(s)
            for s in (self.root / "visible.jsonl").read_text().splitlines()
        ]
        thread = rows[0]["records"][0]["commentList"]
        self.assertEqual([c["content"] for c in thread], [a[1], b[1], c[1]])
        self.assertEqual(thread[1]["time_raw"], "昨天")
        self.assertNotIn("parentId", thread[1])
        self.assertEqual(
            len({c["commentId"] for r in rows for c in r["records"][0]["commentList"]}),
            4,
        )
        self.assertNotIn("妈妈", (self.root / "coverage.json").read_text())

    def test_budget_and_resume_from_bookmark(self):
        start = make(cards=[("新", 0), ("中间", None)])
        final = make(cards=[("中间", None), ("旧", 0)], end=True)
        phone = Device(
            start,
            [("tap", make("detail", note="新")), ("back", start), ("scroll", final)],
        )
        with self.assertRaisesRegex(Pause, "action_budget"):
            self.walk(phone, 3).run()
        second = Device(final, [("tap", make("detail", note="旧")), ("back", final)])
        w = self.walk(second)
        self.assertEqual(w.run(), "visible_end")
        self.assertEqual(w.export(self.root, "visible_end")["observed"]["visited"], 2)
        self.assertFalse(second.steps)

    def test_interruption_inside_thread_keeps_observations_and_reopens(self):
        start = make(cards=[("春游", 2)], end=True)
        comments = [("家人", "🌻", "昨天"), ("另一个人", "🙂", "今天")]
        phone = Device(start, [("tap", make("detail", note="春游", rows=comments[:1]))])
        with self.assertRaisesRegex(Pause, "action_budget"):
            self.walk(phone, 1).run()
        self.assertEqual(
            self.db.execute("select count(*) from observations").fetchone()[0], 1
        )
        self.assertEqual(
            self.db.execute("select status from timeline").fetchone()[0], "queued"
        )
        phone = Device(
            start,
            [("tap", make("detail", note="春游", rows=comments)), ("back", start)],
        )
        self.assertEqual(self.walk(phone).run(), "visible_end")
        self.assertEqual(
            self.db.execute("select count(*) from observations").fetchone()[0], 2
        )

    def test_unchanged_screen_is_not_end_and_no_unrelated_taps(self):
        t = make(cards=[("不要点发布", None)])
        phone = Device(t, [("scroll", t)])
        with self.assertRaisesRegex(Pause, "timeline_stalled"):
            self.walk(phone).run()
        self.assertEqual([x[0] for x in phone.sent], ["scroll"])
        self.assertIn(12, self.waits)

    def test_space_switch_or_layout_change_before_tap(self):
        t = make(cards=[("记录", 1)])
        phone = Device(t, [])

        def switch(_):
            phone.current = make(cards=[("记录", 1)], title="另外一个家庭")

        with self.assertRaisesRegex(Pause, "space_changed"):
            Walk(phone, self.db, "lab", 6, 10, switch).run()
        self.assertFalse(phone.sent)
        with self.assertRaisesRegex(Pause, "different_device_or_space"):
            self.walk(phone).run()
        self.assertFalse(phone.sent)

    def test_limits_wrong_app_and_duplicate_cards(self):
        for label in [
            "访问过于频繁",
            "请重新登录",
            "网络异常",
            "你已不在宝宝的亲友团中",
            "安全验证",
        ]:
            with self.assertRaises(Pause):
                make(extra=label)
        with self.assertRaises(Pause):
            Screen(
                b'<hierarchy><node package="unrelated"/></hierarchy>',
                "MainHomeTabActivity",
            )
        t = make(cards=[("同一天", 1), ("同一天", 1)])
        with self.assertRaisesRegex(Pause, "ambiguous_record_anchor"):
            self.walk(Device(t, [])).run()

    def test_comment_overlap_preserves_legitimate_repetitions(self):
        self.assertEqual(
            join_rows(["A", "B"], ["B", "B", "C"]), (["A", "B", "B", "C"], True)
        )
        self.assertEqual(join_rows(["A"], ["B"]), (["A", "B"], False))

    def test_scrollable_detail_reads_beyond_a_top_level_counter(self):
        start = make(cards=[("一天", 1)], end=True)
        a = ("家人", "晴天", "昨天")
        detail = make("detail", note="一天", rows=[a])
        detail.container.set("scrollable", "true")
        last = make("detail", rows=[a, ("小姨", "回复 家人：好", "今天")], end=True)
        phone = Device(start, [("tap", detail), ("scroll", last), ("back", start)])
        walk = self.walk(phone, 0)
        walk.actions = 60
        result = walk.export(self.root, walk.run())
        self.assertIn(60, self.waits)
        self.assertEqual(result["observed"]["visible_comments"], 2)
        self.assertEqual(result["issues"]["comment_count_mismatch"], 1)

    def test_offline_cached_display_never_becomes_progress(self):
        phone = Device(make(cards=[("过期页面", 1)]), [])
        phone.online = lambda: False
        with self.assertRaisesRegex(Pause, "default_network_unverified"):
            self.walk(phone).run()
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM timeline").fetchone()[0], 0
        )
        self.assertFalse(phone.sent)
        info = b"Active default network: 12\nNetworkAgentInfo{network{11} INTERNET&VALIDATED}\nNetworkAgentInfo{network{12} INTERNET}"
        self.assertFalse(validated_network(info))
        self.assertTrue(
            validated_network(info.replace(b"12} INTERNET", b"12} INTERNET&VALIDATED"))
        )


if __name__ == "__main__":
    unittest.main()
