# finder — 이 프로젝트에서 일하는 Claude 가 반드시 지킬 것

## 이 앱이 무엇인가

사용자의 하드, 나스 등 여러 저장공간에 흩어진 `.txt` 파일을 **최대한 빠르게 전체 검색**한다. 키워드와 연관 키워드를 찾아 **목록으로** 보여 주는 **사용자 PC 전용 데스크톱 앱(Windows · Linux · macOS)**이다. 배포용이 아니다.

## 절대 규칙

1. **Rust 네이티브 GUI 앱이다 (egui/eframe).** 브라우저를 띄우거나 웹 서버/localhost 페이지로 화면을 만들지 않는다. WebView, Tauri, HTML UI 도 쓰지 않는다.
   - 사용자의 말: "저장매체를 뒤지는데 왠 브라우저", "그럼 당연히 러스트 클라이언트앱에서 돌고 gui환경으로 나와야지" (2026-12-01)
2. **Windows · Linux · macOS 를 모두 지원한다.** OS 전용 코드는 `#[cfg(...)]` / `cfg!()` 로 나누고, 경로 구분자는 `std::path::MAIN_SEPARATOR` 를 쓴다(`'\\'` 를 바로 쓰지 않는다). 나스 공유폴더 펼치기(`net view`), 관리자 권한 다시 실행은 Windows 만. 리눅스/맥 나스는 마운트된 경로(`/mnt`, `/Volumes`)로 다룬다. 세 OS 빌드는 `.github/workflows/build.yml` 이 확인한다(이 PC 에서 리눅스/맥 교차 검사는 zstd-sys 때문에 안 된다).
3. **항상 한국어로 답한다.**
4. **속도가 최우선이다.** 검색은 미리 만든 색인(tantivy)으로 바로 끝나야 하고, 결과는 비동기로 **나오는 대로 바로 화면에 흘러나와야** 한다. 다 모은 뒤 한꺼번에 보여 주지 않는다.
5. 사용자의 전역 규칙(`~/.claude/CLAUDE.md`)을 그대로 따른다. 끝나는 시각(어림)을 내기 직전에 반드시 시계를 읽고, 생각보다 **짧게** 잡는다. 그 안에 못 끝내면 그 시각에 "죄송합니다, 다 못 했습니다"라고 보고한다.
6. 사용자를 기다리게 하지 않는다. 생각을 길게 하지 말고, 할 일을 짧게 말하고 바로 만든다. 사용자만 할 수 있는 것(나스 경로, 비밀번호)만 묻는다.

## 사용자가 요구한 기능 (빠뜨리지 말 것)

- 여러 저장공간(로컬 드라이브, 나스 `\\이름\공유폴더`) 전체의 .txt 검색
- 특정 키워드, 연관단어 검색 (연관 키워드 = 검색된 파일들에 유난히 자주 함께 나오는 단어 + 검색어가 들어간 단어 + 동의어 묶음)
- 검색 결과가 비동기 실시간으로 쫙 나옴
- 파일마다 **몇째 줄에 어떤 키워드(연관 키워드 포함)가 있는지**
- 파일 위치(경로), **만든 날**, 고친 날, 크기, 인코딩
- **파일 열기 / 파일 위치 열기(탐색기에서 선택) / 파일 삭제(휴지통, 휴지통이 없는 곳은 따로 물어보고 영구 삭제)**
- 목록 내보내기(CSV), 경로 복사

## 다른 세션이 도구로 쓰기: `finder-cli.exe` (콘솔 전용, 토큰을 아끼는 게 목적)

`finder.exe` 는 창 프로그램이라 PowerShell/cmd 에서 결과를 기다리지 않는다. **세션은 반드시 `D:\Githubinderinder-cli.exe` 를 쓴다.**

```
finder-cli.exe 사과                                    # 경로 + 키워드 줄 번호 (기본, 50개)
finder-cli.exe "사과 AND (품종 OR 재배) NOT 초안" --detail paths --limit 20
finder-cli.exe 사과 --format json                      # 결과 전체를 JSON 한 덩어리로 (API 처럼)
finder-cli.exe 사과 --detail full --preview 3 --width 120 --meta --related
finder-cli.exe --status [--format json]               # 저장공간별 색인 진행
finder-cli.exe --index [--full]                       # 색인 갱신 (finder 창이 켜져 있으면 그 창에 요청, 종료 코드 2)
finder-cli.exe --help
```

