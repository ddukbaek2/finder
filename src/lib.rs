pub mod config;
pub mod gui;
pub mod indexer;
pub mod search;
pub mod tokenize;

use config::Config;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tantivy::collector::TopDocs;
use tantivy::directory::MmapDirectory;
use tantivy::query::TermQuery;
use tantivy::schema::{Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, FAST, STORED, STRING};
use tantivy::tokenizer::TextAnalyzer;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

pub struct Fields {
    pub path: Field,
    pub name: Field,
    pub pathtok: Field,
    pub root: Field,
    pub body: Field,
    pub words: Field,
    pub mtime: Field,
    pub ctime: Field,
    pub size: Field,
    pub enc: Field,
}

pub struct App {
    pub data_dir: PathBuf,
    pub config_path: PathBuf,
    pub config: RwLock<Config>,
    pub reader: IndexReader,
    pub writer: Mutex<Option<IndexWriter>>,
    pub f: Fields,
    pub progress: indexer::Progress,
}

pub struct WGuard<'a>(std::sync::MutexGuard<'a, Option<IndexWriter>>);
impl std::ops::Deref for WGuard<'_> {
    type Target = IndexWriter;
    fn deref(&self) -> &IndexWriter {
        self.0.as_ref().expect("읽기 전용으로 열림")
    }
}
impl std::ops::DerefMut for WGuard<'_> {
    fn deref_mut(&mut self) -> &mut IndexWriter {
        self.0.as_mut().expect("읽기 전용으로 열림")
    }
}

impl App {
    pub fn wr(&self) -> WGuard<'_> {
        WGuard(self.writer.lock().unwrap())
    }

    pub fn doc_by_path(&self, path: &str) -> Option<TantivyDocument> {
        let s = self.reader.searcher();
        let q = TermQuery::new(Term::from_field_text(self.f.path, path), IndexRecordOption::Basic);
        let top = s.search(&q, &TopDocs::with_limit(1)).ok()?;
        let (_, a) = top.first()?;
        s.doc(*a).ok()
    }

    pub fn remove_from_index(&self, path: &str) -> anyhow::Result<()> {
        let mut w = self.wr();
        w.delete_term(Term::from_field_text(self.f.path, path));
        w.commit()?;
        drop(w);
        let _ = self.reader.reload();
        Ok(())
    }
}

fn build_schema() -> (Schema, Fields) {
    let mut sb = Schema::builder();
    let bi = TextFieldIndexing::default().set_tokenizer("kobigram").set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let wd = TextFieldIndexing::default().set_tokenizer("koword").set_index_option(IndexRecordOption::Basic);
    let path = sb.add_text_field("path", STRING | STORED);
    let name = sb.add_text_field("name", TextOptions::default().set_indexing_options(bi.clone()).set_stored());
    let pathtok = sb.add_text_field("pathtok", TextOptions::default().set_indexing_options(bi.clone()));
    let root = sb.add_text_field("root", STRING | STORED);
    let body = sb.add_text_field("body", TextOptions::default().set_indexing_options(bi).set_stored());
    let words = sb.add_text_field("words", TextOptions::default().set_indexing_options(wd));
    let mtime = sb.add_u64_field("mtime", FAST | STORED);
    let ctime = sb.add_u64_field("ctime", FAST | STORED);
    let size = sb.add_u64_field("size", FAST | STORED);
    let enc = sb.add_text_field("enc", STORED);
    (sb.build(), Fields { path, name, pathtok, root, body, words, mtime, ctime, size, enc })
}

fn base_dir() -> PathBuf {
    if let Ok(h) = std::env::var("FINDER_HOME") {
        return PathBuf::from(h);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut base = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    if base.ends_with("target/release") || base.ends_with("target/debug") {
        base = base.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or(base);
    }
    // exe 옆에 쓸 수 없으면(/usr/local/bin, /Applications 등) 사용자 폴더 아래에 둔다
    if base.join("data").is_dir() || base.join("config.json").is_file() {
        return base;
    }
    let probe = base.join(".finder-write-test");
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        return base;
    }
    let home = std::env::var_os(if cfg!(windows) { "APPDATA" } else { "HOME" }).map(PathBuf::from).unwrap_or(base);
    home.join(if cfg!(windows) { "finder" } else { ".finder" })
}

