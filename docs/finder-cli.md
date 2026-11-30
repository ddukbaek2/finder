# finder-cli — 다른 세션(에이전트)이 도구로 쓰는 법

`finder-cli.exe` 는 finder 의 콘솔 전용 실행 파일입니다. 창 없이 검색하고 결과만 내보내기 때문에, 다른 Claude 세션이나 스크립트가 **API 부르듯이** 쓸 수 있습니다.

- 위치: `finder.exe` 와 같은 폴더 (예: `D:\Github\finder\finder-cli.exe`). 리눅스/맥은 확장자 없이 `finder-cli`
- `finder.exe` 는 창 프로그램이라 PowerShell/cmd 가 결과를 기다리지 않습니다. **도구로는 반드시 `finder-cli.exe` 를 씁니다.**
- 한 번 부르는 데 약 1초(색인 열기)가 걸리고, 검색 자체는 수 ms 입니다.
- 켜져 있는 finder 창과 같이 써도 됩니다. 검색은 읽기 전용으로 색인을 엽니다.
- **토큰을 아끼는 것이 목적입니다.** 필요한 만큼만 출력하도록 단계를 고릅니다. 기본은 경로와 키워드 줄 번호까지입니다.

## 세 가지 명령

| 명령 | 하는 일 | 종료 코드 |
|---|---|---|
| `finder-cli.exe 검색식 [옵션]` | 검색 (`--search "검색식"` 도 됨) | 0 |
| `finder-cli.exe --status [--format json]` | 저장공간별 색인 진행 상황 | 0 |
| `finder-cli.exe --index [--full]` | 색인 갱신. 바뀐 파일만 읽고, `--full` 이면 전부 다시 읽음 | 0 끝 · 1 오류 · 2 창에 요청만 함 |

`--index` 는 finder 창이 켜져 있으면 직접 색인하지 않습니다. 그 창에 요청 파일(`data\index.request`)만 남기고 바로 끝납니다(종료 코드 2). 창이 2초 안에 받아서 색인합니다. 진행은 `--status` 로 봅니다.

## 검색식

| 입력 | 뜻 |
|---|---|
| `사과 과수원` | 둘 다 들어간 파일 (띄어쓰기 = AND) |
| `사과 AND 과수원` / `사과 & 과수원` | 위와 같음 |
| `사과 OR 배` / `사과 \| 배` | 하나라도 들어간 파일 |
| `사과 NOT 부사` / `사과 -부사` / `사과 !부사` | 사과는 있고 부사는 없는 파일 |
| `(사과 OR 배) AND 과수원` | 괄호로 묶기 |
| `"사과 품종"` | 띄어쓰기까지 그대로 붙은 문장 |
| `그리고` `또는` `제외` | AND / OR / NOT 과 같음 |

- 파일 **이름과 내용을 모두** 찾습니다. 이름에서 찾으면 점수가 더 높습니다.
- 한글/한자/가나는 두 글자씩 색인하므로 `사과` 로 `사과를`, `사과나무` 도 찾습니다.
- 영문 3글자 이상은 앞부분 일치입니다 (`config` 로 `configuration` 도 찾음).

## 출력 줄이기 (토큰 아끼기)

| 옵션 | 기본 | 설명 |
|---|---|---|
| `--detail paths` | | 경로만. 가장 짧고 빠름 (줄 분석을 건너뜀) |
| `--detail lines` | ✔ | 키워드마다 몇째 줄에 있는지까지 |
| `--detail full` | | 줄 내용까지 |
| `--limit N` | 50 | 파일 최대 N개 |
| `--linenums N` | 20 | 키워드마다 줄 번호 최대 N개 |
| `--preview N` | 3 | `full` 일 때 파일마다 줄 내용 N줄 |
| `--width N` | 120 | 줄 내용 최대 N글자 |
| `--meta` | 끔 | 만든 날 / 고친 날 / 크기 / 인코딩 |
| `--related` | 끔 | 연관 키워드(함께 자주 나오는 단어)와 검색어가 들어간 단어 |

## 그 밖의 옵션

| 옵션 | 설명 |
|---|---|
| `--format text\|tsv\|json\|jsonl` | 기본 text. `json` = 결과 전체를 한 덩어리로, `jsonl` = 한 줄에 파일 하나 |
| `--sort score\|mtime\|ctime` | 정확도순(기본) / 고친 날 / 만든 날 |
| `--path 글자` | 경로에 이 글자가 든 것만 |
| `--root 경로` | 이 저장공간만 (예: `D:\`) |
| `--or` | 띄어쓰기를 OR 로 |
| `--syn` | 설정의 동의어 묶음도 함께 찾기 |
| `--extra a,b` | 검색 조건은 아니고, 이 단어들의 줄 번호도 같이 적기 |
| `--out 파일` | 화면 대신 파일로 쓰기 (UTF-8) |

## 예

```
finder-cli.exe 사과                                         # 경로 + 키워드 줄 번호, 50개
finder-cli.exe "사과 AND (품종 OR 재배) NOT 초안" --detail paths --limit 20
finder-cli.exe 사과 --format json                           # 결과 전체를 JSON 한 덩어리로
finder-cli.exe 사과 --detail full --preview 3 --width 120 --meta --related
finder-cli.exe 사과 --root D:\ --sort mtime --limit 10
finder-cli.exe --status --format json
finder-cli.exe --index
```

## JSON 모양

`--format json`:

```json
{
  "query": "사과", "total": 12, "shown": 12, "took_ms": 4,
  "results": [
    {
      "path": "D:\\메모\\과수원.txt",
      "ctime": "2025-03-01 10:20", "mtime": "2025-03-02 09:00", "size": 1834, "enc": "UTF-8",
      "kw": [ { "kw": "사과", "count": 3, "lines": [2, 7, 15] } ],
      "preview": [ [2, "사과 품종 정리"], [7, "..."] ]
    }
  ],
  "related": [ ["과수원", 5] ],
  "variants": [ ["사과나무", 2] ]
}
```

- `ctime` `mtime` `size` `enc` 은 `--meta` 일 때만 있습니다.
- `kw` 는 `--detail lines` 부터, `preview` 는 `--detail full` 일 때만 있습니다.
- `related` `variants` 는 `--related` 일 때만 있습니다.
- `jsonl` 은 `results` 의 항목 하나를 한 줄에 하나씩 냅니다.

`--status --format json`:

```json
{
  "num_docs": 82331, "running": true, "last_index": "2026-12-01 02:40", "last_duration_s": 561,
  "roots": [
    { "root": "D:\\", "state": "완료", "found": 41000, "dirs": 9000, "dir_errors": 0,
      "indexed": 41000, "to_index": 41000, "errors": 3, "deleted": 0 }
  ]
}
```

## 알아 둘 것

- 결과는 **미리 만든 색인**에서 찾습니다. 막 만든 파일은 색인을 갱신해야 나옵니다 (`--index`).
- 색인 위치는 exe 옆 `data\` 입니다. 환경변수 `FINDER_HOME` 으로 바꿀 수 있습니다(시험용).
- 저장공간은 `config.json` 의 `roots` 입니다. 나스는 `\\서버이름` 만 넣으면 공유폴더를 전부 펼칩니다.
- 사용자 화면을 캡처해서 진행을 보지 않습니다. `--status` 나 `data\progress.txt` 를 읽습니다.
