#!/usr/bin/env python3
"""离线评论补录审核稿工具。只使用 Python 标准库，不访问网络。"""

import argparse
import base64
import binascii
import copy
import hashlib
import json
import math
import os
import stat
import subprocess
import sys
from datetime import datetime, timedelta

FORMAT = "family-space.comment-review"
SCHEMA_VERSION = 1
MAX_REVIEW_BYTES = 64 * 1024 * 1024
MAX_IMAGE_BYTES = 100 * 1024 * 1024
STATUSES = {"pending", "approved", "rejected"}
PRECISIONS = {
    "unknown",
    "day",
    "second",
    "fraction",
    "local",
    "millisecond",
    "microsecond",
    "nanosecond",
    "unparsed",
}
CONFIRMATION_KEYS = ("target", "author", "parent", "time", "emoji", "replies")
COMMENT_KEYS = {
    "id",
    "target_kind",
    "target_id",
    "author_id",
    "author_name",
    "parent_id",
    "body",
    "time_raw",
    "updated_at",
    "at_ms",
    "attachment_id",
    "metadata",
}
TOP_KEYS = {"format", "schema_version", "generator", "evidence", "review", "entries"}
ENTRY_KEYS = {
    "review_id",
    "status",
    "origin",
    "evidence_applies",
    "ocr",
    "comment",
    "confirmation",
    "time_precision",
    "note",
}
EVIDENCE_KEYS = {
    "file_name",
    "source_path",
    "bytes",
    "sha256",
    "pixel_width",
    "pixel_height",
    "image_orientation",
    "media_type",
    "ocr",
}
OCR_KEYS = {
    "engine",
    "revision",
    "recognition_level",
    "languages",
    "language_correction",
    "reading_order",
    "bounding_box",
}
BOX_KEYS = {"x", "y", "width", "height", "unit", "origin"}
TIME_PRECISION_KEYS = {"time_raw", "updated_at"}


class ReviewError(Exception):
    pass


def error(message):
    raise ReviewError(message)


def require_object(value, where):
    if type(value) is not dict:
        error(f"{where} 必须是对象")


def require_keys(obj, required, allowed, where):
    missing = required - set(obj)
    unknown = set(obj) - allowed
    if missing:
        error(f"{where} 缺少必需字段")
    if unknown:
        error(f"{where} 含未知字段")


def require_string(value, where, nonempty=False):
    if not isinstance(value, str):
        error(f"{where} 必须是字符串")
    try:
        value.encode("utf-8")
    except UnicodeEncodeError:
        error(f"{where} 含非法 UTF-8 字符")
    if nonempty and (not value.strip() or any(ord(ch) < 32 for ch in value)):
        error(f"{where} 不能为空白或包含控制字符")
    return value


def require_bool(value, where):
    if type(value) is not bool:
        error(f"{where} 必须是布尔值")
    return value


def require_int(value, where, minimum=None, maximum=None):
    if type(value) is not int:
        error(f"{where} 必须是整数")
    if minimum is not None and value < minimum:
        error(f"{where} 超出范围")
    if maximum is not None and value > maximum:
        error(f"{where} 超出范围")
    return value


def require_number(value, where, minimum=None, maximum=None):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        error(f"{where} 必须是数字")
    try:
        number = float(value)
    except OverflowError:
        error(f"{where} 超出范围")
    if not math.isfinite(number):
        error(f"{where} 必须是有限数字")
    if minimum is not None and number < minimum:
        error(f"{where} 超出范围")
    if maximum is not None and number > maximum:
        error(f"{where} 超出范围")
    return number


def normalize_json_surrogate_pairs(value):
    """按 JSON 语义合并转义代理对；不接受孤立代理项，不做 Unicode 归一化。"""
    if isinstance(value, str):
        if any(0xD800 <= ord(ch) <= 0xDFFF for ch in value):
            try:
                return value.encode("utf-16", "surrogatepass").decode("utf-16")
            except UnicodeError:
                error("JSON 含孤立 surrogate，无法按 UTF-8 保真保存")
        return value
    if isinstance(value, list):
        return [normalize_json_surrogate_pairs(item) for item in value]
    if isinstance(value, dict):
        result = {}
        for key, item in value.items():
            normalized_key = normalize_json_surrogate_pairs(key)
            if normalized_key in result:
                error("JSON 含重复键")
            result[normalized_key] = normalize_json_surrogate_pairs(item)
        return result
    if isinstance(value, float) and not math.isfinite(value):
        error("JSON 含非有限数字")
    return value


