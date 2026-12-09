use super::*;
use std::cell::RefCell;
use std::time::Duration;

struct Fake {
    results: RefCell<Vec<R<Recognized>>>,
    calls: RefCell<usize>,
    model: String,
    hook: Option<Box<dyn Fn()>>,
}

impl Fake {
    fn new(results: Vec<R<Recognized>>) -> Fake {
        Fake { results: RefCell::new(results), calls: RefCell::new(0), model: "model-a.gguf".into(), hook: None }
    }
    fn says(text: &str) -> R<Recognized> {
        Ok(Recognized { words: vec![Word { text: text.into(), start: 0.0, end: 1.0 }], turns: vec![] })
    }
    fn calls(&self) -> usize {
        *self.calls.borrow()
    }
}

impl Engine for Fake {
    fn recognize(&self, _audio: &Path, _work: &Path) -> R<Recognized> {
        *self.calls.borrow_mut() += 1;
        if let Some(h) = &self.hook {
            h();
        }
        let mut r = self.results.borrow_mut();
        if r.is_empty() { panic!("unexpected recognize call") } else { r.remove(0) }
    }
    fn model_name(&self) -> String {
        self.model.clone()
    }
}

struct Dir(tempfile::TempDir);

impl Dir {
    fn new() -> Dir {
        Dir(tempfile::tempdir().unwrap())
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.0.path().join(rel)
    }
    fn audio(&self, rel: &str, data: &[u8]) -> PathBuf {
        let path = self.p(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        age(&path);
        fs::canonicalize(path).unwrap()
    }
}

fn age(path: &Path) {
    let f = File::options().write(true).open(path).unwrap();
    f.set_times(fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(120))).unwrap();
}

fn opts() -> Options {
    Options { language: "ko".into(), mode: "clean".into(), settle: Duration::ZERO, force: false }
}

fn src(p: &Path) -> Source {
    Source { read: p.into(), logical: p.into() }
}

fn run_sync(files: &[PathBuf], out: &Path, engine: &Fake) -> Report {
    let sources: Vec<Source> = files.iter().map(|f| src(f)).collect();
    sync(&sources, out, engine, &opts()).unwrap()
}

fn w(text: &str, start: f64, end: f64) -> Word {
    Word { text: text.into(), start, end }
}

// ------------------------------------------------ discovery

#[test]
fn discover_finds_audio_and_skips_deleted_dirs_hidden_symlinks_and_duplicates() {
    let d = Dir::new();
    let keep = d.audio("Recordings/keep.m4a", b"a");
    let qta = d.audio("Recordings/new.QTA", b"b");
    d.audio("Recordings/Deleted/old.m4a", b"c");
    d.audio("Recordings/Trash/bin.wav", b"d");
    d.audio("Recordings/.hidden/h.m4a", b"e");
    std::os::unix::fs::symlink(&keep, d.p("Recordings/link.m4a")).unwrap();

    let found = discover(&[d.p("Recordings")], true).unwrap();
    assert_eq!(found, vec![keep, qta]);
}

#[test]
fn discover_rejects_bad_explicit_inputs() {
    let d = Dir::new();
    fs::write(d.p("note.txt"), "x").unwrap();
    assert!(discover(&[d.p("note.txt")], true).unwrap_err().to_string().contains("지원하지 않는 음성 형식"));
    assert!(discover(&[d.p("missing")], true).unwrap_err().to_string().contains("입력 경로 없음"));
    std::os::unix::fs::symlink(d.0.path(), d.p("root-link")).unwrap();
    assert!(discover(&[d.p("root-link")], true).unwrap_err().to_string().contains("심볼릭 링크"));
    assert_eq!(discover(&[d.p("missing")], false).unwrap(), Vec::<PathBuf>::new());
}

