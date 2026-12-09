import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
APPLE_PATH = ROOT / "scripts" / "sources" / "apple" / "import.py"


def load_apple():
    spec = importlib.util.spec_from_file_location("apple_import", APPLE_PATH)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


apple = load_apple()


class AppleTestCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.base = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def touch_audio(self, relative, data=b"audio"):
        path = self.base / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        old = time.time() - 120
        os.utime(path, (old, old))
        return path

    def make_model(self):
        return "org/model"

    def make_python(self):
        python = self.base / "venv-python"
        python.write_text("#!/bin/sh\n", encoding="utf-8")
        python.chmod(0o755)
        return python

    def sync(self, files, out=None, model=None, settle=0, **kwargs):
        out = out or (self.base / "out")
        model = model or self.make_model()
        kwargs.setdefault("python", self.make_python())
        with mock.patch.object(apple.shutil, "which", return_value="/usr/local/bin/tool"):
            return apple.sync(files, out, model, settle=settle, **kwargs)


class DiscoverTests(AppleTestCase):
    def test_discover_accepts_qta_recordings_as_files_and_in_libraries(self):
        audio = self.touch_audio("Recordings/new-recording.QTA")

        self.assertEqual(apple.discover([audio], explicit=True), [audio.resolve()])
        self.assertEqual(
            apple.discover([self.base / "Recordings"], explicit=True),
            [audio.resolve()],
        )

    def test_discover_finds_audio_and_skips_deleted_dirs_symlinks_and_duplicates(self):
        keep = self.touch_audio("Recordings/keep.m4a")
        self.touch_audio("Recordings/Deleted/old.m4a")
        self.touch_audio("Recordings/Trash/bin.wav")
        self.touch_audio("Recordings/.hidden/hidden.m4a")
        duplicate_link = self.base / "Recordings" / "link.m4a"
        duplicate_link.symlink_to(keep)

        found = apple.discover([self.base / "Recordings"], explicit=True)

        self.assertEqual(found, [keep.resolve()])

    def test_discover_accepts_file_and_rejects_bad_explicit_inputs(self):
        audio = self.touch_audio("one.wav")
        self.assertEqual(apple.discover([audio], explicit=True), [audio.resolve()])

        (self.base / "not-audio.txt").write_text("not audio", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "지원하지 않는 음성 형식"):
            apple.discover([self.base / "not-audio.txt"], explicit=True)
        with self.assertRaisesRegex(ValueError, "입력 경로 없음"):
            apple.discover([self.base / "missing"], explicit=True)

        link = self.base / "root-link"
        link.symlink_to(self.base)
        with self.assertRaisesRegex(ValueError, "심볼릭 링크 입력"):
            apple.discover([link], explicit=True)