def no_duplicate_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            error("JSON 含重复键")
        result[key] = value
    return result


def reject_json_constant(_value):
    error("JSON 不允许 NaN 或 Infinity")


def read_explicit_bytes(path, maximum, what):
    if not isinstance(path, str) or not path or any(ord(ch) < 32 for ch in path):
        error(f"{what}路径无效")
    flags = os.O_RDONLY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(path, flags)
    except OSError:
        raise ReviewError(f"无法打开{what}；如为符号链接，请改用真实普通文件路径")
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            error(f"{what}必须是普通文件")
        if info.st_size <= 0 or info.st_size > maximum:
            error(f"{what}为空或超过大小上限")
        chunks = []
        remaining = info.st_size
        while remaining:
            chunk = os.read(fd, min(1024 * 1024, remaining))
            if not chunk:
                error(f"读取{what}失败")
            chunks.append(chunk)
            remaining -= len(chunk)
        return b"".join(chunks)
    finally:
        os.close(fd)


def load_review(path):
    raw = read_explicit_bytes(path, MAX_REVIEW_BYTES, "审核稿")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        error("审核稿不是合法 UTF-8")
    try:
        value = json.loads(
            text,
            object_pairs_hook=no_duplicate_object,
            parse_constant=reject_json_constant,
        )
        return normalize_json_surrogate_pairs(value)
    except json.JSONDecodeError as exc:
        error(f"审核稿 JSON 语法错误（行 {exc.lineno}，列 {exc.colno}）")
    except RecursionError:
        error("审核稿 JSON 嵌套过深")