#[test]
fn note_key_matches_python_importer() {
    // python3 -c "import hashlib;print(hashlib.sha256(b'/a/b memo.m4a').hexdigest()[:24])"
    assert_eq!(note_key(Path::new("/a/b memo.m4a")), hex_sha256(b"/a/b memo.m4a")[..24].to_string());
    assert_eq!(note_key(Path::new("/a/b memo.m4a")).len(), 24);
}

// ------------------------------------------------ lines

#[test]
fn lines_group_sentences_by_word_timestamps() {
    let rec = Recognized {
        words: vec![w("오늘은", 1.04, 1.5), w("회의를", 2.0, 2.4), w("시작합니다.", 3.5, 4.0), w("네.", 5.0, 5.2),
                    w("다음", 6.25, 6.5), w("안건은", 7.0, 7.4), w("무엇이", 7.5, 7.9), w("남아", 8.0, 8.3),
                    w("있나요?", 8.5, 9.0), w("마무리", 31.0, 31.5)],
        turns: vec![],
    };
    assert_eq!(lines(&rec).unwrap(), vec![
        (1040, "오늘은 회의를 시작합니다. 네.".to_string()),
        (6250, "다음 안건은 무엇이 남아 있나요?".to_string()),
        (31000, "마무리".to_string()),
    ]);
}

#[test]
fn lines_label_speakers_and_split_at_speaker_change() {
    let rec = Recognized {
        words: vec![w("회의를", 0.0, 0.5), w("시작할까요?", 0.5, 1.2), w("네.", 1.5, 1.8),
                    w("그럼", 2.0, 2.4), w("첫", 2.4, 2.6), w("안건입니다.", 2.6, 3.4)],
        turns: vec![Turn { start: 0.0, end: 1.3, speaker: 4 }, Turn { start: 1.4, end: 1.9, speaker: 0 },
                    Turn { start: 2.0, end: 3.5, speaker: 4 }],
    };
    assert_eq!(lines(&rec).unwrap(), vec![
        (0, "**화자 1** 회의를 시작할까요?".to_string()),
        (1500, "**화자 2** 네.".to_string()),
        (2000, "**화자 1** 그럼 첫 안건입니다.".to_string()),
    ]);
}

#[test]
fn lines_label_whole_sentences_by_majority_overlap() {
    // A short flicker to another speaker inside a sentence must not split it.
    let rec = Recognized {
        words: vec![w("다음", 0.0, 0.5), w("안건은", 0.5, 1.0), w("예산", 1.0, 1.4), w("배정입니다.", 1.4, 2.4)],
        turns: vec![Turn { start: 0.0, end: 0.9, speaker: 2 }, Turn { start: 0.9, end: 1.3, speaker: 5 },
                    Turn { start: 1.3, end: 2.5, speaker: 2 }, Turn { start: 3.0, end: 4.0, speaker: 5 }],
    };
    assert_eq!(lines(&rec).unwrap(), vec![(0, "**화자 1** 다음 안건은 예산 배정입니다.".to_string())]);
}

#[test]
fn lines_omit_labels_for_one_speaker_and_report_no_speech() {
    let one = Recognized { words: vec![w("혼자", 0.0, 0.4), w("말합니다.", 0.4, 1.0)], turns: vec![Turn { start: 0.0, end: 1.0, speaker: 3 }] };
    assert_eq!(lines(&one).unwrap(), vec![(0, "혼자 말합니다.".to_string())]);
    let silent = Recognized { words: vec![w("  ", 0.0, 0.1)], turns: vec![] };
    assert_eq!(lines(&silent), Err(Error::NoSpeech));
    assert_eq!(lines(&Recognized::default()), Err(Error::NoSpeech));
}

#[test]
fn lines_assign_word_without_overlap_to_nearest_turn() {
    let rec = Recognized {
        words: vec![w("가나다라마바사아자차카타.", 0.0, 1.0), w("응?", 5.0, 5.2)],
        turns: vec![Turn { start: 0.0, end: 1.0, speaker: 0 }, Turn { start: 5.4, end: 6.0, speaker: 1 }],
    };
    let out = lines(&rec).unwrap();
    assert_eq!(out[1], (5000, "**화자 2** 응?".to_string()));
}

