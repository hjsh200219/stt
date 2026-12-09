# stt — 클로바노트 · Apple 음성 메모 → 지식 Vault

클로바노트의 기존 전사를 가져오거나, Apple 음성 메모를 로컬에서 새로 전사해
**Markdown 노트로 저장**하는 Claude Code 플러그인입니다. Obsidian 등 Markdown 기반 Vault와 사용할 수 있습니다.

| 소스 | 처리 방식 | 필요한 준비 |
|---|---|---|
| 클로바노트 | 서비스에 이미 생성된 전사·화자 구분을 가져오기 | 네이버 로그인·클로바노트 노트 |
| Apple 음성 메모 / 내보낸 음성 파일 | Cohere Transcribe 2로 이 Mac에서 새로 전사 + 화자 표시 | Apple Silicon Mac·Rust·ffmpeg·CrispASR·모델 파일 |

Apple 전사는 녹음을 외부로 업로드하지 않습니다. **플러그인 설치만으로 전사 엔진과 모델까지 설치되지는 않습니다.**

- [플러그인 설치](#설치)
- [사용 명령](#사용법)
- [Apple 음성 메모 설치·전사](#apple-음성-메모-v050)
- [클로바노트 설정](#클로바노트-설정)

```
stt/
├── .claude-plugin/{plugin.json, marketplace.json}
├── skills/
│   ├── clovanote/SKILL.md         # /stt:clovanote — 소스별 커맨드
│   └── apple/SKILL.md             # /stt:apple — 로컬 음성 전사
├── rust/stt-apple/                # /stt:apple — Rust: 발견·로컬 전사·화자 표시·중복 방지·요약 넣기
├── scripts/sources/
│   └── clovanote/                 # 소스 어댑터 1 — 네이버 클로바노트
│       ├── import.py              # 목록/적재 (stdlib urllib, 브라우저 0)
│       └── login.py               # ID/PW 무인 로그인 (playwright, 가드·stealth)
├── config/.env.example
└── LICENSE                        # MIT
```

소스별로 스킬 1개 — 소스 추가 = `scripts/sources/<source>/` + `skills/<source>/` → `/stt:<source>`.

## 설치

Claude Code에서:

```
/plugin marketplace add hjsh200219/stt
/plugin install stt@stt
/reload-plugins
```

v0.3.0부터 `stt:clovanote`와 `stt:apple` 두 스킬을 제공합니다.
플러그인 명령은 `/stt:clovanote`, `/stt:apple`입니다.
bare `/stt apple`은 별도로 설정한 로컬 alias이며 이 플러그인 설치만으로 생기지 않습니다.

> 업데이트: 코드가 바뀌면 `plugin.json` 의 `version` 이 오른다. `/plugin` 으로
> update 하거나, 캐시가 안 잡히면 `/plugin uninstall stt@stt` 후 재설치.

## 사용법

| 커맨드 | 동작 |
|--------|------|
| `/stt:clovanote` | 클로바노트 노트를 vault(`CLOVANOTE_OUT`)에 적재 (최근 전체) |
| `/stt:clovanote list` | 노트 목록만 |
| `/stt:clovanote auth` | 세션 로그인/갱신 |
| `/stt:apple` | 발견된 로컬 녹음을 전사해 Markdown으로 저장 |
| `/stt:apple list` | 녹음 파일 목록만 조회 (엔진·모델 불필요) |
| `/stt:apple doctor` | 입력 경로·녹음 수·전사 엔진·모델 확인 |

내보낸 파일을 처리할 때는 “`/stt:apple`로 `/절대/경로/회의.m4a`를 전사해줘”처럼
파일 경로를 함께 전달하세요. 아래 CLI 예시는 이 저장소 또는 설치된 플러그인의 루트에서 실행합니다.

클로바노트 세션이 만료되면(`import` 가 401) 스킬이 `login --auto` 재로그인 후 재시도한다.
보호조치로 막히면 `--seed`(사람 개입)를 안내한다.

## 클로바노트 설정

`~/.clovanote/.env` 를 만들어 값을 채운다(플러그인 업데이트에도 안 지워지는 안정 위치):

```bash
mkdir -p ~/.clovanote
cp -n config/.env.example ~/.clovanote/.env   # 저장소/플러그인 루트에서 실행, 기존 설정 보존
```

```ini
NAVER_ID=your_naver_id
NAVER_PW=your_naver_pw
CLOVANOTE_OUT=~/notes/clova          # 노트 저장 경로(각자 vault)
```

```bash
pip install playwright && playwright install chromium   # login 용 (import/list 는 stdlib 만)
```

설정 탐색 우선순위: `CLOVANOTE_ENV`(파일 경로 강제) > `~/.clovanote/.env` > 플러그인 `config/.env`.

- `CLOVANOTE_OUT` — 노트 마크다운 저장 경로. 기본 `~/.clovanote/notes`.
- `CLOVANOTE_HOME` — 세션·프로필·가드상태 홈. 기본 `~/.clovanote`(repo 밖).
- `CLOVANOTE_ENV` — 설정 .env 경로 강제 지정.

## 클로바노트 첫 로그인 (중요)

네이버는 순수 REST 로그인이 없다(RSA+봇탐지+CAPTCHA). 그래서:

```bash
python3 scripts/sources/clovanote/login.py --seed    # 1) 첫 로그인
python3 scripts/sources/clovanote/login.py --auto    # 2) 이후 무인
```

1. **`--seed`** — 헤디드 브라우저가 뜨면 사람이 **아이디 보호조치/CAPTCHA/2FA 를 1회 직접
   해제**한다. 전용 stealth 프로필(`CLOVANOTE_HOME/naver-clova`)에 기기 신뢰가 시딩됨.
2. 이후 **`--auto`** 가 그 신뢰로 무인 로그인 유지(가드: 쿨다운 30분 / 일 3회 / 연속일
   에스컬레이션 경고, challenge 시 즉시 중단).

콜드 프로필(시드 없이) 무인 로그인은 보호조치로 튕길 확률이 크다 — **반드시 seed 먼저.**
로그인 성공 시 세션이 `CLOVANOTE_HOME/clovanote-session.json` 에 저장되고, 이후 `/stt:clovanote` 는
브라우저 없이 그 세션으로 동작한다.

## 클로바노트 어댑터 — 재현한 내부 API

공개 API 없음. 웹 SPA 의 `clovanote-api.naver.com/v2` 를 로그인 세션 쿠키로 재현:

| 용도 | 엔드포인트 |
|------|-----------|
| auth | NID_AUT/NID_SES 쿠키 + `note-*` 헤더 (Authorization/CSRF 없음) |
| session | `POST /v2/w/{ws}/sessions` → `currentSessionId` = `note-session-id` 헤더. 워크스페이스 API(`/v2/w/...`)는 이게 없거나 만료면 401 `4011004` — `import.py` 가 자동 재발급·저장 |
| user | `GET /v2/user` → `workspaces[]` |
| list | `GET /v2/w/{ws}/notes?category=ALL&folderId=&sortKey=UPDATED-DATE&sortOrder=DESC&limit=N` |
| note | `GET /v2/w/{ws}/notes/{id}` → `noteInfo`(메타) + `script.blockList`(전사) |

노트는 frontmatter(제목·일시·참석자·키워드) + 미리보기 + **화자분리 타임스탬프 전사**로 저장.

## 보안·주의

- 본인 계정·본인 데이터 export 용. 저속 요청·가드로 계정 보호(과도 호출 = 잠금 위험).
- 크리덴셜(`.env`)·세션·프로필은 커밋 금지(`.gitignore` 처리 + `CLOVANOTE_HOME` 은 repo 밖).
- 새 소스 추가: `scripts/sources/<source>/` 어댑터 + `skills/<source>/SKILL.md`.

## Apple 음성 메모 (v0.5.0)

`/stt:apple`은 Mac으로 다운로드된 음성 메모 또는 내보낸 음성 파일을 이 Mac에서 전사해 Markdown 노트로 저장한다.
원본·Apple DB는 읽기 전용이며 녹음을 외부로 전송하지 않는다. Apple Silicon Mac 전용이다.

- 전사: **Cohere Transcribe 2**(2B, Apache 2.0)를 [CrispASR](https://github.com/CrispStrobe/CrispASR)(C++ ggml, Metal)로 실행한다.
- 화자 표시: [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)의 pyannote 분할 + CAM++ 화자 임베딩 + 군집. 말한 사람마다 「화자 1·2…」로 표시한다(이름은 모른다).
- 요약: 프로그램이 만들지 않는다. `/stt` 를 돌린 Claude 가 노트를 읽고 `summary` 명령으로 「## 요약」 절을 넣는다.
- 본체는 Rust(`rust/stt-apple`). v0.4.0의 Python+MLX 판(`import.py`)을 대체했다. 처리 이력 파일은 그대로 이어 쓴다.

### 최초 설치 (Mac)

```bash
brew install ffmpeg            # Rust 는 rustup(https://rustup.rs)
cd rust/stt-apple && cargo build --release      # → rust/stt-apple/target/release/stt-apple

S=~/.local/share/stt; mkdir -p $S/bin $S/models
# 전사 엔진 CrispASR v0.8.57 (sha256 b66466005a270ed7b1a2cb43c98e8815d6de74fbe0e9f4b735dc7a102494e02a)
curl -fL -o /tmp/crispasr.tgz https://github.com/CrispStrobe/CrispASR/releases/download/v0.8.57/crispasr-macos-arm64.tar.gz
tar xzf /tmp/crispasr.tgz -C /tmp && cp -R /tmp/crispasr-macos-arm64/. $S/bin/crispasr-0.8.57/
# 모델 (합계 약 1.6GB)
curl -fL -o $S/models/cohere-transcribe-2-q5_k.gguf \
  https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/resolve/main/cohere-transcribe-2-q5_k.gguf
curl -fL -o /tmp/seg.tar.bz2 https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2
tar xjf /tmp/seg.tar.bz2 -C /tmp && cp /tmp/sherpa-onnx-pyannote-segmentation-3-0/model.onnx $S/models/pyannote-segmentation-3-0.onnx
curl -fL -o $S/models/campplus-3dspeaker-16k.onnx \
  https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx
shasum -a 256 $S/models/*
```

검증한 sha256: `cohere-transcribe-2-q5_k.gguf` f13ebce25f139a2cff7055b185a54238bc63f47f849ca41cedc5592a9761bb41 ·
`pyannote-segmentation-3-0.onnx` 220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079 ·
`campplus-3dspeaker-16k.onnx` 53cab20ba8f2eb2f6e2d89ecc18e88ef3222169b61b4419cbc13666744a4574b.
화자 분리 모델이 없으면 화자 표시 없이 전사만 한다(`doctor` 의 `speaker_labels`).

```bash
B=rust/stt-apple/target/release/stt-apple
$B doctor
$B list
$B import --all --out /path/to/private-vault/apple
$B import --file /path/to/meeting.m4a --out /path/to/private-vault/apple
$B import --input-dir /path/to/exports --all
$B pending --out /path/to/private-vault/apple                      # 요약이 없는 노트
$B summary --out /path/to/private-vault/apple --note apple-<id>.md --text-file summary.md
```

설정은 환경변수 또는 CLI 옵션으로 전달한다(`.env` 자동 로드는 하지 않음):

| 변수 | 기본값 / 의미 |
|---|---|
| `APPLE_STT_INPUT` | 미지정 시 알려진 Mac Voice Memos `Recordings` 경로 탐색 |
| `APPLE_STT_OUT` | `~/.stt/apple/notes` |
| `APPLE_STT_MODEL` | `~/.local/share/stt/models/cohere-transcribe-2-q5_k.gguf` |
| `APPLE_STT_CRISPASR` | `~/.local/share/stt/bin/crispasr-0.8.57/crispasr` |

- 한국어 기본(`--language ko`), 다국어 자동 감지 `--language auto`(14개 언어).
- `--mode clean`(기본, 군말·반복 정리) 또는 `--mode verbatim`(들리는 그대로).
- 줄은 단어 시각으로 문장 단위로 끊고 첫 단어 시각을 붙인다. 화자가 둘 이상이면 문장마다 가장 많이 겹치는 화자를 붙이고, 화자가 바뀌는 곳에서 줄을 나눈다. 한 명이면 표시하지 않는다.
- `--no-diarize` 로 화자 표시를 끈다. `--speaker-threshold`(기본 0.9)가 낮을수록 화자를 잘게 나눈다.
- `.m4a`, `.qta`, `.wav`, `.mp3`, `.aac`, `.aiff`, `.aif`, `.flac`, `.caf` 지원. ffmpeg로 PCM WAV 임시 변환.
- 말이 없는 녹음(무음·0.5초 등)은 노트 없이 `silent`로 기록하고 오디오가 바뀔 때까지 다시 전사하지 않는다.
- 원본 변경 시 재전사, 동일 내용 건너뜀(다른 경로·다른 맥·옛 엔진으로 만든 노트가 출력 폴더에 있어도 유지, 새로 받으려면 `--force`), 출력 폴더 단위 잠금, 실패 건 재시도 가능. 엔진·모델·언어·모드만 바뀐 녹음은 기존 노트를 유지한다.
- 수동 수정한 노트는 `--force`여도 덮어쓰지 않는다. `summary` 로 넣은 요약은 수동 수정으로 치지 않는다. 원본 삭제를 Vault에 전파하지 않는다.
- `pending` 은 현재 엔진(Transcribe 2)으로 만든 노트만 보여 준다. 옛 Whisper 노트는 그대로 둔다.
- 처리 이력 `.apple-stt-state.json`과 잠금 파일은 출력 폴더에 둔다. 개인 노트/이력은 public repo에 넣지 않는다.
- 최근 60초 변경 파일은 녹음/다운로드 중일 수 있어 보류. 완료된 테스트 파일만 `--settle-seconds 0` 사용.
- 제목은 파일명이고 `file_modified_at`은 파일 수정 시각이다. 실제 녹음일/앱 제목/화자 이름 복원은 지원하지 않는다.
- **cron·LaunchAgent 에서 돌릴 때**: 음성 메모 폴더(Group Containers)는 macOS TCC 보호 폴더다(2026-12-09 실측).
  - 직접 빌드한 바이너리(이 프로그램·CrispASR)는 어디서 돌려도 `Operation not permitted` 로 막힌다.
  - LaunchAgent 가 띄운 bash 와 그 자식 `/bin/cp` 는 읽힌다. cron 이 Homebrew python 같은 비 Apple 프로그램을 거쳐 부르면 그 아래 bash·cp 까지 막힌다.
  - 그래서 LaunchAgent 의 셸이 새 녹음을 `cp -c -p`(APFS 복제)로 0700 폴더에 두고 `--input-dir <그 폴더> --source-root <원래 Recordings>` 로 넘긴다. 노트 키·`source_file` 은 원래 경로 기준이다.
  - 예시 구현: 작성자 workspace 의 `scripts/stt-apple-sync.sh`(`--via-agent`·`--install-agent`).

### 화자 표시 측정 (2026-12-09, M-시리즈 Mac)

| 녹음 | 처리 시간(전사+화자) | 찾은 화자 |
|---|---|---|
| 2분 회의(2명) | 10초 | 2명, 말투로 정답을 단 25문장 중 20개 일치(모두 한 사람으로 찍으면 15개) |
| 10분 혼자 말하기 | 34초 | 1명(표시 없음) |
| 16분 회의(2명) | 50초 | 3명 — 셋째(6줄)는 말투·문맥상 둘째와 같은 사람 |
| 2시간 31분 회의 | 944초(최대 메모리 2.9GB) | 2명, 861줄 |

- 틀리는 곳은 주로 「네.」·「어?」 같은 0.2초 남짓한 짧은 대답이다. 표시는 참고용이며 원음과 대조한다.
- 기준값 0.7·0.8 은 혼자 말한 10분 녹음을 3~5명으로 쪼갰다.
- 분할 창 간격 0.1(sherpa 기본)은 2~5배 느렸고, CAM++ 와 함께 쓰면 혼자 말한 녹음을 2명, 16분 회의를 4명으로 나눴다
  (CAM++ 0.1 → 0.5: 18→10초 · 109→34초 · 226→50초).
- eres2net 임베딩은 같은 2분 정답률(20/25)에 1.5~2배 느렸다(창 간격 0.5: 8·59·79초).
- 정답률은 노트 줄 시작 시각으로 문장마다 채점했다. 모두 한 사람으로 찍으면 15/25다.

### 검증

`cd rust/stt-apple && cargo test` — 30개. 사용자 실제 녹음 없이 임시 파일과 가짜 엔진으로 실행한다.

### 문제가 생겼을 때

| 증상 | 확인할 사항 |
|---|---|
| 녹음 파일 없음 | Mac 음성 메모에 녹음이 다운로드되었는지 확인. 없으면 내보낸 파일을 `--file`로 지정 |
| 전사 엔진 없음 | 최초 설치 절차 실행 후 `doctor`로 확인 |
| `Operation not permitted` | cron·LaunchAgent 에서 원본 폴더를 직접 읽은 경우. 위 「cron·LaunchAgent」 방식으로 복제본을 넘긴다 |
| 빈 파일 또는 최근 변경으로 보류 | 녹음·다운로드가 끝난 뒤 최소 60초 후 다시 실행 |
| 기존 노트 수정으로 저장 거부 | 편집 내용을 보존한 상태입니다. 원본 노트를 덮지 말고 다른 `--out` 폴더에 재전사 |

## License

MIT — see [LICENSE](./LICENSE).