def write_new_json(path, value):
    if not isinstance(path, str) or not path or any(ord(ch) < 32 for ch in path):
        error("输出路径无效")
    parent = os.path.dirname(os.path.abspath(path))
    try:
        parent_info = os.lstat(parent)
    except OSError:
        error("输出目录不存在")
    if not stat.S_ISDIR(parent_info.st_mode):
        error("输出目录不是普通目录")
    try:
        data = (json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n").encode("utf-8")
    except (UnicodeError, ValueError, TypeError, RecursionError):
        error("输出含无法按 UTF-8 保真的字符或嵌套过深")

    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(path, flags, 0o600)
    except FileExistsError:
        error("输出文件已存在，拒绝覆盖")
    except OSError:
        error("无法创建输出文件")
    try:
        os.fchmod(fd, 0o600)
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                error("写入输出文件失败")
            view = view[written:]
        os.fsync(fd)
    except OSError:
        error("写入输出文件失败")
    finally:
        os.close(fd)


def default_may_miss():
    return [
        "截图边界外、折叠、未加载或未显示的评论与回复",
        "OCR 漏识或误识的文字、emoji、贴图、图片附件及非文字内容",
        "目标、作者、父评论、时间精度和回复关系均须人工确认",
    ]


def blank_comment():
    return {
        "id": "",
        "target_kind": "",
        "target_id": "",
        "author_id": "",
        "author_name": None,
        "parent_id": None,
        "body": "",
        "time_raw": None,
        "updated_at": None,
        "at_ms": None,
        "attachment_id": None,
        "metadata": {},
    }


def blank_manual_entry():
    return {
        "review_id": "manual-000001",
        "status": "pending",
        "origin": "manual",
        "evidence_applies": False,
        "ocr": None,
        "comment": blank_comment(),
        "confirmation": {key: False for key in CONFIRMATION_KEYS},
        "time_precision": None,
        "note": "",
    }


def blank_manual_review():
    return {
        "format": FORMAT,
        "schema_version": SCHEMA_VERSION,
        "generator": {"name": "comment-review", "version": "1.0"},
        "evidence": None,
        "review": {
            "status": "pending",
            "coverage_confirmed": False,
            "may_miss": default_may_miss(),
            "note": "人手补录；请对照已授权证据填写，未核准前不会进入清单",
        },
        "entries": [blank_manual_entry()],
    }


def validate_box(box, where):
    require_object(box, where)
    require_keys(box, BOX_KEYS, BOX_KEYS, where)
    x = require_number(box["x"], f"{where}.x", 0, 1)
    y = require_number(box["y"], f"{where}.y", 0, 1)
    width = require_number(box["width"], f"{where}.width", 0, 1)
    height = require_number(box["height"], f"{where}.height", 0, 1)
    if x + width > 1.000001 or y + height > 1.000001:
        error(f"{where} 越出归一化图片范围")
    if box["unit"] != "normalized" or box["origin"] != "bottom-left":
        error(f"{where} 坐标约定不受支持")
    return {
        "x": box["x"],
        "y": box["y"],
        "width": box["width"],
        "height": box["height"],
        "unit": "normalized",
        "origin": "bottom-left",
    }


def validate_ocr(ocr, where):
    require_object(ocr, where)
    required = {"order", "vision_index", "confidence", "box", "text", "text_utf8_base64"}
    require_keys(ocr, required, required, where)
    require_int(ocr["order"], f"{where}.order", 0)
    require_int(ocr["vision_index"], f"{where}.vision_index", 0)
    require_number(ocr["confidence"], f"{where}.confidence", 0, 1)
    box = validate_box(ocr["box"], f"{where}.box")
    text = require_string(ocr["text"], f"{where}.text")
    encoded = require_string(ocr["text_utf8_base64"], f"{where}.text_utf8_base64")
    try:
        raw = base64.b64decode(encoded.encode("ascii"), validate=True)
    except (UnicodeEncodeError, binascii.Error):
        error(f"{where}.text_utf8_base64 不是合法 base64")
    try:
        text_bytes = text.encode("utf-8")
    except UnicodeEncodeError:
        error(f"{where}.text 含非法 UTF-8 字符")
    if raw != text_bytes or base64.b64encode(raw).decode("ascii") != encoded:
        error(f"{where} 原文与 UTF-8 字节摘要不一致")
    return {
        "order": ocr["order"],
        "vision_index": ocr["vision_index"],
        "confidence": ocr["confidence"],
        "box": box,
        "text": text,
        "text_utf8_base64": encoded,
    }


def validate_evidence(evidence, where):
    if evidence is None:
        return None
    require_object(evidence, where)
    require_keys(evidence, EVIDENCE_KEYS - {"source_path", "image_orientation"}, EVIDENCE_KEYS, where)
    require_string(evidence["file_name"], f"{where}.file_name", True)
    require_int(evidence["bytes"], f"{where}.bytes", 1)
    digest = require_string(evidence["sha256"], f"{where}.sha256")
    if len(digest) != 64 or any(ch not in "0123456789abcdef" for ch in digest):
        error(f"{where}.sha256 必须是 64 位小写十六进制")
    require_int(evidence["pixel_width"], f"{where}.pixel_width", 1)
    require_int(evidence["pixel_height"], f"{where}.pixel_height", 1)
    media_type = require_string(evidence["media_type"], f"{where}.media_type")
    if media_type not in {"image/png", "image/jpeg"}:
        error(f"{where}.media_type 不受支持")
    if "source_path" in evidence:
        require_string(evidence["source_path"], f"{where}.source_path", True)
    if "image_orientation" in evidence:
        require_int(evidence["image_orientation"], f"{where}.image_orientation", 1, 8)

    ocr = evidence["ocr"]
    require_object(ocr, f"{where}.ocr")
    require_keys(ocr, OCR_KEYS, OCR_KEYS, f"{where}.ocr")
    require_string(ocr["engine"], f"{where}.ocr.engine", True)
    require_int(ocr["revision"], f"{where}.ocr.revision", 0)
    recognition_level = require_string(ocr["recognition_level"], f"{where}.ocr.recognition_level")
    if recognition_level not in {"accurate", "fast"}:
        error(f"{where}.ocr.recognition_level 不受支持")
    if not isinstance(ocr["languages"], list) or not ocr["languages"]:
        error(f"{where}.ocr.languages 必须是非空数组")
    for language in ocr["languages"]:
        require_string(language, f"{where}.ocr.languages[]", True)
    require_bool(ocr["language_correction"], f"{where}.ocr.language_correction")
    require_string(ocr["reading_order"], f"{where}.ocr.reading_order", True)
    bounding = ocr["bounding_box"]
    require_object(bounding, f"{where}.ocr.bounding_box")
    require_keys(bounding, {"unit", "origin"}, {"unit", "origin"}, f"{where}.ocr.bounding_box")
    if bounding["unit"] != "normalized" or bounding["origin"] != "bottom-left":
        error(f"{where}.ocr.bounding_box 坐标约定不受支持")
    return evidence


def validate_comment_structure(comment, where):
    require_object(comment, where)
    require_keys(comment, COMMENT_KEYS, COMMENT_KEYS, where)
    for key in ("id", "target_kind", "target_id", "author_id", "body"):
        require_string(comment[key], f"{where}.{key}")
    for key in ("author_name", "parent_id", "time_raw", "updated_at", "attachment_id"):
        if comment[key] is not None:
            require_string(comment[key], f"{where}.{key}")
    if comment["at_ms"] is not None:
        require_int(comment["at_ms"], f"{where}.at_ms", -(2**63), 2**63 - 1)
    require_object(comment["metadata"], f"{where}.metadata")
    return comment


def validate_confirmation(confirmation, where):
    require_object(confirmation, where)
    require_keys(confirmation, set(CONFIRMATION_KEYS), set(CONFIRMATION_KEYS), where)
    for key in CONFIRMATION_KEYS:
        require_bool(confirmation[key], f"{where}.{key}")


def validate_time_precision_structure(value, where):
    if value is None:
        return None
    require_object(value, where)
    require_keys(value, TIME_PRECISION_KEYS, TIME_PRECISION_KEYS, where)
    for key in TIME_PRECISION_KEYS:
        precision = require_string(value[key], f"{where}.{key}")
        if precision not in PRECISIONS:
            error(f"{where}.{key} 不是受支持的时间精度")
    return value


def classify_time(raw):
    """只分类，不补时区、不取当前时间；类别与 family-core timestamp.rs 对齐。"""
    if raw is None:
        return "unknown"
    text = raw.strip()
    if not text:
        return "unknown"

    def ascii_digits(value):
        return bool(value) and all("0" <= ch <= "9" for ch in value)

    def valid_date(year, month, day):
        try:
            datetime(year, month, day)
            return True
        except ValueError:
            return False

    if len(text) == 8 and ascii_digits(text):
        return "day" if valid_date(int(text[:4]), int(text[4:6]), int(text[6:8])) else "unparsed"
    if len(text) == 10 and text[4:5] == "-" and text[7:8] == "-":
        try:
            return "day" if valid_date(int(text[:4]), int(text[5:7]), int(text[8:10])) else "unparsed"
        except ValueError:
            return "unparsed"

    # RFC 3339：必须带时区；仅分类，不转换成 UTC。
    rfc3339 = False
    if len(text) >= 20 and text[4:5] == "-" and text[7:8] == "-" and text[10:11] in {"T", "t", " "}:
        zone = text[-1:] in {"Z", "z"}
        if not zone and len(text) >= 6 and text[-6] in {"+", "-"} and text[-3] == ":":
            zone = text[-5:-4].isdigit() and text[-4:-3].isdigit() and text[-2:].isdigit()
        if zone:
            try:
                candidate = text
                if candidate[-1:] in {"Z", "z"}:
                    candidate = candidate[:-1] + "+00:00"
                if candidate[10:11] in {"t", " "}:
                    candidate = candidate[:10] + "T" + candidate[11:]
                datetime.fromisoformat(candidate)
                rfc3339 = True
            except ValueError:
                rfc3339 = False
    if rfc3339:
        return "fraction" if "." in text else "second"

    local_formats = (
        "%Y-%m-%d %H:%M:%S.%f",
        "%Y-%m-%dT%H:%M:%S.%f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    )
    for fmt in local_formats:
        try:
            datetime.strptime(text, fmt)
            return "local"
        except ValueError:
            pass

    signless = text[1:] if text[:1] in {"+", "-"} else text
    if ascii_digits(signless) and len(signless) in {10, 13, 16, 19}:
        try:
            number = int(text)
            scale = {10: 1, 13: 1_000, 16: 1_000_000, 19: 1_000_000_000}[len(signless)]
            seconds = abs(number) // scale
            if number < 0 and abs(number) % scale:
                seconds = -seconds - 1
            datetime(1970, 1, 1) + timedelta(seconds=seconds)
        except (ValueError, OverflowError):
            return "unparsed"
        return {10: "second", 13: "millisecond", 16: "microsecond", 19: "nanosecond"}[len(signless)]
    return "unparsed"


def validate_approved_entry(entry, where):
    if entry["status"] != "approved":
        return
    comment = entry["comment"]
    confirmation = entry["confirmation"]
    for key in CONFIRMATION_KEYS:
        if confirmation[key] is not True:
            error(f"{where} 已核准，但确认项 {key} 未明确为 true")

    for key in ("id", "target_kind", "target_id", "author_id"):
        require_string(comment[key], f"{where}.comment.{key}", True)
    if comment["parent_id"] is not None:
        require_string(comment["parent_id"], f"{where}.comment.parent_id", True)
    if comment["attachment_id"] is not None:
        require_string(comment["attachment_id"], f"{where}.comment.attachment_id", True)
    if "offline_review" in comment["metadata"]:
        error(f"{where}.comment.metadata.offline_review 是保留字段")

    precision = entry["time_precision"]
    if precision is None:
        error(f"{where} 已核准，但缺少时间精度确认")
    for field in ("time_raw", "updated_at"):
        expected = classify_time(comment[field])
        if precision[field] != expected:
            error(f"{where} 的 {field} 时间精度与原文不一致")


def validate_review_structure(review):
    require_object(review, "审核稿")
    require_keys(review, TOP_KEYS, TOP_KEYS, "审核稿")
    if review["format"] != FORMAT:
        error("审核稿 format 不匹配")
    if require_int(review["schema_version"], "schema_version") != SCHEMA_VERSION:
        error("审核稿 schema_version 不受支持")

    generator = review["generator"]
    require_object(generator, "generator")
    require_keys(generator, {"name", "version"}, {"name", "version"}, "generator")
    require_string(generator["name"], "generator.name", True)
    require_string(generator["version"], "generator.version", True)

    evidence = validate_evidence(review["evidence"], "evidence")
    review_info = review["review"]
    require_object(review_info, "review")
    review_keys = {"status", "coverage_confirmed", "may_miss", "note"}
    require_keys(review_info, review_keys, review_keys, "review")
    review_status = require_string(review_info["status"], "review.status")
    if review_status not in {"pending", "approved"}:
        error("review.status 必须是 pending 或 approved")
    require_bool(review_info["coverage_confirmed"], "review.coverage_confirmed")
    if not isinstance(review_info["may_miss"], list) or not review_info["may_miss"]:
        error("review.may_miss 必须显式列出可能缺失的内容")
    for item in review_info["may_miss"]:
        require_string(item, "review.may_miss[]", True)
    require_string(review_info["note"], "review.note")

    entries = review["entries"]
    if not isinstance(entries, list):
        error("entries 必须是数组")
    seen_review_ids = set()
    seen_orders = set()
    for index, entry in enumerate(entries):
        where = f"entries[{index}]"
        require_object(entry, where)
        require_keys(entry, ENTRY_KEYS, ENTRY_KEYS, where)
        review_id = require_string(entry["review_id"], f"{where}.review_id", True)
        if review_id in seen_review_ids:
            error("review_id 在审核稿中重复")
        seen_review_ids.add(review_id)
        entry_status = require_string(entry["status"], f"{where}.status")
        if entry_status not in STATUSES:
            error(f"{where}.status 不受支持")
        entry_origin = require_string(entry["origin"], f"{where}.origin")
        if entry_origin not in {"ocr", "manual"}:
            error(f"{where}.origin 不受支持")
        require_bool(entry["evidence_applies"], f"{where}.evidence_applies")
        if entry["evidence_applies"] and evidence is None:
            error(f"{where} 标记证据适用，但缺少证据摘要")
        if entry["origin"] == "ocr":
            if evidence is None or entry["evidence_applies"] is not True:
                error(f"{where} 是 OCR 条目，必须关联证据摘要")
            if entry["ocr"] is None:
                error(f"{where} 是 OCR 条目，但缺少 OCR 原文和位置")
        elif entry["ocr"] is not None:
            error(f"{where} 是人手条目，不应伪造 OCR 原文或位置")

        if entry["ocr"] is not None:
            ocr = validate_ocr(entry["ocr"], f"{where}.ocr")
            if ocr["order"] in seen_orders:
                error("OCR order 在审核稿中重复")
            seen_orders.add(ocr["order"])
        validate_comment_structure(entry["comment"], f"{where}.comment")
        validate_confirmation(entry["confirmation"], f"{where}.confirmation")
        validate_time_precision_structure(entry["time_precision"], f"{where}.time_precision")
        require_string(entry["note"], f"{where}.note")
    return evidence


def validate_approved_entries(review):
    approved = []
    for index, entry in enumerate(review["entries"]):
        if entry["status"] == "approved":
            validate_approved_entry(entry, f"entries[{index}]")
            approved.append(entry)
    return approved


def check_relationships(approved):
    by_id = {}
    for entry in approved:
        comment_id = entry["comment"]["id"]
        if comment_id in by_id:
            error("核准评论中存在重复 id")
        by_id[comment_id] = entry

    for entry in approved:
        comment = entry["comment"]
        parent_id = comment["parent_id"]
        if parent_id is None:
            continue
        if parent_id == comment["id"]:
            error("评论不能把自己设为父评论")
        parent = by_id.get(parent_id)
        if parent is None:
            error("父评论不在本次核准集合中；请先补齐父评论，不能按昵称或时间猜测")
        if (parent["comment"]["target_kind"], parent["comment"]["target_id"]) != (
            comment["target_kind"],
            comment["target_id"],
        ):
            error("回复与父评论的 target_kind/target_id 不一致")

    visited = set()
    for start in by_id:
        if start in visited:
            continue
        path = set()
        current = start
        while current is not None and current not in visited:
            if current in path:
                error("核准评论的父评论关系存在循环")
            path.add(current)
            current = by_id[current]["comment"]["parent_id"]
        visited.update(path)


def evidence_summary(evidence):
    if evidence is None:
        return None
    summary = {
        key: copy.deepcopy(evidence[key])
        for key in (
            "file_name",
            "bytes",
            "sha256",
            "pixel_width",
            "pixel_height",
            "media_type",
        )
    }
    if "image_orientation" in evidence:
        summary["image_orientation"] = evidence["image_orientation"]
    summary["ocr"] = {
        key: copy.deepcopy(evidence["ocr"][key])
        for key in (
            "engine",
            "revision",
            "recognition_level",
            "languages",
            "language_correction",
            "reading_order",
            "bounding_box",
        )
    }
    return summary


def build_comments(review, evidence):
    if review["review"]["status"] != "approved":
        error("总审核尚未 approved，拒绝导出")
    if review["review"]["coverage_confirmed"] is not True:
        error("尚未明确确认覆盖范围与可能缺失内容，拒绝导出")
    approved = validate_approved_entries(review)
    if not approved:
        error("没有 status=approved 的评论，拒绝生成空清单")
    check_relationships(approved)

    summary = evidence_summary(evidence)
    may_miss = list(review["review"]["may_miss"])
    comments = []
    for entry in approved:
        source = entry["comment"]
        metadata = copy.deepcopy(source["metadata"])
        ocr = entry["ocr"]
        entry_evidence = summary if entry["evidence_applies"] else None
        body_bytes = source["body"].encode("utf-8")
        metadata["offline_review"] = {
            "schema_version": SCHEMA_VERSION,
            "review_id": entry["review_id"],
            "origin": entry["origin"],
            "evidence": copy.deepcopy(entry_evidence),
            "location": None
            if ocr is None or not entry["evidence_applies"]
            else {
                "order": ocr["order"],
                "vision_index": ocr["vision_index"],
                "confidence": ocr["confidence"],
                "box": copy.deepcopy(ocr["box"]),
            },
            "original_text": None if ocr is None else ocr["text"],
            "original_text_utf8_base64": None if ocr is None else ocr["text_utf8_base64"],
            "body_utf8_base64": base64.b64encode(body_bytes).decode("ascii"),
            "time_precision": copy.deepcopy(entry["time_precision"]),
            "coverage_confirmed": True,
            "may_miss": list(may_miss),
            "confirmations": {key: True for key in CONFIRMATION_KEYS},
        }
        comments.append(
            {
                "id": source["id"],
                "target_kind": source["target_kind"],
                "target_id": source["target_id"],
                "author_id": source["author_id"],
                "author_name": source["author_name"],
                "parent_id": source["parent_id"],
                "body": source["body"],
                "time_raw": source["time_raw"],
                "updated_at": source["updated_at"],
                "at_ms": source["at_ms"],
                "attachment_id": source["attachment_id"],
                "metadata": metadata,
            }
        )
    return comments


def verify_evidence_image(evidence, image_path):
    if evidence is None:
        error("审核稿没有证据图片摘要")
    if not image_path.lower().endswith((".png", ".jpg", ".jpeg")):
        error("证据图片只接受 .png、.jpg 或 .jpeg")
    raw = read_explicit_bytes(image_path, MAX_IMAGE_BYTES, "证据图片")
    digest = hashlib.sha256(raw).hexdigest()
    if len(raw) != evidence["bytes"] or digest != evidence["sha256"]:
        error("证据图片大小或 SHA-256 与审核稿不一致")


def command_new(args):
    review = blank_manual_review()
    write_new_json(args.output, review)
    print(f"已生成空白人手补录审核稿。输出：{os.path.abspath(args.output)}")
    return 0


def command_ocr(args):
    binary = args.ocr_bin
    if not binary:
        binary = os.path.join(os.path.dirname(os.path.abspath(__file__)), ".build", "comment-review-ocr")
    if not os.path.isfile(binary) or os.path.islink(binary):
        error("找不到 OCR 可执行文件；请先按 README 编译，或用 --ocr-bin 明确指定")
    command = [binary, "--image", args.image, "--output", args.output]
    for language in args.language or []:
        command.extend(["--language", language])
    try:
        completed = subprocess.run(command, check=False)
    except OSError:
        error("无法启动 OCR 可执行文件")
    return completed.returncode


def command_verify(args):
    review = load_review(args.review)
    evidence = validate_review_structure(review)
    approved = validate_approved_entries(review)
    check_relationships(approved)
    if args.image:
        verify_evidence_image(evidence, args.image)
    counts = {name: 0 for name in ("approved", "pending", "rejected")}
    for entry in review["entries"]:
        counts[entry["status"]] += 1
    coverage = "是" if review["review"]["coverage_confirmed"] else "否"
    print(
        "审核稿结构有效："
        f"{len(review['entries'])} 条（核准 {counts['approved']}、"
        f"待核对 {counts['pending']}、拒绝 {counts['rejected']}）；"
        f"总审核 {review['review']['status']}；覆盖确认 {coverage}"
    )
    if review["review"]["status"] != "approved" or not review["review"]["coverage_confirmed"]:
        print("当前不满足导出条件；只有总审核 approved、覆盖确认且条目自身 approved 才会进入清单。")
    if args.image:
        print("证据图片大小与 SHA-256 校验通过。")
    return 0


def merge_comments(manifest, instance, comments):
    if not isinstance(manifest, dict) or manifest.get('version') != 1 or not isinstance(manifest.get('sources'), list):
        error('需要 family-migrate 生成的 v1 清单')
    matches = [s for s in manifest['sources'] if isinstance(s, dict) and s.get('source') == 'qbb' and s.get('instance') == instance]
    if len(matches) != 1:
        error('请指定唯一匹配的亲宝宝来源实例')
    source = matches[0]
    keys = {}
    for name in ['assets', 'records', 'comments', 'pending_comments']:
        items = source.get(name, [])
        if not isinstance(items, list) or any(not isinstance(x, dict) or not isinstance(x.get('id'), str) for x in items):
            error('清单条目缺少正确的 ID')
        keys[name] = {item['id']: item for item in items}
        if len(keys[name]) != len(items):
            error('基础清单中有重复 ID')
    for item in comments:
        if item['target_id'] not in keys[item['target_kind'] + 's']:
            error('未找到核准评论对应的记录或媒体')
        if item['attachment_id'] is not None and item['attachment_id'] not in keys['assets']:
            error('语音附件必须先关联明确的媒体来源键')
        cid = item['id']
        if cid in keys['pending_comments']:
            error('该评论仍在待匹配区，请先核对父项')
        if cid in keys['comments']:
            if keys['comments'][cid] != item:
                error('相同来源 ID 的评论不一致，保留原清单')
            continue
        source.setdefault('comments', []).append(item)
    gap = {'code':'offline_review', 'entity':'counts', 'key':'comments',
           'detail':'已补录人工核准的留言。截图外、折叠的留言及平台总数需独立核对。'}
    if gap not in source.setdefault('gaps', []):
        source['gaps'].append(gap)
    return manifest


def command_export(args):
    review = load_review(args.review)
    evidence = validate_review_structure(review)
    comments = build_comments(review, evidence)
    if args.image:
        verify_evidence_image(evidence, args.image)
    if bool(args.manifest) != bool(args.instance):
        error('--manifest 和 --instance 需同时指定')
    result = merge_comments(load_review(args.manifest), args.instance, comments) if args.manifest else comments
    write_new_json(args.output, result)
    skipped = len(review["entries"]) - len(comments)
    print(
        f"已核准 {len(comments)} 条，跳过未核准/拒绝 {skipped} 条。输出文件为 {os.path.abspath(args.output)}"
    )
    return 0


def make_parser():
    parser = argparse.ArgumentParser(description="离线评论补录审核与清单 comments 转换；不联网、不读取照片图库。")
    subparsers = parser.add_subparsers(dest="command", required=True)

    new_parser = subparsers.add_parser("new", help="生成空白人手补录审核稿")
    new_parser.add_argument("--output", required=True, help="尚不存在的输出 JSON")
    new_parser.set_defaults(func=command_new)

    ocr_parser = subparsers.add_parser("ocr", help="对明确指定的授权离线截图运行 Vision OCR")
    ocr_parser.add_argument("--image", required=True, help="明确授权的 PNG/JPG/JPEG 文件")
    ocr_parser.add_argument("--output", required=True, help="尚不存在的待核对稿 JSON")
    ocr_parser.add_argument("--language", action="append", help="可重复；默认 zh-Hans 与 en-US")
    ocr_parser.add_argument("--ocr-bin", help="已编译的 comment-review-ocr 路径")
    ocr_parser.set_defaults(func=command_ocr)

    verify_parser = subparsers.add_parser("verify", help="校验审核稿结构、核准条件和回复关系")
    verify_parser.add_argument("review", help="审核稿 JSON")
    verify_parser.add_argument("--image", help="再次明确指定原截图，以校验大小与 SHA-256")
    verify_parser.set_defaults(func=command_verify)

    export_parser = subparsers.add_parser("export", help="只导出人工核准评论为 comments JSON 数组")
    export_parser.add_argument("review", help="审核稿 JSON")
    export_parser.add_argument("--output", required=True, help="尚不存在的 comments JSON")
    export_parser.add_argument("--image", help="导出前再次明确指定原截图并校验证据摘要")
    export_parser.add_argument("--manifest", help="将核准评论合并到现有清单的副本中")
    export_parser.add_argument("--instance", help="清单中目标 qbb 实例的准确代号")
    export_parser.set_defaults(func=command_export)
    return parser


def main(argv=None):
    parser = make_parser()
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except ReviewError as exc:
        print(f"错误：{exc}", file=sys.stderr)
        return 1
    except OSError:
        print("错误：文件操作失败", file=sys.stderr)
        return 1
    except RecursionError:
        print("错误：数据结构嵌套过深", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("已中断", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())