// ------------------------------------------------ crispasr output

#[test]
fn parse_crispasr_reads_word_offsets() {
    let json = r#"{"crispasr":{},"transcription":[{"text":"일단 그러면","offsets":{"from":1040,"to":3040},
        "words":[{"text":"일단","t0":104,"t1":176,"offsets":{"from":1040,"to":1760}},{"text":"그러면","offsets":{"from":2400,"to":3040}}]}]}"#;
    assert_eq!(parse_crispasr(json).unwrap(), vec![w("일단", 1.04, 1.76), w("그러면", 2.4, 3.04)]);
}

#[test]
fn parse_crispasr_handles_silence_and_rejects_bad_shapes() {
    assert_eq!(parse_crispasr(r#"{"transcription":[]}"#).unwrap(), vec![]);
    let seg_only = r#"{"transcription":[{"text":" 안녕 ","offsets":{"from":0,"to":900},"words":[]}]}"#;
    assert_eq!(parse_crispasr(seg_only).unwrap(), vec![w("안녕", 0.0, 0.9)]);
    for bad in ["[]", r#"{"text":"x"}"#, r#"{"transcription":[{"offsets":{}}]}"#,
                r#"{"transcription":[{"text":"x","words":[{"text":"x"}]}]}"#] {
        assert!(parse_crispasr(bad).unwrap_err().to_string().contains("전사 결과 형식 오류"), "{bad}");
    }
    let negative = r#"{"transcription":[{"text":"x","words":[{"text":"x","offsets":{"from":-1,"to":5}}]}]}"#;
    assert!(parse_crispasr(negative).unwrap_err().to_string().contains("타임스탬프"));
}

#[test]
fn read_wav_reads_pcm16_data_chunk() {
    let d = Dir::new();
    let mut bytes = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&[1, 0, 1, 0, 0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0]);
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&16384i16.to_le_bytes());
    bytes.extend_from_slice(&(-32768i16).to_le_bytes());
    fs::write(d.p("a.wav"), bytes).unwrap();
    assert_eq!(read_wav(&d.p("a.wav")).unwrap(), vec![0.5, -1.0]);
}

// ------------------------------------------------ sync

#[test]
fn sync_imports_then_skips_unchanged_audio() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"first");
    let out = d.p("out");
    let fake = Fake::new(vec![Fake::says("안녕하세요")]);

    let first = run_sync(&[audio.clone()], &out, &fake);
    let second = run_sync(&[audio.clone()], &out, &fake);

    assert_eq!(first.imported.len(), 1);
    assert_eq!(second.skipped, vec![audio.to_string_lossy().to_string()]);
    assert_eq!(fake.calls(), 1);
    let text = fs::read_to_string(&first.imported[0]).unwrap();
    assert!(text.contains("안녕하세요"));
    assert!(text.contains("transcriber: \"cohere-transcribe-2\""));
    assert!(text.contains("model: \"model-a.gguf\""));
}

#[test]
fn note_header_tells_whether_speaker_labels_were_computed() {
    let d = Dir::new();
    let out = d.p("out");
    let one = |text: &str| Ok(Recognized { words: vec![w(text, 0.0, 1.0)], turns: vec![Turn { start: 0.0, end: 1.0, speaker: 0 }] });
    let fake = Fake::new(vec![Fake::says("분리 안 함"), one("한 사람"),
        Ok(Recognized { words: vec![w("가.", 0.0, 1.0), w("나.", 2.0, 3.0)],
                        turns: vec![Turn { start: 0.0, end: 1.0, speaker: 0 }, Turn { start: 2.0, end: 3.0, speaker: 1 }] })]);
    let r = run_sync(&[d.audio("a.m4a", b"a"), d.audio("b.m4a", b"b"), d.audio("c.m4a", b"c")], &out, &fake);
    let head = |i: usize| fs::read_to_string(&r.imported[i]).unwrap();
    assert!(head(0).contains("화자 표시를 하지 않았습니다"));
    assert!(head(1).contains("화자는 한 명으로 판단되어"));
    assert!(head(2).contains("「화자 N」은 목소리로 자동 추정한 표시입니다"));
}

