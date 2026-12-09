//! stt-apple — Apple 음성 메모 → 로컬 Cohere Transcribe 2 전사(+화자 표시) → Markdown vault.
//!
//! 명령: list | import | doctor | pending | summary. 설치·옵션은 SHC/stt README 「Apple 음성 메모」.

use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use stt_apple::*;

const USAGE: &str = "usage: stt-apple <list|import|doctor|pending|summary> [--file F | --input-dir D [--source-root R]] [--all]
  [--out DIR] [--model GGUF] [--crispasr BIN] [--language ko|auto|..] [--mode clean|verbatim]
  [--no-diarize] [--speaker-threshold 0.9] [--timeout SEC] [--settle-seconds SEC] [--force] [--brief]
  summary: --note apple-<id>.md --text-file SUMMARY.md";

/// Clustering threshold for speaker embeddings (sherpa-onnx FastClustering, CAM++ model).
/// 2026-12-09 measurements (README 「화자 표시」): 0.7·0.8 split a 10-min monologue into 3-5
/// speakers; 0.9 keeps it at one and finds 3 in a 16-min meeting.
const SPEAKER_THRESHOLD: f32 = 0.9;

struct Args {
    command: String,
    file: Option<PathBuf>,
    input_dir: Option<PathBuf>,
    source_root: Option<PathBuf>,
    all: bool,
    out: PathBuf,
    model: PathBuf,
    crispasr: PathBuf,
    language: String,
    mode: String,
    diarize: bool,
    threshold: f32,
    timeout: u64,
    settle: u64,
    force: bool,
    brief: bool,
    note: Option<String>,
    text_file: Option<PathBuf>,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

fn share() -> PathBuf {
    home().join(".local/share/stt")
}

fn env_path(name: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or(default)
}

fn parse() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let command = it.next().ok_or(USAGE)?;
    if !["list", "import", "doctor", "pending", "summary"].contains(&command.as_str()) {
        return Err(USAGE.into());
    }
    let mut a = Args {
        command,
        file: None,
        input_dir: None,
        source_root: None,
        all: false,
        out: env_path("APPLE_STT_OUT", home().join(".stt/apple/notes")),
        model: env_path("APPLE_STT_MODEL", share().join("models/cohere-transcribe-2-q5_k.gguf")),
        crispasr: env_path("APPLE_STT_CRISPASR", share().join("bin/crispasr-0.8.57/crispasr")),
        language: "ko".into(),
        mode: "clean".into(),
        diarize: true,
        threshold: SPEAKER_THRESHOLD,
        timeout: 7200,
        settle: 60,
        force: false,
        brief: false,
        note: None,
        text_file: None,
    };
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} 값이 필요합니다"));
        match flag.as_str() {
            "--file" => a.file = Some(value()?.into()),
            "--input-dir" => a.input_dir = Some(value()?.into()),
            "--source-root" => a.source_root = Some(value()?.into()),
            "--all" => a.all = true,
            "--out" => a.out = value()?.into(),
            "--model" => a.model = value()?.into(),
            "--crispasr" => a.crispasr = value()?.into(),
            "--language" => a.language = value()?,
            "--mode" => {
                a.mode = value()?;
                if a.mode != "clean" && a.mode != "verbatim" {
                    return Err("--mode 는 clean 또는 verbatim".into());
                }
            }
            "--no-diarize" => a.diarize = false,
            "--speaker-threshold" => a.threshold = value()?.parse().map_err(|_| "--speaker-threshold 는 숫자")?,
            "--timeout" => a.timeout = value()?.parse().map_err(|_| "--timeout 은 양의 정수")?,
            "--settle-seconds" => a.settle = value()?.parse().map_err(|_| "--settle-seconds 는 0 이상 정수")?,
            "--force" => a.force = true,
            "--brief" => a.brief = true,
            "--note" => a.note = Some(value()?),
            "--text-file" => a.text_file = Some(value()?.into()),
            _ => return Err(format!("알 수 없는 옵션 {flag}\n{USAGE}")),
        }
    }
    if a.file.is_some() && a.input_dir.is_some() {
        return Err("--file 과 --input-dir 은 함께 쓸 수 없습니다".into());
    }
    if a.source_root.is_some() && a.input_dir.is_none() {
        return Err("--source-root 는 --input-dir 과 함께 씁니다".into());
    }
    if a.timeout == 0 {
        return Err("--timeout 은 0보다 커야 합니다".into());
    }
    Ok(a)
}

fn which(tool: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_str()?.split(':').map(|d| Path::new(d).join(tool)).find(|p| p.is_file())
}

fn diarizer(a: &Args) -> Option<Diarizer> {
    let models = share().join("models");
    let d = Diarizer {
        segmentation: models.join("pyannote-segmentation-3-0.onnx"),
        embedding: models.join("campplus-3dspeaker-16k.onnx"),
        threshold: a.threshold,
    };
    (a.diarize && d.segmentation.is_file() && d.embedding.is_file()).then_some(d)
}

