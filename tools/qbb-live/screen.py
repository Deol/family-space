"""Parse the foreground UI only. All actions are chosen from known read-only controls."""

import hashlib
import json
import re
import xml.etree.ElementTree as ET
from dataclasses import dataclass

PACKAGE = "com.dw.btime"
PREFIX = PACKAGE + ":id/"
TIMELINE = {
    "MainHomeTabActivity",
    "MainTabEntryActivity",
    "viewer.MainViewerTabActivity",
    "fragment.container.ActiListContainerActivity",
}
DETAIL = {"CommentActivity"}
END = {"没有更多内容啦", "没有更多内容", "已经到底了", "已显示全部记录"}
MORE = re.compile(
    r"(?:查看)?(?:全部评论|所有评论|更多评论|共\s*\d+\s*条评论|\d+\s*条评论)(?:\s*[（(]?\s*\d+\s*[）)]?)?"
)
REPLIES = re.compile(
    r"(?:展开更多回复|展开全部回复|共\s*\d+\s*条回复|查看全部\s*\d+\s*条回复)"
)
BLOCKED = re.compile(
    r"登录已失效|请重新登录|请先登录|访问过于频繁|操作频繁|请求过于频繁|安全验证|验证码登录|滑动验证|无权访问|没有权限|不在.*亲友团|宝宝不存在|账号异常|网络异常|网络连接失败|加载失败|稍后再试|请完成验证|请求失败"
)
RELATIVE = re.compile(r"刚刚|昨天|今天|前天|\d+\s*(?:分钟|天|小时|秒)前")


class Pause(Exception):
    """A reason code, never page contents."""


def digest(value):
    data = json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    return hashlib.sha256(data.encode()).hexdigest()


def rid(n):
    return n.get("resource-id", "").removeprefix(PREFIX)


def text(n):
    return n.get("text") or n.get("content-desc") or ""


def nodes(root, *names):
    return [n for n in root.iter("node") if rid(n) in names]


def value(root, *names):
    return next((text(n) for n in nodes(root, *names) if text(n)), "")