**전체 설명(옵션, JSON 모양, 종료 코드): [`docs/finder-cli.md`](docs/finder-cli.md).** 기능을 바꾸면 이 문서도 같이 고친다.

- 출력 단계: `--detail paths`(경로만, 가장 짧고 빠름) · `lines`(키워드 줄 번호, 기본) · `full`(줄 내용). 날짜/크기는 `--meta`, 연관어는 `--related` 를 줄 때만 낸다. 필요한 만큼만 켠다.
- 한 번 부르는 데 약 1초(색인 열기), 검색 자체는 수 ms. 켜져 있는 finder 창과 같이 써도 된다(읽기 전용).
- 화면(GUI)에도 같은 단계 선택이 있다: 보기 → 경로만 / 줄 번호까지 / 줄 내용까지.
- 색인 진행은 `finder-cli --status` 나 `data\progress.txt` 로 본다. 사용자 화면을 캡처하지 않는다.
- 확장자는 여러 개 지원(설정 → 확장자, 쉼표로). 지금은 `txt` 만.

## 구조

- `src/tokenize.rs` — 한글/한자/가나는 두 글자(바이그램), 영문/숫자는 소문자 단어. 연관어용 단어 토큰(조사 대충 제거)
- `src/indexer.rs` — 저장공간마다 **따로 스레드 풀**을 두고 병렬로 훑는다(하나를 같이 쓰면 느린 나스가 로컬 하드를 굶긴다). 폴더 목록은 `FindFirstFileExW + LARGE_FETCH`, 바뀐 파일만 다시 읽기(`data/manifest.tsv`), 인코딩 자동 판별(UTF-8/UTF-16/CP949). `\\서버`만 쓰면 `net view` 로 공유폴더를 전부 펼친다. 연결 안 된 나스 아래 색인은 지우지 않는다. 일시중지/중지
- `src/search.rs` — 검색식(띄어쓰기=AND, AND/OR/NOT, &/|/!, -단어, "구절", 괄호), 파일 이름과 내용 모두, 결과 스트리밍, 줄 단위 키워드 위치, 연관어, 출력 단계(detail)
- 나스는 **이름(`\\서버이름`)으로** 연다. IP로 열면 Windows에 저장된 로그인이 안 맞아 접근 거부가 난다. 관리자 권한은 필요 없다(메뉴 → 색인 → 관리자 권한으로 다시 실행은 있음)
- `src/gui.rs` — egui 화면
- `src/config.rs` — `config.json` (exe 옆)
- 색인: exe 옆 `data/index` (tantivy). `FINDER_HOME` 환경변수로 위치를 바꿀 수 있다(시험용)

## 저장소와 브랜치

- 공개 저장소다. 개인 경로, 나스 이름, 사용자 파일 내용, 실제 검색어를 코드/문서/예제에 넣지 않는다. 예제는 `사과`, `과수원` 같은 일반 단어로 쓴다.
- `config.json`, `data/`, `*.exe`, `target/` 은 올리지 않는다(.gitignore).
- 브랜치: `dev` 에서 작업하고 커밋한다. 쓸 만해지면 `release` 로 합친다(`release` 가 기본 브랜치).
- 릴리스: `Cargo.toml` 의 version 을 올리고 `release` 에 합친 뒤 `git tag vX.Y.Z && git push origin vX.Y.Z`. CI 가 Windows/Linux/macOS(실리콘, 인텔 따로) 빌드를 GitHub 릴리스에 붙인다.

## 빌드와 시험

```
cargo build --release
copy target\release\finder.exe .
```

- 시험은 `FINDER_HOME=<scratch 폴더>` 로 실제 색인과 따로 한다. 실제 `data/` 를 망가뜨리지 않는다.
- finder.exe 가 켜져 있으면 빌드 결과를 덮어쓸 수 없다(Windows 파일 잠금). 먼저 끈다.