/// Sources with their logical (original) paths. With --source-root the files under --input-dir
/// are staging clones of the recordings under the root.
fn sources(a: &Args) -> Result<Vec<Source>, Error> {
    let explicit_env = std::env::var_os("APPLE_STT_INPUT").map(PathBuf::from);
    let explicit = a.file.clone().or_else(|| a.input_dir.clone()).or(explicit_env);
    let roots = match &explicit {
        Some(p) => vec![p.clone()],
        None => library_roots(&home()),
    };
    let files = discover(&roots, explicit.is_some())?;
    let base = a.input_dir.as_ref().map(std::fs::canonicalize).transpose()?;
    Ok(files.into_iter().map(|read| {
        let logical = match (&a.source_root, &base) {
            (Some(root), Some(base)) => read.strip_prefix(base).map(|rel| root.join(rel)).unwrap_or_else(|_| read.clone()),
            _ => read.clone(),
        };
        Source { read, logical }
    }).collect())
}

fn print(v: &impl serde::Serialize) {
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

fn real_main() -> Result<i32, String> {
    let a = parse()?;
    let e = |e: Error| e.to_string();
    match a.command.as_str() {
        "pending" => {
            print(&pending_summaries(&a.out).map_err(e)?);
            return Ok(0);
        }
        "summary" => {
            let (Some(note), Some(file)) = (&a.note, &a.text_file) else {
                return Err("summary 는 --note 와 --text-file 을 지정하세요".into());
            };
            let text = std::fs::read_to_string(file).map_err(|x| x.to_string())?;
            add_summary(&a.out, note, &text).map_err(e)?;
            print(&json!({ "summarized": note }));
            return Ok(0);
        }
        _ => {}
    }
    if a.command == "doctor" {
        let (count, source_error) = match sources(&a) {
            Ok(s) => (s.len(), None),
            Err(x) => (0, Some(x.to_string())),
        };
        let d = diarizer(&a);
        let report = json!({
            "ffmpeg": which("ffmpeg"), "engine": TRANSCRIBER, "crispasr": a.crispasr, "crispasr_exists": a.crispasr.is_file(),
            "model": a.model, "model_exists": a.model.is_file(), "speaker_labels": d.is_some(),
            "recording_count": count, "source_error": source_error, "out": a.out, "transcription": "local-only",
        });
        print(&report);
        let ok = which("ffmpeg").is_some() && a.crispasr.is_file() && a.model.is_file() && count > 0;
        return Ok(if ok { 0 } else { 1 });
    }
    let files = sources(&a).map_err(e)?;
    if files.is_empty() {
        return Err("녹음 파일 없음. Mac 음성 메모의 iCloud 동기화/다운로드를 확인하거나 --file / --input-dir로 내보낸 파일을 지정하세요. 권한 오류라면 실행 앱의 파일 접근 권한을 확인하세요.".into());
    }
    if a.command == "list" {
        let rows: Vec<_> = files.iter().map(|s| json!({
            "file": s.logical, "title": s.logical.file_stem().map(|x| x.to_string_lossy().to_string()),
            "bytes": std::fs::metadata(&s.read).map(|m| m.len()).unwrap_or(0),
        })).collect();
        print(&rows);
        return Ok(0);
    }
    if !a.all && a.file.is_none() {
        return Err("import는 --all 또는 --file을 명시하세요".into());
    }
    if which("ffmpeg").is_none() {
        return Err("ffmpeg 설치 필요; doctor로 확인하세요".into());
    }
    if !a.crispasr.is_file() || !a.model.is_file() {
        return Err(format!("전사 엔진 없음: {} / {}; README의 최초 설치 안내를 확인하세요", a.crispasr.display(), a.model.display()));
    }
    let engine = CrispEngine {
        crispasr: a.crispasr.clone(),
        model: a.model.clone(),
        language: a.language.clone(),
        mode: a.mode.clone(),
        timeout: Duration::from_secs(a.timeout),
        diarizer: diarizer(&a),
    };
    let opt = Options { language: a.language.clone(), mode: a.mode.clone(), settle: Duration::from_secs(a.settle), force: a.force };
    let report = sync(&files, &a.out, &engine, &opt).map_err(e)?;
    if a.brief {
        // One line for cron logs and alerts (scripts/stt-apple-sync.sh): counts, then errors.
        let pending = pending_summaries(&a.out).map(|p| p.len()).unwrap_or(0);
        println!("new={} skip={} silent={} errors={} summary_pending={pending}",
            report.imported.len(), report.skipped.len(), report.silent.len(), report.errors.len());
        for x in report.errors.iter().take(3) {
            let name = Path::new(&x["file"]).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            println!("  - {name}: {}", x["error"]);
        }
    } else {
        print(&report);
    }
    Ok(if report.errors.is_empty() { 0 } else { 1 })
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(msg) => {
            eprintln!("apple-stt: {msg}");
            std::process::exit(1);
        }
    }
}