fn fail(msg: &str) {
    rfd::MessageDialog::new().set_title("finder").set_description(msg).set_level(rfd::MessageLevel::Error).show();
}

fn open_app(read_only: bool) -> anyhow::Result<Arc<App>> {
    let base = base_dir();
    let data_dir = base.join("data");
    let index_dir = data_dir.join("index");
    std::fs::create_dir_all(&index_dir)?;
    let config_path = base.join("config.json");
    let cfg = Config::load(&config_path).normalized();
    if !config_path.exists() {
        cfg.save(&config_path)?;
    }
    let (schema, f) = build_schema();
    let index = Index::open_or_create(MmapDirectory::open(&index_dir)?, schema)?;
    index.tokenizers().register("kobigram", TextAnalyzer::from(tokenize::BigramTokenizer));
    index.tokenizers().register("koword", TextAnalyzer::from(tokenize::WordTokenizer));
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let writer: Option<IndexWriter> = if read_only {
        None
    } else {
        // 관리자 권한으로 다시 켤 때 앞의 finder 가 꺼지기를 잠깐 기다린다
        let threads = cfg.cores_used().clamp(1, 16);
        let _ = cpus;
        let mut last_err = None;
        let mut w = None;
        for _ in 0..20 {
            match index.writer_with_num_threads(threads, (threads as usize * 150_000_000).max(300_000_000)) {
                Ok(x) => {
                    w = Some(x);
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        }
        Some(w.ok_or_else(|| anyhow::anyhow!("색인을 열 수 없습니다. finder 가 이미 켜져 있는지 확인하세요.\n\n{}", last_err.map(|e| e.to_string()).unwrap_or_default()))?)
    };
    let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::OnCommitWithDelay).try_into()?;
    let app = Arc::new(App {
        data_dir,
        config_path,
        config: RwLock::new(cfg),
        reader,
        writer: Mutex::new(writer),
        f,
        progress: indexer::Progress::default(),
    });
    indexer::load_state(&app);
    Ok(app)
}

const CLI_HELP: &str = "finder 배치 모드 (화면 없이 검색, 켜져 있는 finder 와 같이 써도 됨)

finder-cli.exe 검색식 [옵션]        (또는 --search \"검색식\")
finder-cli.exe --status [--format json]   색인 진행 상황
finder-cli.exe --index [--full]           색인 갱신 (finder 창이 켜져 있으면 그 창에 요청)

  --detail paths|lines|full   paths=경로만(가장 빠르고 짧음) lines=키워드 줄 번호까지(기본) full=줄 내용까지
  --limit N        파일 최대 N개 (기본 50)
  --preview N      full 일 때 파일마다 줄 내용 N줄 (기본 3)
  --width N        줄 내용 최대 N글자 (기본 120)
  --linenums N     키워드마다 줄 번호 최대 N개 (기본 20)
  --meta           만든 날/고친 날/크기/인코딩도 적기 (기본 안 적음)
  --related        연관 키워드도 적기 (기본 안 적음)
  --format text|tsv|json|jsonl   (기본 text, json=결과 전체 한 덩어리, jsonl=한 줄에 파일 하나)
  --sort score|mtime|ctime
  --path 글자      경로에 이 글자가 든 것만
  --root 경로      이 저장공간만
  --or             띄어쓰기를 OR 로
  --syn            동의어 함께
  --extra a,b      검색 조건은 아니고 이 단어들의 줄 번호도 같이 적기
  --out 파일       파일로 쓰기 (없으면 화면 출력)

검색식: 띄어쓰기=AND, AND/OR/NOT, &/|/!, -단어, \"붙은 문장\", ( ) 묶기
";

fn cli_search(args: &[String]) {
    let mut p = search::SearchParams { detail: 1, preview: 3, linenums: 20, width: 120, limit: 50, ..Default::default() };
    let mut out: Option<String> = None;
    let mut format = "text".to_string();
    let (mut meta, mut related) = (false, false);
    let mut i = 0;
    let mut positional: Vec<String> = Vec::new();
    let val = |i: &mut usize| -> String {
        *i += 1;
        args.get(*i).cloned().unwrap_or_default()
    };
    while i < args.len() {
        match args[i].as_str() {
            "--search" => p.q = val(&mut i),
            "--out" => out = Some(val(&mut i)),
            "--detail" => {
                p.detail = match val(&mut i).as_str() {
                    "paths" | "path" | "0" => 0,
                    "full" | "2" => 2,
                    _ => 1,
                }
            }
            "--limit" => p.limit = val(&mut i).parse().unwrap_or(50),
            "--preview" => p.preview = val(&mut i).parse().unwrap_or(3),
            "--width" => p.width = val(&mut i).parse().unwrap_or(120),
            "--linenums" => p.linenums = val(&mut i).parse().unwrap_or(20),
            "--meta" => meta = true,
            "--related" => related = true,
            "--format" => format = val(&mut i),
            "--sort" => p.sort = val(&mut i),
            "--path" => p.path = val(&mut i),
            "--root" => p.root = val(&mut i),
            "--or" => p.mode = "or".into(),
            "--syn" => p.syn = true,
            "--extra" => p.extra = val(&mut i),
            "--help" | "-h" => {
                emit_out(&out, CLI_HELP);
                return;
            }
            a if !a.starts_with("--") => positional.push(a.to_string()),
            _ => {}
        }
        i += 1;
    }
    if p.q.is_empty() {
        p.q = positional.join(" ");
    }
    let mut text = String::new();
    match open_app(true) {
        Err(e) => text = format!("오류: {e:#}\n"),
        Ok(app) => {
            let mut hits = Vec::new();
            let mut total = 0;
            let mut took = 0;
            search::stream_search(&app, &p, &mut |m| {
                match m {
                    search::Msg::Meta { total: t, .. } => total = t,
                    search::Msg::Hit(h) => hits.push(h),
                    search::Msg::Done { took_ms } => took = took_ms,
                    search::Msg::Error(e) => text.push_str(&format!("오류: {e}\n")),
                }
                true
            });
            let kwline = |h: &search::Hit| -> String {
                h.kws
                    .iter()
                    .map(|k| {
                        let ls: Vec<String> = k.lines.iter().take(p.linenums.max(1)).map(|x| x.to_string()).collect();
                        let more = if k.lines.len() > p.linenums.max(1) || k.count > k.lines.len() && k.lines.len() >= p.linenums { "…" } else { "" };
                        format!("{}:{}{}", k.kw, ls.join(","), more)
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let to_json = |h: &search::Hit| -> serde_json::Value {
                let mut o = serde_json::json!({ "path": h.path });
                if meta {
                    o["ctime"] = gui::fmt_date(h.ctime).into();
                    o["mtime"] = gui::fmt_date(h.mtime).into();
                    o["size"] = h.size.into();
                    o["enc"] = h.enc.clone().into();
                }
                if p.detail >= 1 {
                    o["kw"] = h.kws.iter().map(|k| serde_json::json!({"kw": k.kw, "count": k.count, "lines": k.lines.iter().take(p.linenums.max(1)).collect::<Vec<_>>()})).collect::<Vec<_>>().into();
                }
                if p.detail >= 2 {
                    o["preview"] = h.preview.iter().map(|l| serde_json::json!([l.n, l.t])).collect::<Vec<_>>().into();
                }
                o
            };
            if format == "json" {
                let mut o = serde_json::json!({
                    "query": p.q, "total": total, "shown": hits.len(), "took_ms": took,
                    "results": hits.iter().map(to_json).collect::<Vec<_>>(),
                });
                if related {
                    let rel = search::related(&app, &p);
                    o["related"] = rel.related.iter().take(20).map(|(w, c)| serde_json::json!([w, c])).collect::<Vec<_>>().into();
                    o["variants"] = rel.variants.iter().take(20).map(|(w, c)| serde_json::json!([w, c])).collect::<Vec<_>>().into();
                }
                emit_out(&out, &(o.to_string() + "\n"));
                return;
            }
            match format.as_str() {
                "jsonl" => {
                    for h in &hits {
                        let mut o = serde_json::json!({ "path": h.path });
                        if meta {
                            o["ctime"] = gui::fmt_date(h.ctime).into();
                            o["mtime"] = gui::fmt_date(h.mtime).into();
                            o["size"] = h.size.into();
                            o["enc"] = h.enc.clone().into();
                        }
                        if p.detail >= 1 {
                            o["kw"] = h.kws.iter().map(|k| serde_json::json!({"kw": k.kw, "count": k.count, "lines": k.lines.iter().take(p.linenums.max(1)).collect::<Vec<_>>()})).collect::<Vec<_>>().into();
                        }
                        if p.detail >= 2 {
                            o["preview"] = h.preview.iter().map(|l| serde_json::json!([l.n, l.t])).collect::<Vec<_>>().into();
                        }
                        text.push_str(&o.to_string());
                        text.push('\n');
                    }
                }
                "tsv" => {
                    for h in &hits {
                        let mut row = vec![h.path.clone()];
                        if meta {
                            row.extend([gui::fmt_date(h.ctime), gui::fmt_date(h.mtime), h.size.to_string(), h.enc.clone()]);
                        }
                        if p.detail >= 1 {
                            row.push(kwline(h));
                        }
                        text.push_str(&row.join("\t"));
                        text.push('\n');
                    }
                }
                _ => {
                    text.push_str(&format!("# \"{}\" {}개 중 {}개 ({}ms)\n", p.q, total, hits.len(), took));
                    for h in &hits {
                        text.push_str(&h.path);
                        if meta {
                            text.push_str(&format!(" | 만든 {} | 고친 {} | {}B | {}", gui::fmt_date(h.ctime), gui::fmt_date(h.mtime), h.size, h.enc));
                        }
                        if p.detail >= 1 && !h.kws.is_empty() {
                            text.push_str(" | ");
                            text.push_str(&kwline(h));
                        }
                        text.push('\n');
                        if p.detail >= 2 {
                            for l in &h.preview {
                                text.push_str(&format!("  {}: {}\n", l.n, l.t));
                            }
                        }
                    }
                }
            }
            if related {
                let rel = search::related(&app, &p);
                text.push_str(&format!("# 연관: {}\n", rel.related.iter().take(20).map(|(w, c)| format!("{w}({c})")).collect::<Vec<_>>().join(" ")));
                text.push_str(&format!("# 포함: {}\n", rel.variants.iter().take(20).map(|(w, c)| format!("{w}({c})")).collect::<Vec<_>>().join(" ")));
            }
        }
    }
    emit_out(&out, &text);
}

fn emit_out(out: &Option<String>, text: &str) {
    match out {
        Some(f) => {
            let _ = std::fs::write(f, text);
        }
        None => {
            use std::io::Write;
            let mut so = std::io::stdout();
            let _ = so.write_all(text.as_bytes());
            let _ = so.flush();
        }
    }
}

pub fn main_gui() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--search" || a == "--help" || a == "-h") {
        cli_search(&args);
        return;
    }
    let app = match open_app(false) {
        Ok(a) => a,
        Err(e) => {
            fail(&format!("{e:#}"));
            return;
        }
    };

    // 자동 갱신
    {
        let app = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            // finder-cli --index 가 남긴 요청
            let req = app.data_dir.join("index.request");
            if let Ok(kind) = std::fs::read_to_string(&req) {
                let _ = std::fs::remove_file(&req);
                if !app.progress.running.load(std::sync::atomic::Ordering::Relaxed) {
                    indexer::start_index(app.clone(), kind.trim() == "full");
                }
                continue;
            }
            let m = app.config.read().unwrap().auto_rescan_minutes;
            if m == 0 || app.progress.running.load(std::sync::atomic::Ordering::Relaxed) {
                continue;
            }
            let last = app.progress.info.lock().unwrap().last_ok_finished;
            if indexer::now_secs().saturating_sub(last) >= m * 60 {
                indexer::start_index(app.clone(), false);
            }
        });
    }
    // 색인이 비어 있으면 바로 시작, 아니면 켤 때마다 바뀐 것만 갱신
    if !app.config.read().unwrap().roots.is_empty() {
        indexer::start_index(app.clone(), false);
    }

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1360.0, 900.0]).with_min_inner_size([700.0, 400.0]).with_title("finder").with_decorations(false).with_resizable(true),
        ..Default::default()
    };
    let r = eframe::run_native("finder", options, Box::new(move |cc| Ok(Box::new(gui::Gui::new(cc, app)))));
    if let Err(e) = r {
        fail(&format!("화면을 열 수 없습니다: {e}"));
    }
}


