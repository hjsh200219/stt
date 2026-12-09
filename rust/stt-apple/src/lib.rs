//! Apple Voice Memos / exported audio -> local Cohere Transcribe 2 (CrispASR) -> Markdown vault.
//!
//! Read-only on the recordings. No iCloud API, login or remote transcription: CrispASR and
//! sherpa-onnx run on this Mac. File dates are NOT recording dates.
//!
//! cron cannot read the Voice Memos folder with a third-party binary (TCC, measured
//! 2026-12-09), so `scripts/stt-apple-sync.sh` clones new recordings with `/bin/cp -c -p`
//! into a private staging folder and passes `--source-root` so that note keys and
//! `source_file` stay those of the original recording.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

pub const TRANSCRIBER: &str = "cohere-transcribe-2";
pub const AUDIO: &[&str] = &["m4a", "qta", "wav", "mp3", "aac", "aiff", "aif", "flac", "caf"];
/// Characters before a sentence end may close a transcript line.
pub const MIN_LINE: usize = 15;
pub const SUMMARY: &str = "## 요약";
pub const TRANSCRIPT: &str = "## 전사";
const STATE: &str = ".apple-stt-state.json";
const LOCK: &str = ".apple-stt.lock";

#[derive(Debug, PartialEq)]
pub enum Error {
    Msg(String),
    /// The engine heard nothing: remembered per audio hash so it is not retried every run.
    NoSpeech,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Msg(m) => f.write_str(m),
            Error::NoSpeech => f.write_str("인식된 음성이 없습니다"),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Msg(e.to_string())
    }
}

pub type R<T> = Result<T, Error>;

fn err<T>(m: impl Into<String>) -> R<T> {
    Err(Error::Msg(m.into()))
}

// ---------------------------------------------------------------- discovery