#[test]
fn sync_retranscribes_changed_audio_into_same_note() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"first");
    let out = d.p("out");
    let fake = Fake::new(vec![Fake::says("처음"), Fake::says("변경")]);

    let first = run_sync(&[audio.clone()], &out, &fake);
    fs::write(&audio, b"second").unwrap();
    age(&audio);
    let second = run_sync(&[audio.clone()], &out, &fake);

    assert_eq!(first.imported, second.imported);
    assert!(fs::read_to_string(&second.imported[0]).unwrap().contains("변경"));
}

#[test]
fn sync_keeps_note_when_only_engine_changes_and_force_redoes_it() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    let mut fake = Fake::new(vec![Fake::says("첫째"), Fake::says("둘째")]);
    run_sync(&[audio.clone()], &out, &fake);
    fake.model = "model-b.gguf".into();

    let second = run_sync(&[audio.clone()], &out, &fake);
    assert_eq!(second.skipped.len(), 1);
    let forced = sync(&[src(&audio)], &out, &fake, &Options { force: true, ..opts() }).unwrap();
    assert_eq!(fake.calls(), 2);
    let text = fs::read_to_string(&forced.imported[0]).unwrap();
    assert!(text.contains("둘째") && text.contains("model-b.gguf"));
}

#[test]
fn sync_skips_same_audio_from_other_path_or_mac() {
    let d = Dir::new();
    let first = d.audio("other-mac/memo.m4a", b"same");
    let second = d.audio("this-mac/memo copy.m4a", b"same");
    let out = d.p("out");
    let fake = Fake::new(vec![Fake::says("한 번만")]);

    let result = run_sync(&[first, second.clone()], &out, &fake);
    assert_eq!(result.imported.len(), 1);
    assert_eq!(result.skipped, vec![second.to_string_lossy().to_string()]);
    assert_eq!(fake.calls(), 1);
}

#[test]
fn sync_uses_logical_path_for_key_and_source_file_when_staged() {
    let d = Dir::new();
    let staged = d.audio("stage/memo.m4a", b"audio");
    let logical = PathBuf::from("/Users/x/Library/Group Containers/group.com.apple.VoiceMemos.shared/Recordings/memo.m4a");
    let out = d.p("out");
    let fake = Fake::new(vec![Fake::says("스테이징")]);

    let r = sync(&[Source { read: staged, logical: logical.clone() }], &out, &fake, &opts()).unwrap();
    let note = PathBuf::from(&r.imported[0]);
    assert_eq!(note.file_name().unwrap().to_string_lossy(), format!("apple-{}.md", note_key(&logical)));
    assert!(fs::read_to_string(&note).unwrap().contains(&format!("source_file: {}", js(&logical.to_string_lossy()))));
    assert_eq!(r.skipped, Vec::<String>::new());
}

#[test]
fn sync_records_silent_audio_until_it_changes() {
    let d = Dir::new();
    let audio = d.audio("silent.qta", b"hush");
    let out = d.p("out");
    let fake = Fake::new(vec![Ok(Recognized::default()), Fake::says("이제 말함")]);

    let first = run_sync(&[audio.clone()], &out, &fake);
    let second = run_sync(&[audio.clone()], &out, &fake);
    assert_eq!(first.silent.len(), 1);
    assert!(first.errors.is_empty());
    assert_eq!(second.skipped.len(), 1);
    assert_eq!(fake.calls(), 1);

    fs::write(&audio, b"speech").unwrap();
    age(&audio);
    assert_eq!(run_sync(&[audio], &out, &fake).imported.len(), 1);
}

