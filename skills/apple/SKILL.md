---
name: apple
description: Apple 음성 메모 또는 내보낸 녹음 파일을 로컬 전사하여 Markdown vault에 저장한다. 음성 메모 가져오기·전사·목록·동기화 요청에 사용한다.
---

# Apple 음성 메모 → Vault

플러그인 루트의 Rust 판 `rust/stt-apple`(빌드 산출물 `rust/stt-apple/target/release/stt-apple`)을 호출한다.
엔진은 로컬 Cohere Transcribe 2(CrispASR)이고, 화자 분리 모델이 있으면 「화자 N」을 표시한다. 녹음은 밖으로 나가지 않는다.
최초 설치(빌드·엔진·모델)는 루트 README의 Apple 섹션을 따른다. `list`에는 전사 엔진이 필요하지 않다.

```bash
B=<plugin-root>/rust/stt-apple/target/release/stt-apple
$B doctor
$B list
$B import --all
$B import --file /absolute/path/recording.m4a
$B import --input-dir /absolute/path/exports --all
```

- 출력: `APPLE_STT_OUT` 또는 `--out`. 기본 `~/.stt/apple/notes`.
- 입력: `APPLE_STT_INPUT` 또는 `--file`/`--input-dir`. 미지정 시 Mac의 알려진 Voice Memos 경로 탐색.
- 한국어 기본. 다국어는 `--language auto`. 문체 `--mode clean`(기본) 또는 `--mode verbatim`. 화자 표시 끄기 `--no-diarize`.

## 요약 넣기 (Claude 가 한다)

전사 뒤 `$B pending --out <출력>` 이 돌려준 노트마다:

1. 노트의 「## 전사」를 끝까지 읽는다.
2. 요약을 `- ` 로 시작하는 줄 5~8개로 쓴다. 주제, 결정, 할 일(누가·언제), 숫자, 「원음 확인 필요」(이름·숫자가 전사 안에서 엇갈리는 곳)를 담는다. 전사에 없는 내용은 쓰지 않는다. 「화자 N」은 추정이니 사람 이름으로 바꿔 쓰지 않는다.
3. 임시 파일에 저장해 `$B summary --out <출력> --note <노트 파일명> --text-file <임시 파일>` 로 넣는다. 노트 파일을 직접 고치지 않는다(처리 이력이 어긋나 다음 동기화에서 「수동 수정」 오류가 난다).

- 녹음이 없으면 동기화 완료라고 보고하지 않는다. Mac 음성 메모에 다운로드되어 있어야 하며,
  없으면 iCloud 동기화 또는 파일 내보내기를 안내한다.
  접근 거부는 실행 앱의 권한 문제로 구분한다(cron·LaunchAgent 는 README 「cron·LaunchAgent 에서 돌릴 때」의 복제 방식을 쓴다).
- 원본/Apple DB/동기화 설정을 수정하지 않는다. 녹음을 외부로 업로드하지 않는다.
- 최근 60초 내 변경 파일은 보류한다. `--settle-seconds 0`은 완료된 내보내기/테스트 파일에만 사용한다.
- 파일 내용 해시로 중복을 건너뛰고 변경된 음성만 재전사한다. `--force`도 수동 수정된 노트를 덮어쓰지 않는다.
- 제목은 파일명, 시간은 파일 수정 시각이다. Apple 앱의 실제 제목·녹음일을 복원했다고 주장하지 않는다.
- `.apple-stt-state.json`과 `.apple-stt.lock`은 출력 폴더의 처리 이력/동시 실행 보호용이므로 유지한다.
- 출력은 파일명과 성공·건너뜀·실패 수를 보고한다. 대화에 전체 전사 내용을 자동 출력하지 않는다.

macOS의 비공개 저장 경로는 버전에 따라 바뀔 수 있다. 자동 발견이 안 되면 명시적 파일 경로를 사용한다.
