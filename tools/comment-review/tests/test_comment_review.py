import base64
import copy
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
import comment_review as cr  # noqa: E402

EXAMPLE = ROOT / "examples" / "review.synthetic.json"
OCR_BINARY = ROOT / ".build" / "comment-review-ocr"


def load_example():
    with EXAMPLE.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def run_cli(*args):
    return subprocess.run(
        [sys.executable, str(ROOT / "comment_review.py"), *map(str, args)],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )


class CommentReviewTests(unittest.TestCase):
    def setUp(self):
        self.tempdir = tempfile.TemporaryDirectory(prefix="comment-review-test-")
        self.temp = Path(self.tempdir.name)

    def tearDown(self):
        self.tempdir.cleanup()

    def write_review(self, review, name="review.json", ensure_ascii=False):
        path = self.temp / name
        path.write_text(
            json.dumps(review, ensure_ascii=ensure_ascii, indent=2) + "\n",
            encoding="utf-8",
        )
        return path

    def export_review(self, review, name="comments.json", review_name="review.json"):
        review_path = self.write_review(review, review_name)
        output = self.temp / name
        result = run_cli("export", review_path, "--output", output)
        return result, output

    def test_join_is_source_scoped_and_replayable(self):
        source = {'source': 'qbb', 'instance': 'sample', 'records': [{'id':'fixture-record-001'}], 'comments': []}
        doc = {'version': 1, 'sources': [source, dict(source, source='zspace')]}
        path = self.write_review(doc, 'base.json')
        for n in range(2):
            out = self.temp / f'joined-{n}.json'
            result = run_cli('export', EXAMPLE, '--manifest', path, '--instance', 'sample', '--output', out)
            self.assertEqual(result.returncode, 0, result.stderr)
            path = out
        final = json.loads(out.read_bytes())
        self.assertEqual(len(final['sources'][0]['comments']), 2)
        self.assertEqual(len(final['sources'][0]['gaps']), 1)
        self.assertEqual(final['sources'][1]['comments'], [])
        self.assertNotIn('expected', final['sources'][0])
        final['sources'][0]['comments'][0]['body'] = '不同的原话'
        result = run_cli('export', EXAMPLE, '--manifest', self.write_review(final), '--instance', 'sample', '--output', self.temp/'bad.json')
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.temp/'bad.json').exists())

    def test_example_exports_only_approved_and_preserves_utf8_bytes(self):
        output = self.temp / "comments.json"
        result = run_cli("export", EXAMPLE, "--output", output)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o600)

        with output.open("r", encoding="utf-8") as handle:
            comments = json.load(handle)
        self.assertEqual([item["id"] for item in comments], ["fixture-comment-001", "fixture-comment-003"])
        self.assertTrue(all(set(item) == cr.COMMENT_KEYS for item in comments))

        first, second = comments
        expected_body = "第一行👨‍👩‍👧‍👦❤️👍🏽\n第二行 é"
        body_bytes = first["body"].encode("utf-8")
        self.assertEqual(first["body"], expected_body)
        self.assertEqual(body_bytes, expected_body.encode("utf-8"))
        self.assertIn(b"\xe2\x80\x8d", body_bytes)  # ZWJ
        self.assertIn(b"\xef\xb8\x8f", body_bytes)  # variation selector-16
        self.assertIn(b"\xf0\x9f\x8f\xbd", body_bytes)  # skin tone
        self.assertTrue(body_bytes.endswith(b"e\xcc\x81"))  # 未做 NFC 归一化
        self.assertEqual(
            base64.b64decode(first["metadata"]["offline_review"]["body_utf8_base64"]),
            body_bytes,
        )

        original = "第一行👨‍👩‍👧‍👦❤️👍🏽\né"
        review_meta = first["metadata"]["offline_review"]
        self.assertEqual(review_meta["original_text"], original)
        self.assertEqual(
            base64.b64decode(review_meta["original_text_utf8_base64"]),
            original.encode("utf-8"),
        )
        self.assertEqual(
            review_meta["evidence"]["sha256"],
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        self.assertEqual(review_meta["location"]["order"], 0)
        self.assertEqual(review_meta["location"]["confidence"], 0.987)
        self.assertIn("截图外", review_meta["may_miss"][0])

        self.assertIsNone(second["metadata"]["offline_review"]["evidence"])
        self.assertIsNone(second["metadata"]["offline_review"]["original_text"])
        self.assertEqual(second["metadata"]["fixture"], "synthetic")
        self.assertEqual(second["parent_id"], "fixture-comment-001")
        self.assertEqual(second["body"], "虚构回复：已人工补录\n第二行🏳️‍🌈")
        self.assertIn("\u200d", second["body"])

    def test_pending_entry_with_complete_fields_is_not_exported(self):
        review = load_example()
        pending = review["entries"][1]
        self.assertEqual(pending["status"], "pending")
        self.assertTrue(all(pending["confirmation"].values()))
        self.assertTrue(pending["comment"]["id"])
        result, output = self.export_review(review)
        self.assertEqual(result.returncode, 0, result.stderr)
        with output.open("r", encoding="utf-8") as handle:
            comments = json.load(handle)
        self.assertNotIn(pending["comment"]["id"], {item["id"] for item in comments})

    def test_top_level_and_coverage_gates_fail_closed(self):
        review = load_example()
        review["review"]["status"] = "pending"
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())

        review = load_example()
        review["review"]["coverage_confirmed"] = False
        result, output = self.export_review(review, name="comments2.json")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())

    def test_unconfirmed_approved_entry_fails_without_output(self):
        review = load_example()
        review["entries"][0]["confirmation"]["emoji"] = False
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())
        self.assertNotIn("第一行", result.stderr)

    def test_ocr_original_text_base64_tamper_is_detected(self):
        review = load_example()
        review["entries"][0]["ocr"]["text"] += "‍"
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())
        self.assertIn("UTF-8", result.stderr)

    def test_time_precision_must_match_raw_text(self):
        review = load_example()
        review["entries"][0]["time_precision"]["time_raw"] = "second"
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())

        review = load_example()
        review["entries"][0]["comment"]["time_raw"] = "2026-12-18T09:30:00+08:00"
        review["entries"][0]["time_precision"]["time_raw"] = "second"
        result, output = self.export_review(review)
        self.assertEqual(result.returncode, 0, result.stderr)
        with output.open("r", encoding="utf-8") as handle:
            comments = json.load(handle)
        self.assertEqual(comments[0]["time_raw"], "2026-12-18T09:30:00+08:00")
        self.assertIsNone(comments[0]["updated_at"])

    def test_parent_relationship_is_explicit_and_validated(self):
        review = load_example()
        review["entries"][2]["comment"]["parent_id"] = "not-in-approved-set"
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())
        self.assertIn("不能按昵称或时间猜测", result.stderr)

        review = load_example()
        review["entries"][0]["comment"]["parent_id"] = "fixture-comment-003"
        review["entries"][2]["comment"]["parent_id"] = "fixture-comment-001"
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())
        self.assertIn("循环", result.stderr)

    def test_no_nickname_or_time_inference_for_top_level_comment(self):
        review = load_example()
        first = review["entries"][0]
        first["comment"]["author_name"] = "虚构作者乙"
        review["entries"][2]["comment"]["author_name"] = "虚构作者乙"
        first["comment"]["time_raw"] = review["entries"][2]["comment"]["time_raw"]
        first["time_precision"]["time_raw"] = "second"
        result, output = self.export_review(review)
        self.assertEqual(result.returncode, 0, result.stderr)
        with output.open("r", encoding="utf-8") as handle:
            comments = json.load(handle)
        self.assertIsNone(comments[0]["parent_id"])
        self.assertEqual(comments[0]["author_name"], "虚构作者乙")

    def test_manual_only_review_does_not_need_an_image(self):
        review = cr.blank_manual_review()
        review["review"]["status"] = "approved"
        review["review"]["coverage_confirmed"] = True
        entry = review["entries"][0]
        entry["status"] = "approved"
        entry["comment"].update(
            {
                "id": "manual-only-001",
                "target_kind": "record",
                "target_id": "manual-record-001",
                "author_id": "manual-author-001",
                "body": "人手补录👍🏽\r\n第二行",
            }
        )
        entry["confirmation"] = {key: True for key in cr.CONFIRMATION_KEYS}
        entry["time_precision"] = {"time_raw": "unknown", "updated_at": "unknown"}
        result, output = self.export_review(review)
        self.assertEqual(result.returncode, 0, result.stderr)
        with output.open("r", encoding="utf-8") as handle:
            comments = json.load(handle)
        self.assertEqual(len(comments), 1)
        self.assertIsNone(comments[0]["metadata"]["offline_review"]["evidence"])
        self.assertIsNone(comments[0]["metadata"]["offline_review"]["location"])
        self.assertEqual(comments[0]["body"], "人手补录👍🏽\r\n第二行")
        self.assertEqual(comments[0]["body"].encode("utf-8"), "人手补录👍🏽\r\n第二行".encode("utf-8"))

    def test_duplicate_comment_ids_are_rejected(self):
        review = load_example()
        review["entries"][2]["comment"]["id"] = review["entries"][0]["comment"]["id"]
        result, output = self.export_review(review)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())

    def test_output_is_never_overwritten(self):
        review = load_example()
        review_path = self.write_review(review)
        output = self.temp / "existing.json"
        output.write_text("do not replace\n", encoding="utf-8")
        result = run_cli("export", review_path, "--output", output)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(output.read_text(encoding="utf-8"), "do not replace\n")
        self.assertIn("拒绝覆盖", result.stderr)

    def test_escaped_surrogate_pairs_become_utf8_without_lone_surrogates(self):
        review = cr.blank_manual_review()
        review["review"]["status"] = "approved"
        review["review"]["coverage_confirmed"] = True
        entry = review["entries"][0]
        entry["status"] = "approved"
        entry["comment"].update(
            {
                "id": "escaped-001",
                "target_kind": "record",
                "target_id": "record-001",
                "author_id": "author-001",
                "body": "👍🏽",
            }
        )
        entry["confirmation"] = {key: True for key in cr.CONFIRMATION_KEYS}
        entry["time_precision"] = {"time_raw": "unknown", "updated_at": "unknown"}
        review_path = self.write_review(review, ensure_ascii=True)
        output = self.temp / "escaped-comments.json"
        result = run_cli("export", review_path, "--output", output)
        self.assertEqual(result.returncode, 0, result.stderr)
        with output.open("r", encoding="utf-8") as handle:
            comments = json.load(handle)
        self.assertEqual(comments[0]["body"].encode("utf-8"), "👍🏽".encode("utf-8"))

        review["entries"][0]["comment"]["body"] = "\ud800"
        bad_path = self.temp / "bad-surrogate.json"
        with bad_path.open("w", encoding="utf-8") as handle:
            json.dump(review, handle, ensure_ascii=True)
        bad_output = self.temp / "bad-surrogate-comments.json"
        result = run_cli("export", bad_path, "--output", bad_output)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(bad_output.exists())

    def test_verify_does_not_read_recorded_source_path(self):
        # 虚构 source_path 故意不存在；verify 不读取它，只有 --image 明确指定时才读图。
        result = run_cli("verify", EXAMPLE)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("覆盖确认 是", result.stdout)

    @unittest.skipUnless(OCR_BINARY.exists(), "先由 tests/run.sh 编译 Swift OCR")
    def test_swift_ocr_binary_help(self):
        result = subprocess.run(
            [str(OCR_BINARY), "--help"],
            cwd=ROOT,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Vision", result.stdout)


if __name__ == "__main__":
    unittest.main()