/// 콘솔 전용 진입점 (finder-cli.exe). 다른 세션들이 도구로 쓴다.
pub fn main_cli() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        emit_out(&None, CLI_HELP);
        return;
    }
    if args.iter().any(|a| a == "--status") {
        cli_status(&args);
    } else if args.iter().any(|a| a == "--index") {
        let code = cli_index(&args);
        std::process::exit(code);
    } else {
        cli_search(&args);
    }
}

fn cli_status(args: &[String]) {
    let json = args.windows(2).any(|w| w[0] == "--format" && w[1].starts_with("json"));
    let base = base_dir();
    let data = base.join("data");
    let prog = std::fs::read_to_string(data.join("progress.txt")).unwrap_or_default();
    let state: serde_json::Value = std::fs::read_to_string(data.join("state.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let num_docs = open_app(true).map(|a| a.reader.searcher().num_docs()).unwrap_or(0);
    let mut rows = Vec::new();
    for line in prog.lines().skip(2) {
        let c: Vec<&str> = line.split('\t').collect();
        if c.len() >= 9 {
            rows.push(serde_json::json!({
                "root": c[0], "state": c[1], "found": c[2].parse::<u64>().unwrap_or(0), "dirs": c[3].parse::<u64>().unwrap_or(0),
                "dir_errors": c[4].parse::<u64>().unwrap_or(0), "indexed": c[5].parse::<u64>().unwrap_or(0), "to_index": c[6].parse::<u64>().unwrap_or(0),
                "errors": c[7].parse::<u64>().unwrap_or(0), "deleted": c[8].parse::<u64>().unwrap_or(0),
            }));
        }
    }
    let running = rows.iter().any(|r| {
        let s = r["state"].as_str().unwrap_or("");
        s.contains("훑는") || s.contains("읽는") || s.contains("확인")
    });
    let last = state["last_ok_finished"].as_u64().unwrap_or(0);
    if json {
        let o = serde_json::json!({ "num_docs": num_docs, "running": running, "last_index": gui::fmt_date(last), "last_duration_s": state["last_duration"], "roots": rows });
        emit_out(&None, &(o.to_string() + "\n"));
    } else {
        let mut t = format!("색인된 파일 {}개 · {} · 마지막 완료 {}\n", num_docs, if running { "색인 중" } else { "쉬는 중" }, gui::fmt_date(last));
        for r in &rows {
            t.push_str(&format!("{}\t{}\t찾음 {}\t읽음 {}/{}\n", r["root"].as_str().unwrap_or(""), r["state"].as_str().unwrap_or(""), r["found"], r["indexed"], r["to_index"]));
        }
        emit_out(&None, &t);
    }
}

/// 0=끝, 1=오류, 2=창에 요청만 함
fn cli_index(args: &[String]) -> i32 {
    let full = args.iter().any(|a| a == "--full");
    let base = base_dir();
    // 창이 켜져 있으면 색인 담당은 그 창이다 → 요청 파일만 남긴다
    let gui_running = {
        let (schema, _) = build_schema();
        tantivy::Index::open_or_create(match MmapDirectory::open(base.join("data").join("index")) {
            Ok(d) => d,
            Err(e) => {
                emit_out(&None, &format!("오류: {e}\n"));
                return 1;
            }
        }, schema)
        .ok()
        .map(|idx| idx.writer::<TantivyDocument>(50_000_000).is_err())
        .unwrap_or(false)
    };
    if gui_running {
        let _ = std::fs::write(base.join("data").join("index.request"), if full { "full" } else { "update" });
        emit_out(&None, "finder 창이 켜져 있어 그 창에 색인 갱신을 요청했습니다. 진행은 finder-cli --status 로 봅니다.\n");
        return 2;
    }
    let app = match open_app(false) {
        Ok(a) => a,
        Err(e) => {
            emit_out(&None, &format!("오류: {e:#}\n"));
            return 1;
        }
    };
    indexer::start_index(app.clone(), full);
    while app.progress.running.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let i = app.progress.info.lock().unwrap().clone();
    emit_out(&None, &format!("색인 {} · 파일 {}개 · {}초\n", i.phase, app.reader.searcher().num_docs(), i.last_duration));
    if i.phase == "오류" {
        1
    } else {
        0
    }
}