class TranscribeTests(AppleTestCase):
    def engine_writer(self, payload):
        calls = []

        def fake_run(command, timeout):
            calls.append(command)
            if command[1] == str(apple.ENGINE):
                out = Path(command[command.index("--out") + 1])
                out.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")

        return fake_run, calls

    def transcribe(self, payload, language="ko"):
        audio = self.touch_audio("source.m4a")
        work = self.base / ("work-" + str(abs(hash(json.dumps(payload, default=str)))))
        work.mkdir()
        fake_run, calls = self.engine_writer(payload)
        with mock.patch.object(apple, "run", side_effect=fake_run):
            result = apple.transcribe(audio, work, "org/model", language, 30, python="/venv/python")
        return result, calls

    def test_transcribe_runs_cohere_engine_in_its_venv(self):
        payload = {"segments": [{"start": 0.0, "text": "안녕하세요.", "words": []}]}
        result, calls = self.transcribe(payload, language="auto")

        self.assertEqual(result, [(0, "안녕하세요.")])
        engine = calls[-1]
        self.assertEqual(engine[:2], ["/venv/python", str(apple.ENGINE)])
        self.assertEqual(engine[engine.index("--model") + 1], "org/model")
        self.assertEqual(engine[engine.index("--language") + 1], "auto")
        self.assertEqual(calls[0][0], "ffmpeg")

    def test_transcribe_splits_segment_into_sentence_lines_by_word_timestamps(self):
        words = [
            {"text": "오늘은", "start": 1.04}, {"text": "회의를", "start": 2.0},
            {"text": "시작합니다.", "start": 3.5}, {"text": "네.", "start": 5.0},
            {"text": "다음", "start": 6.25}, {"text": "안건은", "start": 7.0},
            {"text": "무엇이", "start": 7.5}, {"text": "남아", "start": 8.0},
            {"text": "있나요?", "start": 8.5}, {"text": "마무리", "start": 31.0},
        ]
        payload = {"segments": [{"start": 0.0, "text": "unused", "words": words}]}
        result, _ = self.transcribe(payload)

        self.assertEqual(result, [
            (1040, "오늘은 회의를 시작합니다. 네."),
            (6250, "다음 안건은 무엇이 남아 있나요?"),
            (31000, "마무리"),
        ])

    def test_transcribe_rejects_invalid_engine_output(self):
        for payload in ([], {"text": "no segments"}, {"segments": [None]},
                        {"segments": [{"start": 0, "text": 123}]},
                        {"segments": [{"start": 0, "text": "x", "words": [{"text": "x"}]}]}):
            with self.subTest(payload=payload):
                with self.assertRaisesRegex(ValueError, "전사 결과 형식 오류"):
                    self.transcribe(payload)

    def test_transcribe_rejects_negative_timestamps_and_empty_result(self):
        with self.assertRaisesRegex(ValueError, "전사 타임스탬프 오류"):
            self.transcribe({"segments": [{"start": -1, "text": "bad", "words": []}]})
        with self.assertRaisesRegex(ValueError, "인식된 음성이 없습니다"):
            self.transcribe({"segments": [{"start": 0, "text": "   ", "words": []}]})


