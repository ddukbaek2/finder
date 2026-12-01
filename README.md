# finder

하드와 나스에 흩어진 `.txt` 파일을 미리 색인해 두고, 한글 검색어로 바로 찾아 목록으로 보여 주는 내 PC 전용 도구입니다.

**Windows · Linux · macOS** 를 지원합니다. [릴리스](https://github.com/ddukbaek2/finder/releases)에서 OS 에 맞는 파일을 받습니다.

| OS | 파일 | 들어 있는 것 |
|---|---|---|
| Windows | `finder-windows-x64.zip` | `finder.exe`, `finder-cli.exe` |
| Linux | `finder-linux-x64.tar.gz` | `finder`, `finder-cli` |
| macOS (실리콘, M1~) | `finder-macos-apple-silicon.tar.gz` | `finder`, `finder-cli` |
| macOS (인텔) | `finder-macos-intel.tar.gz` | `finder`, `finder-cli` |

리눅스/맥에서는 아래 설명의 `finder.exe` 를 `finder`, `finder-cli.exe` 를 `finder-cli` 로 읽으면 됩니다. 맥에서 처음 열 때 "확인되지 않은 개발자" 경고가 나오면 `xattr -d com.apple.quarantine finder finder-cli` 를 한 번 실행합니다.

## 실행

`finder.exe` 를 더블클릭하면 finder 창이 열립니다(Rust 네이티브 GUI, egui). 켤 때마다 바뀐 파일만 골라 색인을 갱신합니다. `finder.exe 사과` 처럼 실행하면 켜자마자 그 말로 검색합니다.

- 설정 파일: `config.json` (화면의 **설정**에서 고쳐도 됩니다)
- 색인 저장 위치: `data\` (지워도 됩니다. 지우면 처음부터 다시 색인합니다)
- exe 옆에 쓸 수 없는 곳(예: `/usr/local/bin`)에 두면 설정과 색인은 `~/.finder` (Windows 는 `%APPDATA%\finder`)에 둡니다.

## 찾을 폴더 넣기

**설정 → 찾을 폴더**에 한 줄에 하나씩 넣습니다.

```
D:\
C:\Users\내이름\Documents
\\NAS이름\공유폴더
```

리눅스/맥은 `~/문서`, `/mnt/nas`, `/Volumes/공유폴더` 처럼 넣습니다. 나스는 먼저 마운트(맥은 Finder 에서 서버에 연결)해 둡니다.

Windows 의 나스는 `\\이름\공유폴더` 형식(UNC 경로)으로 넣으면 됩니다. `\\이름` 만 넣으면 그 안의 공유폴더를 전부 찾습니다. 드라이브 문자로 연결해 둔 경우에는 `Z:\` 처럼 넣어도 됩니다.
색인할 때 나스가 꺼져 있으면, 그 아래에 이미 만들어 둔 색인은 지우지 않고 그대로 둡니다.

## 검색 방법

| 입력 | 뜻 |
|---|---|
| `사과 과수원` | 두 단어가 모두 들어간 파일 |
| `사과 OR 배` | 둘 중 하나라도 들어간 파일 |
| `사과 -부사` | 사과는 있고 부사는 없는 파일 |
| `"사과 품종"` | 띄어쓰기까지 그대로 붙어 있는 문장 |
| `config` | 영문은 앞부분 일치 (configuration 도 찾음) |

- 한글은 두 글자씩 나눠 색인하기 때문에 `사과` 로 `사과를`, `사과나무` 도 찾습니다.
- **연관 키워드**: 검색된 파일들에 유난히 자주 함께 나오는 단어입니다. 단어를 누르면 각 파일에서 그 단어가 몇째 줄에 있는지 초록색으로 같이 보여 줍니다. 오른쪽 클릭하면 검색어에 더합니다.
- **동의어**: 설정에 `자동차, 차량, car` 처럼 묶어 두고 "동의어 함께"를 켜면 같이 찾습니다.

## 결과에서 할 수 있는 것

열기(기본 프로그램) · 위치 열기(탐색기에서 그 파일 선택) · 경로 복사 · 삭제(휴지통. 나스처럼 휴지통이 없는 곳은 영구 삭제를 따로 물어봄) · 일치하는 줄 모두 보기 · 목록을 CSV로 저장 · 경로 모두 복사

## 다시 색인

**지금 색인 갱신**을 누르면 수정 시각이나 크기가 바뀐 파일만 다시 읽고, 사라진 파일은 목록에서 뺍니다. 설정의 "자동 갱신(분)"에 숫자를 넣으면 그 간격으로 저절로 갱신합니다.

## 배치 모드 / 다른 프로그램에서 쓰기

창 없이 검색만 하려면 `finder-cli.exe` 를 씁니다. 다른 Claude 세션이나 스크립트가 API 처럼 부를 수 있고, 출력 양을 골라 토큰을 아낍니다.

```
finder-cli.exe "사과 AND 과수원" --detail lines --limit 50
finder-cli.exe 사과 --format json
finder-cli.exe --status
finder-cli.exe --help
```

출력 단계: `paths`(경로만) · `lines`(키워드 줄 번호까지, 기본) · `full`(줄 내용까지). `--meta` 날짜/크기, `--related` 연관어, `--format text|tsv|json|jsonl`.
자세한 것은 [docs/finder-cli.md](docs/finder-cli.md).

## 빌드

```
cargo build --release
```

결과는 `target/release/` 의 `finder`(.exe), `finder-cli`(.exe) 입니다. 리눅스는 화면 라이브러리가 필요합니다.

```
sudo apt-get install -y libxkbcommon-dev libwayland-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

`v*` 태그를 올리면 GitHub Actions(`.github/workflows/build.yml`)가 세 OS 를 빌드해 릴리스에 붙입니다.

Rust + tantivy(검색 엔진) + egui/eframe(네이티브 화면). 브라우저나 웹 서버는 쓰지 않습니다.