#[test]
fn sync_retries_after_engine_failure_without_poisoning_state() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    let fake = Fake::new(vec![Err(Error::Msg("engine down".into())), Fake::says("복구")]);

    let failed = run_sync(&[audio.clone()], &out, &fake);
    assert_eq!(failed.errors.len(), 1);
    assert!(!out.join(STATE).exists());
    assert_eq!(run_sync(&[audio], &out, &fake).imported.len(), 1);
}

#[test]
fn sync_continues_after_one_file_fails() {
    let d = Dir::new();
    let a = d.audio("a.m4a", b"a");
    let b = d.audio("b.m4a", b"b");
    let fake = Fake::new(vec![Err(Error::Msg("engine failed".into())), Fake::says("둘째 성공")]);

    let r = run_sync(&[a.clone(), b], &d.p("out"), &fake);
    assert_eq!(r.errors[0]["file"], a.to_string_lossy());
    assert_eq!(r.imported.len(), 1);
}

#[test]
fn sync_protects_manually_edited_notes_even_with_force() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    let fake = Fake::new(vec![Fake::says("원본")]);
    let note = PathBuf::from(&run_sync(&[audio.clone()], &out, &fake).imported[0]);
    fs::write(&note, fs::read_to_string(&note).unwrap() + "\nmanual edit\n").unwrap();

    let r = sync(&[src(&audio)], &out, &fake, &Options { force: true, ..opts() }).unwrap();
    assert!(r.imported.is_empty());
    assert!(r.errors[0]["error"].contains("수동 수정"));
    assert!(fs::read_to_string(&note).unwrap().contains("manual edit"));
}

#[test]
fn sync_protects_note_edited_during_transcription() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"first");
    let out = d.p("out");
    let fake = Fake::new(vec![Fake::says("원본")]);
    let note = PathBuf::from(&run_sync(&[audio.clone()], &out, &fake).imported[0]);
    fs::write(&audio, b"second").unwrap();
    age(&audio);

    let n = note.clone();
    let mut fake2 = Fake::new(vec![Fake::says("새 전사")]);
    fake2.hook = Some(Box::new(move || fs::write(&n, fs::read_to_string(&n).unwrap() + "\nmid-flight edit\n").unwrap()));
    let r = run_sync(&[audio], &out, &fake2);

    assert!(r.errors[0]["error"].contains("전사 중 기존 노트가 수정"));
    let text = fs::read_to_string(&note).unwrap();
    assert!(text.contains("원본") && text.contains("mid-flight edit") && !text.contains("새 전사"));
}

#[test]
fn sync_defers_empty_and_unsettled_files() {
    let d = Dir::new();
    let empty = d.audio("empty.m4a", b"");
    let fresh = d.p("fresh.m4a");
    fs::write(&fresh, b"audio").unwrap();
    let fake = Fake::new(vec![]);

    let opt = Options { settle: Duration::from_secs(60), ..opts() };
    let r = sync(&[src(&empty), src(&fresh)], &d.p("out"), &fake, &opt).unwrap();
    assert_eq!(r.errors.len(), 2);
    assert!(r.errors.iter().all(|e| e["error"].contains("빈 파일")));
    assert_eq!(fake.calls(), 0);
}

#[test]
fn sync_rejects_corrupt_state_without_resetting_it() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join(STATE), r#"{"version": 2, "items": {}}"#).unwrap();

    let e = sync(&[src(&audio)], &out, &Fake::new(vec![]), &opts()).unwrap_err();
    assert!(e.to_string().contains("처리 이력 형식 오류"));
    assert!(fs::read_to_string(out.join(STATE)).unwrap().contains("\"version\": 2"));
}