class SyncTests(AppleTestCase):
    def test_sync_imports_then_skips_unchanged_audio(self):
        audio = self.touch_audio("memo.m4a", b"first")
        out = self.base / "out"
        model = self.make_model()

        with mock.patch.object(apple, "transcribe", return_value=[(0, "안녕하세요")]) as transcribe:
            first = self.sync([audio], out=out, model=model)
            second = self.sync([audio], out=out, model=model)

        self.assertEqual(len(first["imported"]), 1)
        self.assertEqual(second["skipped"], [str(audio)])
        self.assertEqual(transcribe.call_count, 1)
        note = Path(first["imported"][0])
        self.assertIn("안녕하세요", note.read_text(encoding="utf-8"))

    def test_sync_retranscribes_changed_audio(self):
        audio = self.touch_audio("memo.m4a", b"first")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", side_effect=[[(0, "처음")], [(0, "변경")]]):
            first = self.sync([audio], out=out)
            audio.write_bytes(b"second")
            old = time.time() - 120
            os.utime(audio, (old, old))
            second = self.sync([audio], out=out)

        self.assertEqual(Path(first["imported"][0]), Path(second["imported"][0]))
        self.assertIn("변경", Path(second["imported"][0]).read_text(encoding="utf-8"))

    def test_sync_retries_after_failed_transcription_without_state_poisoning(self):
        audio = self.touch_audio("memo.m4a")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", side_effect=ValueError("engine down")):
            failed = self.sync([audio], out=out)
        self.assertEqual(len(failed["errors"]), 1)
        self.assertFalse((out / ".apple-stt-state.json").exists())

        with mock.patch.object(apple, "transcribe", return_value=[(0, "복구")]):
            recovered = self.sync([audio], out=out)
        self.assertEqual(len(recovered["imported"]), 1)

    def test_sync_protects_manually_edited_notes(self):
        audio = self.touch_audio("memo.m4a")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", return_value=[(0, "원본")]):
            imported = self.sync([audio], out=out)
        note = Path(imported["imported"][0])
        note.write_text(note.read_text(encoding="utf-8") + "\nmanual edit\n", encoding="utf-8")

        with mock.patch.object(apple, "transcribe", return_value=[(0, "덮어쓰기")]):
            result = self.sync([audio], out=out, force=True)
        self.assertEqual(result["imported"], [])
        self.assertRegex(result["errors"][0]["error"], "수동 수정")
        self.assertIn("manual edit", note.read_text(encoding="utf-8"))

    def test_sync_protects_note_edited_during_transcription(self):
        audio = self.touch_audio("memo.m4a", b"first")
        out = self.base / "out"
        model = self.make_model()

        with mock.patch.object(apple, "transcribe", return_value=[(0, "원본")]):
            imported = self.sync([audio], out=out, model=model)
        note = Path(imported["imported"][0])

        audio.write_bytes(b"second")
        old = time.time() - 120
        os.utime(audio, (old, old))

        def edit_note_during_transcribe(*args):
            note.write_text(note.read_text(encoding="utf-8") + "\nmid-flight edit\n", encoding="utf-8")
            return [(0, "새 전사")]

        with mock.patch.object(apple, "transcribe", side_effect=edit_note_during_transcribe):
            result = self.sync([audio], out=out, model=model)

        self.assertEqual(result["imported"], [])
        self.assertRegex(result["errors"][0]["error"], "전사 중 기존 노트가 수정")
        text = note.read_text(encoding="utf-8")
        self.assertIn("원본", text)
        self.assertIn("mid-flight edit", text)
        self.assertNotIn("새 전사", text)

    def test_sync_defers_empty_and_unsettled_files(self):
        empty = self.touch_audio("empty.m4a", b"")
        fresh = self.touch_audio("fresh.m4a", b"audio")
        now = time.time()
        os.utime(fresh, (now, now))

        with mock.patch.object(apple, "transcribe", return_value=[(0, "ignored")]) as transcribe:
            result = self.sync([empty, fresh], settle=60)

        self.assertEqual(result["imported"], [])
        self.assertEqual(len(result["errors"]), 2)
        self.assertTrue(all("빈 파일" in item["error"] for item in result["errors"]))
        transcribe.assert_not_called()

    def test_sync_continues_after_one_file_fails(self):
        first = self.touch_audio("first.m4a")
        second = self.touch_audio("second.m4a")

        with mock.patch.object(
            apple,
            "transcribe",
            side_effect=[ValueError("engine failed"), [(0, "둘째 성공")]],
        ):
            result = self.sync([first, second])

        self.assertEqual(len(result["errors"]), 1)
        self.assertEqual(result["errors"][0]["file"], str(first))
        self.assertEqual(len(result["imported"]), 1)
        self.assertIn("둘째 성공", Path(result["imported"][0]).read_text(encoding="utf-8"))

    def test_sync_rejects_corrupt_state_without_resetting_it(self):
        audio = self.touch_audio("memo.m4a")
        out = self.base / "out"
        out.mkdir()
        state = out / ".apple-stt-state.json"
        state.write_text(json.dumps({"version": 2, "items": {}}), encoding="utf-8")

        with mock.patch.object(apple, "transcribe", return_value=[(0, "ignored")]):
            with self.assertRaisesRegex(ValueError, "처리 이력 형식 오류"):
                self.sync([audio], out=out)
        self.assertEqual(json.loads(state.read_text(encoding="utf-8"))["version"], 2)

    def test_sync_rejects_missing_engine_python_and_tools(self):
        audio = self.touch_audio("memo.m4a")
        with self.assertRaisesRegex(ValueError, "전사 엔진 Python 없음"):
            apple.sync([audio], self.base / "out", "org/model", settle=0,
                       python=self.base / "missing-python")

        with mock.patch.object(apple.shutil, "which", return_value=None):
            with self.assertRaisesRegex(ValueError, "ffmpeg 설치 필요"):
                apple.sync([audio], self.base / "out", "org/model", settle=0,
                           python=self.make_python())

    def test_sync_records_engine_and_keeps_note_when_only_engine_changes(self):
        audio = self.touch_audio("memo.m4a")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", side_effect=[[(0, "첫째")], [(0, "둘째")]]) as transcribe:
            first = self.sync([audio], out=out, model="org/model-a")
            second = self.sync([audio], out=out, model="org/model-b")
            third = self.sync([audio], out=out, model="org/model-b", force=True)

        self.assertEqual(second["skipped"], [str(audio)])
        self.assertEqual(transcribe.call_count, 2)
        text = Path(third["imported"][0]).read_text(encoding="utf-8")
        self.assertIn('transcriber: "cohere-transcribe-2"', text)
        self.assertIn('model: "org/model-b"', text)
        self.assertIn("둘째", text)

    def test_sync_lock_prevents_concurrent_runs(self):
        audio = self.touch_audio("memo.m4a")
        out = self.base / "out"
        out.mkdir()
        lock_file = (out / ".apple-stt.lock").open("a")
        self.addCleanup(lock_file.close)
        apple.fcntl.flock(lock_file, apple.fcntl.LOCK_EX | apple.fcntl.LOCK_NB)

        with mock.patch.object(apple, "transcribe", return_value=[(0, "ignored")]):
            with self.assertRaisesRegex(ValueError, "이미 실행 중"):
                self.sync([audio], out=out)

    def test_sync_skips_duplicate_exports_after_first_import(self):
        first = self.touch_audio("A/memo.m4a", b"same")
        second = self.touch_audio("B/memo copy.m4a", b"same")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", return_value=[(0, "한 번만")]) as transcribe:
            result = self.sync([first, second], out=out)

        self.assertEqual(len(result["imported"]), 1)
        self.assertEqual(result["skipped"], [str(second)])
        self.assertEqual(transcribe.call_count, 1)


    def test_sync_keeps_note_made_elsewhere_by_older_engine(self):
        # Same audio imported on another Mac (other path, older engine): keep that note.
        old_mac = self.touch_audio("other-mac/memo.m4a", b"same")
        this_mac = self.touch_audio("this-mac/memo.m4a", b"same")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", return_value=[(0, "옛 엔진")]):
            self.sync([old_mac], out=out, model="old/engine")
        with mock.patch.object(apple, "transcribe", return_value=[(0, "새 엔진")]) as transcribe:
            result = self.sync([this_mac], out=out, model="new/engine")

        self.assertEqual(result["skipped"], [str(this_mac)])
        transcribe.assert_not_called()
        self.assertEqual(len(list(out.glob("apple-*.md"))), 1)


    def test_sync_remembers_silent_recordings_until_audio_changes(self):
        audio = self.touch_audio("silent.qta", b"hush")
        out = self.base / "out"

        with mock.patch.object(apple, "transcribe", side_effect=apple.NoSpeech("인식된 음성이 없습니다")) as transcribe:
            first = self.sync([audio], out=out)
            second = self.sync([audio], out=out)

        self.assertEqual(first["silent"], [str(audio)])
        self.assertEqual(first["errors"], [])
        self.assertEqual(second["skipped"], [str(audio)])
        self.assertEqual(transcribe.call_count, 1)
        self.assertEqual(list(out.glob("apple-*.md")), [])

        audio.write_bytes(b"now with speech")
        old = time.time() - 120
        os.utime(audio, (old, old))
        with mock.patch.object(apple, "transcribe", return_value=[(0, "이제 말함")]):
            third = self.sync([audio], out=out)
        self.assertEqual(len(third["imported"]), 1)


class MainTests(AppleTestCase):
    def test_main_list_prints_metadata_json(self):
        audio = self.touch_audio("memo.m4a")
        argv = ["import.py", "list", "--file", str(audio)]

        with mock.patch.object(sys, "argv", argv), mock.patch("builtins.print") as printed:
            self.assertEqual(apple.main(), 0)

        rows = json.loads(printed.call_args.args[0])
        self.assertEqual(rows[0]["file"], str(audio.resolve()))
        self.assertEqual(rows[0]["title"], "memo")
        self.assertEqual(rows[0]["bytes"], audio.stat().st_size)


if __name__ == "__main__":
    unittest.main()