def bounds(n):
    m = re.fullmatch(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", n.get("bounds", ""))
    if not m:
        raise Pause("invalid_bounds")
    x, y, right, bottom = map(int, m.groups())
    if right <= x or bottom <= y:
        raise Pause("empty_bounds")
    return x, y, right, bottom


def center(n, viewport):
    x, y, r, b = bounds(n)
    left, top, right, bottom = viewport
    point = (x + r) // 2, (y + b) // 2
    if not (left < point[0] < right and top < point[1] < bottom):
        return None
    return point


def clickable(n):
    return (
        n.get("clickable") == "true"
        and n.get("enabled") != "false"
        and n.get("package") == PACKAGE
    )


def number(label):
    match = re.search(r"\d+", label)
    return int(match[0]) if match else None


def clock_label(row):
    parts = [value(row, k) for k in ("tv_year", "tv_month", "tv_day")]
    units = ["年", "月", "日"]
    return "".join(
        s if not s.isdigit() else s + unit for s, unit in zip(parts, units) if s
    )


@dataclass
class Card:
    fields: dict
    tap: tuple
    count: int
    previews: list

    @property
    def anchor(self):
        # A navigation bookmark only, never a provider ID.
        return digest(self.fields)


class Screen:
    def __init__(self, xml, activity):
        if activity not in TIMELINE | DETAIL:
            raise Pause("unexpected_activity")
        if len(xml) > 8 * 1024 * 1024 or b"<!" in xml:
            raise Pause("invalid_ui_tree")
        try:
            root = ET.fromstring(xml)
        except ET.ParseError as exc:
            raise Pause("invalid_ui_tree") from exc
        if (
            root.tag != "hierarchy"
            or len(root) != 1
            or root[0].get("package") != PACKAGE
        ):
            raise Pause("wrong_foreground")
        self.root = root
        for n in root.iter("node"):
            if (
                n.get("package") not in ("", None, PACKAGE)
                or n.get("password") == "true"
            ):
                raise Pause("foreign_window")
            if (
                n.get("class", "").endswith(("EditText", "WebView"))
                and n.get("focused") == "true"
            ):
                raise Pause("input_or_webview")
            if BLOCKED.search(text(n)) or n.get("resource-id", "").startswith(
                "android:id/button"
            ):
                raise Pause("auth_limit_error_or_dialog")
        self.kind = "timeline" if activity in TIMELINE else "detail"
        lists = nodes(
            root, "timeline_list" if self.kind == "timeline" else "comment_list"
        )
        if len(lists) != 1:
            raise Pause("unknown_layout")
        self.container = lists[0]
        self.viewport = bounds(self.container)
        self.title = value(root, "title_bar_title", "tv_baby_name")
        if self.kind == "timeline" and not self.title.strip():
            raise Pause("missing_space_title")
        self.end = False
        self.more = []
        self.cards = []
        self.comments = []
        self.gaps = set()
        self.when = value(self.container, "act_time") if self.kind == "detail" else ""
        self.description = (
            value(self.container, "act_description") if self.kind == "detail" else ""
        )
        self.count = None
        self.loading = bool(nodes(root, "progress"))
        self.scan()

    def scan(self):
        for row in self.container.findall("node"):
            # Keep user text out of navigation decisions, including a comment saying “已经到底了”.
            card = nodes(
                row, "acti_content", "timeline_content", "act_owner", "act_comment_zone"
            )
            zones = nodes(row, "comment_zone")
            if (
                not card
                and not zones
                and not nodes(row, "tv_comment", "act_description", "act_time")
            ):
                for n in row.iter("node"):
                    if text(n).strip() in END and not clickable(n):
                        self.end = True
                    if self.kind == "detail" and MORE.fullmatch(text(n).strip()):
                        self.count = number(text(n))
            if self.kind == "timeline":
                if card:
                    self.timeline_row(row)
                elif nodes(row, "act_description", "photo_zone", "act_audio_zone"):
                    self.gaps.add("unrecognized_card")
            else:
                for zone in zones:
                    self.comment_row(zone)
                if not zones and nodes(row, "tv_comment", "detail_comment_time_tv"):
                    self.gaps.add("unrecognized_comment")
                for n in row.iter("node"):
                    if (
                        rid(n) == "more_reply_tv"
                        or n.get("class", "").endswith("ActivityCommentMoreItemView")
                    ) and REPLIES.fullmatch(text(n).strip()):
                        point = center(n, self.viewport) if clickable(n) else None
                        if point:
                            self.more.append(point)
                        else:
                            self.gaps.add("cannot_expand_reply")

    def timeline_row(self, row):
        if len(nodes(row, "acti_content")) > 1:
            raise Pause("ambiguous_timeline_group")
        fields = {
            "date": clock_label(row),
            "author": value(row, "act_owner"),
            "text": value(row, "act_description"),
            "label": value(row, "tv_info"),
            "media": [
                rid(n)
                for n in nodes(row, "photo_zone", "act_audio_zone", "video_play_view")
            ],
        }
        zone = nodes(row, "act_comment_zone")
        previews = []
        controls = []
        for group in zone:
            for child in group.iter("node"):
                label = text(child)
                if not label:
                    continue
                if MORE.fullmatch(label.strip()) and (
                    child.get("class", "").endswith("ActivityCommentMoreItemView")
                    or rid(child)
                    in ("more_comment_tv", "act_comment_more", "tv_all_comment")
                    or (
                        not rid(child)
                        and child.get("class") == "android.widget.TextView"
                    )
                ):
                    controls.append(child)
                else:
                    previews.append(label)
        count = number(text(controls[0])) if controls else None
        point = None
        # Never tap comment text, photos, an editor, a like or a generic container.
        for n in controls + nodes(row, "act_description"):
            if clickable(n):
                point = center(n, self.viewport)
                if point:
                    break
        self.cards.append(Card(fields, point, count, previews))

    def comment_row(self, zone):
        body = value(zone, "tv_comment")
        if not body or len(nodes(zone, "tv_comment")) != 1:
            self.gaps.add("missing_or_ambiguous_body")
            return
        author = value(zone, "tv_name")
        when = value(zone, "tv_time")
        if not author:
            self.gaps.add("author_missing")
        if not when or RELATIVE.search(when):
            self.gaps.add("partial_time")
        if (
            "回复" in author
            or body.lstrip().startswith("回复")
            or nodes(zone, "reply_to", "reply_name")
        ):
            self.gaps.add("parent_not_identified")
        if "\ufffd" in body + author or body.endswith(("…", "...")):
            self.gaps.add("possible_truncation")
        self.comments.append({"author": author, "body": body, "time": when})

    def signature(self):
        return digest(
            [
                self.kind,
                self.container.get("scrollable"),
                self.title,
                self.when,
                self.description,
                self.end,
                self.count,
                [(a.anchor, a.count, a.previews, a.tap) for a in self.cards],
                self.comments,
                self.more,
            ]
        )

    def swipe(self):
        left, top, right, bottom = self.viewport
        if right - left < 100 or bottom - top < 180:
            raise Pause("unsafe_scroll_area")
        return (
            (left + right) // 2,
            top + int((bottom - top) * 0.73),
            (left + right) // 2,
            top + int((bottom - top) * 0.37),
        )