#[test]
fn sync_reads_state_written_by_python_importer() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    fs::create_dir_all(&out).unwrap();
    let key = note_key(&audio);
    let note = out.join(format!("apple-{key}.md"));
    fs::write(&note, "old whisper note\n").unwrap();
    let state = format!(r#"{{"version": 1, "items": {{"{key}": {{"sha256": "{}", "engine": "/m/ggml-small.bin:1:2:ko", "note": "apple-{key}.md", "note_sha256": "{}"}}}}, "silent": {{}}}}"#,
        hex_sha256(b"x"), digest(&note).unwrap());
    fs::write(out.join(STATE), state).unwrap();

    let r = run_sync(&[audio], &out, &Fake::new(vec![]));
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(fs::read_to_string(&note).unwrap(), "old whisper note\n");
}

#[test]
fn sync_lock_prevents_concurrent_runs() {
    let d = Dir::new();
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    fs::create_dir_all(&out).unwrap();
    let _held = Lock::take(&fs::canonicalize(&out).unwrap()).unwrap();
    let e = sync(&[src(&audio)], &out, &Fake::new(vec![]), &opts()).unwrap_err();
    assert!(e.to_string().contains("이미 실행 중"));
}

// ------------------------------------------------ summaries

fn imported(d: &Dir) -> (PathBuf, PathBuf, PathBuf) {
    let audio = d.audio("memo.m4a", b"x");
    let out = d.p("out");
    let note = PathBuf::from(&run_sync(&[audio.clone()], &out, &Fake::new(vec![Fake::says("회의를 시작합니다.")])).imported[0]);
    (audio, fs::canonicalize(out).unwrap(), note)
}

#[test]
fn pending_lists_current_engine_notes_without_summary() {
    let d = Dir::new();
    let (_, out, note) = imported(&d);
    let name = note.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(pending_summaries(&out).unwrap(), vec![name.clone()]);
    add_summary(&out, &name, "- 회의 시작").unwrap();
    assert!(pending_summaries(&out).unwrap().is_empty());
}

#[test]
fn pending_skips_old_engine_notes_kept_as_is() {
    let d = Dir::new();
    let (_, out, note) = imported(&d);
    let text = fs::read_to_string(&note).unwrap().replace("\"cohere-transcribe-2\"", "\"whisper.cpp\"");
    fs::write(&note, text).unwrap();
    assert!(pending_summaries(&out).unwrap().is_empty());
}

#[test]
fn add_summary_goes_above_transcript_and_note_stays_owned() {
    let d = Dir::new();
    let (audio, out, note) = imported(&d);
    let name = note.file_name().unwrap().to_string_lossy().to_string();
    add_summary(&out, &name, "- 결정: 다섯 자리 배정").unwrap();
    let text = fs::read_to_string(&note).unwrap();
    assert!(text.find(SUMMARY).unwrap() < text.find(TRANSCRIPT).unwrap());

    let again = run_sync(&[audio], &out, &Fake::new(vec![]));
    assert!(again.errors.is_empty());
    assert_eq!(again.skipped.len(), 1);
}

#[test]
fn add_summary_replaces_previous_summary() {
    let d = Dir::new();
    let (_, out, note) = imported(&d);
    let name = note.file_name().unwrap().to_string_lossy().to_string();
    add_summary(&out, &name, "- 첫 요약").unwrap();
    add_summary(&out, &name, "- 다시 쓴 요약").unwrap();
    let text = fs::read_to_string(&note).unwrap();
    assert_eq!(text.matches(SUMMARY).count(), 1);
    assert!(!text.contains("첫 요약") && text.contains("다시 쓴 요약"));
}

#[test]
fn add_summary_refuses_edited_or_unknown_notes() {
    let d = Dir::new();
    let (_, out, note) = imported(&d);
    let name = note.file_name().unwrap().to_string_lossy().to_string();
    fs::write(&note, fs::read_to_string(&note).unwrap() + "\nmanual\n").unwrap();
    assert!(add_summary(&out, &name, "- s").unwrap_err().to_string().contains("수동 수정"));
    assert!(add_summary(&out, "apple-000000000000000000000000.md", "- s").unwrap_err().to_string().contains("처리 이력에 없는 노트"));
}