pub fn library_roots(home: &Path) -> Vec<PathBuf> {
    [
        "Library/Group Containers/group.com.apple.VoiceMemos.shared/Recordings",
        "Library/Containers/com.apple.VoiceMemos/Data/Library/Application Support/Recordings",
        "Library/Application Support/com.apple.voicememos/Recordings",
    ]
    .iter()
    .map(|p| home.join(p))
    .collect()
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> R<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let kind = entry.file_type()?;
        if hidden(&name) || kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            let lower = name.to_lowercase();
            if !lower.contains("deleted") && !lower.contains("trash") {
                walk(&path, out)?;
            }
        } else if is_audio(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// Audio files under the roots, sorted and de-duplicated by real path.
pub fn discover(roots: &[PathBuf], explicit: bool) -> R<Vec<PathBuf>> {
    let mut files = Vec::new();
    for root in roots {
        let meta = match fs::symlink_metadata(root) {
            Ok(m) => m,
            Err(_) if !explicit => continue,
            Err(_) => return err(format!("입력 경로 없음: {}", root.display())),
        };
        if meta.file_type().is_symlink() {
            return err(format!("심볼릭 링크 입력은 실제 경로로 지정하세요: {}", root.display()));
        }
        if meta.is_file() {
            if !is_audio(root) {
                let ext = root.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
                return err(format!("지원하지 않는 음성 형식: .{ext}"));
            }
            files.push(root.clone());
        } else {
            walk(root, &mut files)?;
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut unique = Vec::new();
    for f in files {
        let real = fs::canonicalize(&f)?;
        if seen.insert(real.clone()) {
            unique.push(real);
        }
    }
    unique.sort();
    Ok(unique)
}

// ---------------------------------------------------------------- files

pub fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn digest(path: &Path) -> R<String> {
    let mut h = Sha256::new();
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn atomic_write(path: &Path, text: &str) -> R<()> {
    let dir = path.parent().ok_or_else(|| Error::Msg("출력 폴더 없음".into()))?;
    let mut tmp = tempfile::Builder::new().prefix(".stt-").tempfile_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| Error::Msg(e.to_string()))?;
    Ok(())
}

/// Note key: same as the Python importer (sha256 of the original path, 24 hex chars).
pub fn note_key(logical: &Path) -> String {
    hex_sha256(logical.to_string_lossy().as_bytes())[..24].to_string()
}

/// Holds the flock for as long as it lives.
struct Lock {
    _file: File,
}

impl Lock {
    fn take(out: &Path) -> R<Lock> {
        let f = OpenOptions::new().create(true).append(true).open(out.join(LOCK))?;
        let rc = unsafe { libc::flock(std::os::unix::io::AsRawFd::as_raw_fd(&f), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return err("동일 출력 폴더의 동기화가 이미 실행 중입니다");
        }
        Ok(Lock { _file: f })
    }
}

// ---------------------------------------------------------------- state

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub sha256: String,
    pub engine: String,
    pub note: String,
    pub note_sha256: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct State {
    pub version: u32,
    pub items: BTreeMap<String, Entry>,
    #[serde(default)]
    pub silent: BTreeMap<String, String>,
}

pub fn load_state(path: &Path) -> R<State> {
    if !path.exists() {
        return Ok(State { version: 1, items: BTreeMap::new(), silent: BTreeMap::new() });
    }
    let state: State = serde_json::from_str(&fs::read_to_string(path)?)
        .map_err(|_| Error::Msg("처리 이력 형식 오류; 자동 초기화하지 않습니다".into()))?;
    if state.version != 1 {
        return err("처리 이력 형식 오류; 자동 초기화하지 않습니다");
    }
    for (key, entry) in &state.items {
        let ok_key = key.len() == 24 && key.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if !ok_key || entry.note != format!("apple-{key}.md") {
            return err("처리 이력 노트 경로 오류");
        }
    }
    Ok(state)
}

fn save_state(path: &Path, state: &State) -> R<()> {
    let text = serde_json::to_string_pretty(state).map_err(|e| Error::Msg(e.to_string()))?;
    atomic_write(path, &(text + "\n"))
}

// ---------------------------------------------------------------- recognition -> lines

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub start: f64,
    pub end: f64,
    pub speaker: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recognized {
    pub words: Vec<Word>,
    /// Diarized speaker turns; empty when diarization is off or found one voice.
    pub turns: Vec<Turn>,
}

fn speaker_at(turns: &[Turn], start: f64, end: f64) -> i32 {
    let mut overlap: BTreeMap<i32, f64> = BTreeMap::new();
    for t in turns {
        let o = end.min(t.end) - start.max(t.start);
        if o > 0.0 {
            *overlap.entry(t.speaker).or_default() += o;
        }
    }
    if let Some((s, _)) = overlap.iter().max_by(|a, b| a.1.total_cmp(b.1)) {
        return *s;
    }
    let gap = |t: &Turn| (t.start - end).abs().min((t.end - start).abs());
    turns.iter().min_by(|a, b| gap(a).total_cmp(&gap(b))).map(|t| t.speaker).unwrap_or(0)
}

/// Sentence lines `(ms, text)` timed by their first word. With two or more diarized speakers each
/// sentence gets the speaker that overlaps it most (measured better than per-word labels, which
/// flicker), a line ends where the speaker changes and starts with `**화자 N**` (order of appearance).
pub fn lines(rec: &Recognized) -> R<Vec<(u64, String)>> {
    // 1. sentences: (start, end, words)
    let mut sentences: Vec<(f64, f64, Vec<&str>)> = Vec::new();
    let mut open = false;
    for word in &rec.words {
        let text = word.text.trim();
        if text.is_empty() {
            continue;
        }
        if word.start < 0.0 {
            return err("전사 타임스탬프 오류");
        }
        if !open {
            sentences.push((word.start, word.end, Vec::new()));
            open = true;
        }
        let s = sentences.last_mut().unwrap();
        s.1 = s.1.max(word.end);
        s.2.push(text);
        if text.ends_with(['.', '?', '!']) {
            open = false;
        }
    }
    if sentences.is_empty() {
        return Err(Error::NoSpeech);
    }
    // 2. speaker per sentence, named in order of appearance
    let distinct: std::collections::BTreeSet<i32> = rec.turns.iter().map(|t| t.speaker).collect();
    let mut names: BTreeMap<i32, usize> = BTreeMap::new();
    let who: Vec<Option<usize>> = sentences.iter().map(|(a, b, _)| {
        (distinct.len() >= 2).then(|| {
            let s = speaker_at(&rec.turns, *a, b.max(a + 0.01));
            let n = names.len() + 1;
            *names.entry(s).or_insert(n)
        })
    }).collect();
    // 3. join sentences into lines of at least MIN_LINE chars, never across a speaker change
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut start = 0.0;
    let mut speaker = None;
    for ((a, _, words), w) in sentences.iter().zip(who) {
        if !current.is_empty() && w != speaker {
            out.push(line(start, speaker, &current));
            current.clear();
        }
        if current.is_empty() {
            start = *a;
            speaker = w;
        }
        current.extend(words.iter().copied());
        let joined_len = current.iter().map(|x| x.chars().count()).sum::<usize>() + current.len() - 1; // with spaces
        if joined_len >= MIN_LINE {
            out.push(line(start, speaker, &current));
            current.clear();
        }
    }
    if !current.is_empty() {
        out.push(line(start, speaker, &current));
    }
    Ok(out)
}

fn line(start: f64, speaker: Option<usize>, words: &[&str]) -> (u64, String) {
    let text = words.join(" ");
    let text = match speaker {
        Some(n) => format!("**화자 {n}** {text}"),
        None => text,
    };
    ((start * 1000.0).round() as u64, text)
}

// ---------------------------------------------------------------- engine

pub trait Engine {
    fn recognize(&self, audio: &Path, work: &Path) -> R<Recognized>;
    /// Recorded in notes and in the state signature.
    fn model_name(&self) -> String;
}

/// Run a command quietly with a timeout. Engine logs may contain transcript text: never echo them.
pub fn run(cmd: &mut Command, timeout: Duration) -> R<()> {
    let name = Path::new(cmd.get_program()).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        .map_err(|e| Error::Msg(format!("{name} 실행 실패: {e}")))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            return err(format!("{name} 실패 (종료 코드 {}); 원본·기존 노트 유지", status.code().unwrap_or(-1)));
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return err(format!("{name} 시간 초과; 원본·기존 노트 유지"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Words from CrispASR `-oj -ojf` output (offsets in ms).
pub fn parse_crispasr(json: &str) -> R<Vec<Word>> {
    let bad = || Error::Msg("전사 결과 형식 오류".into());
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| bad())?;
    let segments = v.get("transcription").and_then(|t| t.as_array()).ok_or_else(bad)?;
    let ms = |o: &serde_json::Value, k: &str| o.get("offsets").and_then(|x| x.get(k)).and_then(|x| x.as_f64());
    let mut words = Vec::new();
    for seg in segments {
        let text = seg.get("text").and_then(|t| t.as_str()).ok_or_else(bad)?;
        let seg_words = seg.get("words").and_then(|w| w.as_array()).cloned().unwrap_or_default();
        if seg_words.is_empty() {
            if !text.trim().is_empty() {
                let (a, b) = (ms(seg, "from").ok_or_else(bad)?, ms(seg, "to").ok_or_else(bad)?);
                words.push(Word { text: text.trim().into(), start: a / 1000.0, end: b / 1000.0 });
            }
            continue;
        }
        for w in seg_words {
            let t = w.get("text").and_then(|t| t.as_str()).ok_or_else(bad)?;
            let (a, b) = (ms(&w, "from").ok_or_else(bad)?, ms(&w, "to").ok_or_else(bad)?);
            if a < 0.0 {
                return err("전사 타임스탬프 오류");
            }
            words.push(Word { text: t.into(), start: a / 1000.0, end: b / 1000.0 });
        }
    }
    Ok(words)
}

pub struct Diarizer {
    pub segmentation: PathBuf,
    pub embedding: PathBuf,
    pub threshold: f32,
}

impl Diarizer {
    pub fn turns(&self, samples: &[f32]) -> R<Vec<Turn>> {
        use sherpa_onnx::*;
        let mut config = OfflineSpeakerDiarizationConfig::default();
        config.segmentation.pyannote.model = Some(self.segmentation.to_string_lossy().into());
        // 0.5 instead of the default 0.1: 5x fewer embedding windows; with CAM++ it was 2-3x faster and kept a
        // monologue at one voice where 0.1 split it in two (README 「화자 표시 측정」).
        config.segmentation.pyannote.window_shift_ratio = 0.5;
        config.segmentation.num_threads = 4;
        config.embedding.model = Some(self.embedding.to_string_lossy().into());
        config.embedding.num_threads = 4;
        config.clustering.num_clusters = -1;
        config.clustering.threshold = self.threshold;
        config.min_duration_on = 0.2;
        config.min_duration_off = 0.3;
        let d = OfflineSpeakerDiarization::create(&config).ok_or_else(|| Error::Msg("화자 분리 모델을 열 수 없습니다".into()))?;
        let result = d.process(samples).ok_or_else(|| Error::Msg("화자 분리 실패".into()))?;
        Ok(result.sort_by_start_time().into_iter()
            .map(|s| Turn { start: s.start as f64, end: s.end as f64, speaker: s.speaker }).collect())
    }
}

/// 16 kHz mono s16 WAV (as written by ffmpeg) -> f32 samples.
pub fn read_wav(path: &Path) -> R<Vec<f32>> {
    let bytes = fs::read(path)?;
    let bad = || Error::Msg("WAV 형식 오류".into());
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad());
    }
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let size = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = i + 8;
        if id == b"data" {
            let end = (body + size).min(bytes.len());
            return Ok(bytes[body..end].as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c) as f32 / 32768.0).collect());
        }
        i = body + size + (size & 1);
    }
    Err(bad())
}

pub struct CrispEngine {
    pub crispasr: PathBuf,
    pub model: PathBuf,
    pub language: String,
    pub mode: String,
    pub timeout: Duration,
    pub diarizer: Option<Diarizer>,
}

impl Engine for CrispEngine {
    fn recognize(&self, audio: &Path, work: &Path) -> R<Recognized> {
        let wav = work.join("audio.wav");
        run(Command::new("ffmpeg").args(["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe", "-i"])
            .arg(audio).args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"]).arg(&wav), self.timeout)?;
        let out = work.join("result");
        run(Command::new(&self.crispasr).args(["--backend", "cohere_v2", "-m"]).arg(&self.model)
            .arg("-f").arg(&wav).args(["-l", &self.language, "--transcript-mode", &self.mode, "-oj", "-ojf", "-np", "-of"])
            .arg(&out), self.timeout)?;
        let words = parse_crispasr(&fs::read_to_string(out.with_extension("json"))?)?;
        let turns = match &self.diarizer {
            Some(d) if !words.is_empty() => d.turns(&read_wav(&wav)?)?,
            _ => Vec::new(),
        };
        Ok(Recognized { words, turns })
    }

    fn model_name(&self) -> String {
        self.model.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    }
}

// ---------------------------------------------------------------- notes

fn iso(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

/// `speakers`: None when diarization did not run (off or models missing), else the number of voices found.
pub fn render(logical: &Path, read: &Path, sha: &str, lines: &[(u64, String)], model: &str, language: &str, speakers: Option<usize>) -> R<String> {
    let title = logical.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let modified = iso(fs::metadata(read)?.modified()?);
    let fields = [
        ("title", title.clone()), ("type", "apple-voice-memo".into()), ("source", "local-audio".into()),
        ("source_file", logical.to_string_lossy().to_string()), ("audio_sha256", sha.into()),
        ("file_modified_at", modified), ("imported_at", iso(SystemTime::now())),
        ("transcriber", TRANSCRIBER.into()), ("model", model.into()), ("language", language.into()),
    ];
    let mut s = String::from("---\n");
    for (k, v) in fields {
        s += &format!("{k}: {}\n", js(&v));
    }
    s += &format!("---\n\n# {}\n\n", title.replace(['\n', '\r'], " "));
    s += "> 로컬 자동 전사입니다. 이름·숫자는 원음과 대조하세요.";
    s += match speakers {
        None => " 화자 표시를 하지 않았습니다(화자 분리 꺼짐).\n",
        Some(n) if n < 2 => " 화자는 한 명으로 판단되어 표시하지 않았습니다.\n",
        Some(_) => " 「화자 N」은 목소리로 자동 추정한 표시입니다.\n",
    };
    s += "> 제목은 파일명 기준이며 파일 수정 시각은 실제 녹음일과 다를 수 있습니다.\n\n## 전사\n\n";
    for (ms, text) in lines {
        let sec = ms / 1000;
        s += &format!("- `{:02}:{:02}:{:02}` {text}\n", sec / 3600, sec / 60 % 60, sec % 60);
    }
    Ok(s)
}

// ---------------------------------------------------------------- sync

/// A recording to import: `read` is where the bytes are (staging clone or original),
/// `logical` is the original path used for the note key and `source_file`.
#[derive(Clone, Debug)]
pub struct Source {
    pub read: PathBuf,
    pub logical: PathBuf,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Report {
    pub imported: Vec<String>,
    pub skipped: Vec<String>,
    pub silent: Vec<String>,
    pub errors: Vec<BTreeMap<String, String>>,
}

pub struct Options {
    pub language: String,
    pub mode: String,
    pub settle: Duration,
    pub force: bool,
}

fn stat(path: &Path) -> R<(u64, SystemTime)> {
    let m = fs::metadata(path)?;
    Ok((m.len(), m.modified()?))
}

pub fn sync(sources: &[Source], out: &Path, engine: &dyn Engine, opt: &Options) -> R<Report> {
    fs::create_dir_all(out)?;
    let out = fs::canonicalize(out)?;
    let signature = format!("{TRANSCRIBER}:{}:{}:{}", engine.model_name(), opt.language, opt.mode);
    let mut report = Report::default();
    let _lock = Lock::take(&out)?;
    let state_path = out.join(STATE);
    let mut state = load_state(&state_path)?;
    for src in sources {
        let shown = src.logical.to_string_lossy().to_string();
        match import_one(src, &out, engine, opt, &signature, &mut state, &state_path) {
            Ok(Outcome::Imported(note)) => report.imported.push(note),
            Ok(Outcome::Skipped) => report.skipped.push(shown),
            Ok(Outcome::Silent) => report.silent.push(shown),
            Err(e) => report.errors.push(BTreeMap::from([("file".into(), shown), ("error".into(), e.to_string())])),
        }
    }
    Ok(report)
}

enum Outcome {
    Imported(String),
    Skipped,
    Silent,
}

fn import_one(src: &Source, out: &Path, engine: &dyn Engine, opt: &Options, signature: &str, state: &mut State, state_path: &Path) -> R<Outcome> {
    let before = stat(&src.read)?;
    let age = SystemTime::now().duration_since(before.1).unwrap_or_default();
    if before.0 == 0 || age < opt.settle {
        return err("빈 파일 또는 녹음·동기화 중일 수 있어 보류합니다");
    }
    let key = note_key(&src.logical);
    let note = out.join(format!("apple-{key}.md"));
    let old = state.items.get(&key).cloned();
    let owned = |old: &Option<Entry>| -> R<bool> {
        Ok(match old { Some(e) => digest(&note)? == e.note_sha256, None => false })
    };
    if note.exists() && !owned(&old)? {
        return err("기존 노트가 수동 수정되었거나 이력이 없어 덮어쓰지 않습니다");
    }
    let work = tempfile::Builder::new().prefix("stt-apple-").tempdir()?;
    let ext = src.read.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let snapshot = work.path().join(format!("source.{ext}"));
    fs::copy(&src.read, &snapshot)?;
    let sha = digest(&snapshot)?;
    if stat(&src.read)? != before {
        return err("복사 중 원본이 변경되어 보류합니다");
    }
    if !opt.force {
        if state.silent.get(&key) == Some(&sha) {
            return Ok(Outcome::Skipped);
        }
        // Same audio keeps its note even if the engine changed: old notes stay unless --force.
        if old.as_ref().map(|e| e.sha256 == sha).unwrap_or(false) && note.exists() {
            return Ok(Outcome::Skipped);
        }
        // Identical audio under another path (other export or another Mac) already has a note here.
        if state.items.iter().any(|(k, e)| k != &key && e.sha256 == sha && out.join(&e.note).is_file()) {
            return Ok(Outcome::Skipped);
        }
    }
    let recognized = engine.recognize(&snapshot, work.path())?;
    let lines = match lines(&recognized) {
        Err(Error::NoSpeech) => {
            state.silent.insert(key, sha);
            save_state(state_path, state)?;
            return Ok(Outcome::Silent);
        }
        other => other?,
    };
    if stat(&src.read)? != before {
        return err("전사 중 원본이 변경되어 보류합니다");
    }
    if note.exists() && !owned(&old)? {
        return err("전사 중 기존 노트가 수정되어 덮어쓰지 않습니다");
    }
    let speakers = (!recognized.turns.is_empty())
        .then(|| recognized.turns.iter().map(|t| t.speaker).collect::<std::collections::BTreeSet<_>>().len());
    atomic_write(&note, &render(&src.logical, &src.read, &sha, &lines, &engine.model_name(), &opt.language, speakers)?)?;
    state.silent.remove(&key);
    state.items.insert(key.clone(), Entry { sha256: sha, engine: signature.into(), note: format!("apple-{key}.md"), note_sha256: digest(&note)? });
    save_state(state_path, state)?;
    Ok(Outcome::Imported(note.to_string_lossy().to_string()))
}

// ---------------------------------------------------------------- summaries (written by Claude)

/// Notes made by the current engine that have no summary yet. Older (Whisper) notes stay as they are.
pub fn pending_summaries(out: &Path) -> R<Vec<String>> {
    let state_path = out.join(STATE);
    if !state_path.exists() {
        return Ok(Vec::new());
    }
    let engine = format!("transcriber: {}", js(TRANSCRIBER));
    let mut names = Vec::new();
    for entry in load_state(&state_path)?.items.values() {
        if let Ok(text) = fs::read_to_string(out.join(&entry.note)) {
            if text.contains(&engine) && !text.contains(&format!("{SUMMARY}\n")) {
                names.push(entry.note.clone());
            }
        }
    }
    names.sort();
    Ok(names)
}

/// Put (or replace) the summary above the transcript and keep the note owned by this tool.
pub fn add_summary(out: &Path, note_name: &str, summary: &str) -> R<()> {
    let out = fs::canonicalize(out)?;
    let _lock = Lock::take(&out)?;
    let state_path = out.join(STATE);
    let mut state = load_state(&state_path)?;
    let note = out.join(note_name);
    let Some(entry) = state.items.values_mut().find(|e| e.note == note_name).filter(|_| note.is_file()) else {
        return err(format!("처리 이력에 없는 노트: {note_name}"));
    };
    if digest(&note)? != entry.note_sha256 {
        return err("노트가 수동 수정되어 요약을 넣지 않습니다");
    }
    let text = fs::read_to_string(&note)?;
    let marker = format!("{TRANSCRIPT}\n");
    let Some(at) = text.find(&marker) else { return err("전사 절이 없는 노트입니다") };
    let head = text[..at].split(&format!("{SUMMARY}\n")).next().unwrap_or("").trim_end_matches('\n');
    let new = format!("{head}\n\n{SUMMARY}\n\n{}\n\n{}", summary.trim(), &text[at..]);
    atomic_write(&note, &new)?;
    entry.note_sha256 = digest(&note)?;
    save_state(&state_path, &state)
}

#[cfg(test)]
mod tests;
