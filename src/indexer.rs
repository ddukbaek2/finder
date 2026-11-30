//! 저장공간(루트)마다 따로 병렬로 훑고, 바뀐 파일만 읽어 색인한다. 진행도도 저장공간마다 따로 센다.

use crate::App;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tantivy::{TantivyDocument, Term};

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[allow(dead_code)]
fn secs(t: std::io::Result<SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: String,
    pub root: Arc<str>,
    pub ri: usize,
    pub mtime: u64,
    pub ctime: u64,
    pub size: u64,
}

#[derive(Default, Clone)]
pub struct Info {
    pub phase: String,
    pub current: String,
    pub started: u64,
    pub finished: u64,
    pub message: String,
    pub last_ok_finished: u64,
    pub last_duration: u64,
}

/// 저장공간 하나의 진행도
#[derive(Default)]
pub struct RootProg {
    pub root: String,
    /// 연결 확인 중 / 연결 안 됨 / 폴더 훑는 중 / 파일 읽는 중 / 완료 / 중지됨
    pub state: Mutex<String>,
    pub scanned: AtomicU64,
    pub dirs: AtomicU64,
    pub dir_errors: AtomicU64,
    pub to_index: AtomicU64,
    pub indexed: AtomicU64,
    pub deleted: AtomicU64,
    pub errors: AtomicU64,
    pub bytes: AtomicU64,
    pub started: AtomicU64,
    pub finished: AtomicU64,
}

impl RootProg {
    fn set(&self, s: &str) {
        *self.state.lock().unwrap() = s.to_string();
    }
    pub fn state(&self) -> String {
        self.state.lock().unwrap().clone()
    }
}

#[derive(Default)]
pub struct Progress {
    pub running: AtomicBool,
    pub stop: AtomicBool,
    pub paused: AtomicBool,
    pub info: Mutex<Info>,
    pub roots: Mutex<Vec<Arc<RootProg>>>,
}

impl Progress {
    fn reset(&self) {
        self.stop.store(false, Relaxed);
        self.paused.store(false, Relaxed);
        let mut i = self.info.lock().unwrap();
        i.phase.clear();
        i.current.clear();
        i.message.clear();
        i.started = now_secs();
        i.finished = 0;
    }
    fn phase(&self, s: &str) {
        self.info.lock().unwrap().phase = s.to_string();
    }
    pub fn roots(&self) -> Vec<Arc<RootProg>> {
        self.roots.lock().unwrap().clone()
    }
}

/// 일시중지 중이면 풀릴 때까지 기다린다
pub fn wait_if_paused(p: &Progress) {
    while p.paused.load(Relaxed) && !p.stop.load(Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

// ---------- 저장 상태 ----------

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct SavedState {
    last_ok_finished: u64,
    last_duration: u64,
}

pub fn load_state(app: &App) {
    if let Ok(s) = fs::read_to_string(app.data_dir.join("state.json")) {
        if let Ok(st) = serde_json::from_str::<SavedState>(&s) {
            let mut i = app.progress.info.lock().unwrap();
            i.last_ok_finished = st.last_ok_finished;
            i.last_duration = st.last_duration;
        }
    }
}

fn save_state(app: &App) {
    let i = app.progress.info.lock().unwrap();
    let st = SavedState { last_ok_finished: i.last_ok_finished, last_duration: i.last_duration };
    let _ = fs::write(app.data_dir.join("state.json"), serde_json::to_string(&st).unwrap_or_default());
}

// ---------- manifest: 경로 \t 수정시각 \t 크기 ----------

type Manifest = HashMap<String, (u64, u64)>;

fn load_manifest(p: &Path) -> Manifest {
    let mut m = HashMap::new();
    if let Ok(s) = fs::read_to_string(p) {
        for line in s.lines() {
            let mut it = line.rsplitn(3, '\t');
            let (Some(size), Some(mtime), Some(path)) = (it.next(), it.next(), it.next()) else { continue };
            if let (Ok(a), Ok(b)) = (mtime.parse(), size.parse()) {
                m.insert(path.to_string(), (a, b));
            }
        }
    }
    m
}

fn save_manifest(p: &Path, m: &Manifest) -> std::io::Result<()> {
    let mut s = String::with_capacity(m.len() * 80);
    for (k, (a, b)) in m {
        s.push_str(k);
        s.push('\t');
        s.push_str(&a.to_string());
        s.push('\t');
        s.push_str(&b.to_string());
        s.push('\n');
    }
    let tmp = p.with_extension("tmp");
    fs::write(&tmp, s)?;
    fs::rename(&tmp, p)
}

// ---------- 제외 규칙 ----------

struct Excludes {
    names: HashSet<String>,
    prefixes: Vec<String>,
}

impl Excludes {
    fn new(list: &[String]) -> Self {
        let mut names = HashSet::new();
        let mut prefixes = Vec::new();
        for e in list {
            let l = e.trim().to_lowercase();
            let l = if cfg!(windows) { l.replace('/', "\\") } else { l };
            if l.contains(SEP) || (cfg!(windows) && l.contains(':')) {
                let x = l.trim_end_matches(SEP).to_string();
                if !x.is_empty() {
                    prefixes.push(x);
                }
            } else {
                names.insert(l);
            }
        }
        Excludes { names, prefixes }
    }
    fn excluded(&self, path: &Path) -> bool {
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if self.names.contains(&name) {
            return true;
        }
        if !self.prefixes.is_empty() {
            let p = path.to_string_lossy().to_lowercase();
            return self.prefixes.iter().any(|x| p == *x || (p.starts_with(x.as_str()) && p[x.len()..].starts_with(SEP)));
        }
        false
    }
}

// ---------- 폴더 훑기 ----------

struct WalkCtx<'a> {
    prog: &'a Progress,
    exts: &'a HashSet<String>,
    excl: &'a Excludes,
    stop: &'a AtomicBool,
    rp: &'a RootProg,
    ri: usize,
    found: Mutex<Vec<FileEntry>>,
    failed: Mutex<HashSet<String>>,
}

struct DirItem {
    name: std::ffi::OsString,
    is_dir: bool,
    is_reparse: bool,
    size: u64,
    mtime: u64,
    ctime: u64,
}

/// 폴더 안 목록. Windows 는 FindFirstFileExW(LARGE_FETCH) 로 나스에서도 큰 묶음으로 한 번에 받는다.
#[cfg(windows)]
fn list_dir(dir: &Path) -> std::io::Result<Vec<DirItem>> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW};
    let mut pat: Vec<u16> = dir.as_os_str().encode_wide().collect();
    if pat.last() != Some(&(b'\\' as u16)) {
        pat.push(b'\\' as u16);
    }
    pat.push(b'*' as u16);
    pat.push(0);
    let ft = |lo: u32, hi: u32| -> u64 {
        let t = ((hi as u64) << 32) | lo as u64;
        (t / 10_000_000).saturating_sub(11_644_473_600)
    };
    let mut out = Vec::new();
    unsafe {
        let mut d: WIN32_FIND_DATAW = std::mem::zeroed();
        // 1 = FindExInfoBasic, 0 = FindExSearchNameMatch, 2 = FIND_FIRST_EX_LARGE_FETCH
        let h = FindFirstFileExW(pat.as_ptr(), 1, &mut d as *mut _ as *mut _, 0, std::ptr::null(), 2);
        if h == INVALID_HANDLE_VALUE {
            let code = GetLastError();
            if code == 2 || code == 18 {
                return Ok(out); // 비어 있음
            }
            return Err(std::io::Error::from_raw_os_error(code as i32));
        }
        loop {
            let len = d.cFileName.iter().position(|&c| c == 0).unwrap_or(d.cFileName.len());
            let name = &d.cFileName[..len];
            let dot = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
            if !dot {
                out.push(DirItem {
                    name: std::ffi::OsString::from_wide(name),
                    is_dir: d.dwFileAttributes & 0x10 != 0,
                    is_reparse: d.dwFileAttributes & 0x400 != 0,
                    size: ((d.nFileSizeHigh as u64) << 32) | d.nFileSizeLow as u64,
                    mtime: ft(d.ftLastWriteTime.dwLowDateTime, d.ftLastWriteTime.dwHighDateTime),
                    ctime: ft(d.ftCreationTime.dwLowDateTime, d.ftCreationTime.dwHighDateTime),
                });
            }
            if FindNextFileW(h, &mut d) == 0 {
                break;
            }
        }
        FindClose(h);
    }
    Ok(out)
}

#[cfg(not(windows))]
fn list_dir(dir: &Path) -> std::io::Result<Vec<DirItem>> {
    let mut out = Vec::new();
    for ent in fs::read_dir(dir)? {
        let Ok(ent) = ent else { continue };
        let Ok(ft) = ent.file_type() else { continue };
        let md = ent.metadata().ok();
        out.push(DirItem {
            name: ent.file_name(),
            is_dir: ft.is_dir(),
            is_reparse: ft.is_symlink(),
            size: md.as_ref().map(|m| m.len()).unwrap_or(0),
            mtime: md.as_ref().map(|m| secs(m.modified())).unwrap_or(0),
            ctime: md.as_ref().map(|m| secs(m.created())).unwrap_or(0),
        });
    }
    Ok(out)
}

fn walk<'s>(dir: PathBuf, root: Arc<str>, ctx: &'s WalkCtx<'s>, s: &rayon::Scope<'s>) {
    wait_if_paused(ctx.prog);
    if ctx.stop.load(Relaxed) {
        return;
    }
    let items = match list_dir(&dir) {
        Ok(r) => r,
        Err(_) => {
            ctx.rp.dir_errors.fetch_add(1, Relaxed);
            ctx.failed.lock().unwrap().insert(dir.to_string_lossy().to_lowercase());
            return;
        }
    };
    ctx.rp.dirs.fetch_add(1, Relaxed);
    let mut local = Vec::new();
    for it in items {
        if it.is_reparse {
            continue; // 바로가기 폴더(정션/심볼릭 링크)는 따라가지 않는다
        }
        let path = dir.join(&it.name);
        if it.is_dir {
            if !ctx.excl.excluded(&path) {
                let r = root.clone();
                s.spawn(move |s| walk(path, r, ctx, s));
            }
        } else {
            let ok = path.extension().map(|e| ctx.exts.contains(&e.to_string_lossy().to_lowercase())).unwrap_or(false);
            if !ok {
                continue;
            }
            local.push(FileEntry { path: path.to_string_lossy().into_owned(), root: root.clone(), ri: ctx.ri, mtime: it.mtime, ctime: it.ctime, size: it.size });
        }
    }
    if !local.is_empty() {
        ctx.rp.scanned.fetch_add(local.len() as u64, Relaxed);
        ctx.found.lock().unwrap().extend(local);
    }
}

// ---------- 글자 인코딩 ----------

pub fn decode(buf: &[u8]) -> (String, &'static str) {
    if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(&buf[3..]).into_owned(), "UTF-8");
    }
    if buf.starts_with(&[0xFF, 0xFE]) {
        return (encoding_rs::UTF_16LE.decode_without_bom_handling(&buf[2..]).0.into_owned(), "UTF-16");
    }
    if buf.starts_with(&[0xFE, 0xFF]) {
        return (encoding_rs::UTF_16BE.decode_without_bom_handling(&buf[2..]).0.into_owned(), "UTF-16BE");
    }
    let head = &buf[..buf.len().min(8192)];
    if !head.is_empty() {
        let (mut ze, mut zo) = (0usize, 0usize);
        for (i, b) in head.iter().enumerate() {
            if *b == 0 {
                if i % 2 == 0 {
                    ze += 1
                } else {
                    zo += 1
                }
            }
        }
        let half = head.len() / 2 + 1;
        if zo * 10 > half * 3 && ze * 10 < half {
            return (encoding_rs::UTF_16LE.decode_without_bom_handling(buf).0.into_owned(), "UTF-16");
        }
        if ze * 10 > half * 3 && zo * 10 < half {
            return (encoding_rs::UTF_16BE.decode_without_bom_handling(buf).0.into_owned(), "UTF-16BE");
        }
        if (ze + zo) * 100 > head.len() {
            return (String::new(), "이진파일");
        }
    }
    match std::str::from_utf8(buf) {
        Ok(s) => return (s.to_string(), "UTF-8"),
        Err(e) if e.error_len().is_none() => {
            return (String::from_utf8_lossy(&buf[..e.valid_up_to()]).into_owned(), "UTF-8");
        }
        Err(_) => {}
    }
    let mut det = chardetng::EncodingDetector::new();
    let n = buf.len().min(256 * 1024);
    det.feed(&buf[..n], n == buf.len());
    let enc = det.guess(Some(b"kr"), true);
    let (s, _) = enc.decode_without_bom_handling(buf);
    let name = if enc == encoding_rs::EUC_KR { "CP949" } else { enc.name() };
    (s.into_owned(), name)
}

fn read_file(path: &str, max: u64) -> std::io::Result<(String, &'static str)> {
    let f = fs::File::open(path)?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    Ok(decode(&buf))
}

fn make_doc(app: &App, e: &FileEntry, text: &str, enc: &str) -> TantivyDocument {
    let f = &app.f;
    let name = Path::new(&e.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut d = TantivyDocument::default();
    d.add_text(f.path, &e.path);
    d.add_text(f.name, &name);
    d.add_text(f.pathtok, &e.path);
    d.add_text(f.root, &*e.root);
    d.add_text(f.body, text);
    d.add_text(f.words, text);
    d.add_u64(f.mtime, e.mtime);
    d.add_u64(f.ctime, e.ctime);
    d.add_u64(f.size, e.size);
    d.add_text(f.enc, enc);
    d
}

fn under_failed(path_lower: &str, failed: &HashSet<String>) -> bool {
    if failed.is_empty() {
        return false;
    }
    let mut end = path_lower.len();
    while let Some(i) = path_lower[..end].rfind(SEP) {
        if failed.contains(&path_lower[..i]) {
            return true;
        }
        end = i;
    }
    false
}

/// "\\서버" 처럼 공유폴더 없이 서버만 쓴 경우
fn is_server_only(r: &str) -> bool {
    cfg!(windows) && r.starts_with("\\\\") && !r[2..].trim_end_matches('\\').contains('\\')
}

const SEP: char = std::path::MAIN_SEPARATOR;

/// 나스처럼 느린 저장공간인가 (작업자를 더 많이 둔다)
fn is_network(r: &str) -> bool {
    if cfg!(windows) {
        r.starts_with("\\\\")
    } else {
        ["/mnt/", "/media/", "/Volumes/", "/net/", "/run/user/", "/smb/", "/nfs/"].iter().any(|p| r.starts_with(p))
    }
}

/// net view \\서버 로 공유폴더 목록 (관리용 $ 공유 제외)
fn list_shares(server: &str) -> Option<Vec<String>> {
    let mut c = std::process::Command::new("net");
    c.arg("view").arg(server.trim_end_matches('\\'));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let (text, _) = encoding_rs::EUC_KR.decode_without_bom_handling(&out.stdout);
    let mut v = Vec::new();
    for line in text.lines() {
        for kw in [" Disk", " 디스크"] {
            if let Some(pos) = line.find(kw) {
                let name = line[..pos].trim();
                if !name.is_empty() && !name.ends_with('$') {
                    v.push(name.to_string());
                }
                break;
            }
        }
    }
    Some(v)
}

/// 서버만 쓴 루트는 그 안의 공유폴더 전부로 펼친다. (펼친 루트들, 연결 안 돼서 색인을 지우면 안 되는 접두어들)
pub fn expand_roots(roots: &[String]) -> (Vec<String>, Vec<String>) {
    let mut out = Vec::new();
    let mut keep = Vec::new();
    for r in roots {
        if is_server_only(r) {
            match list_shares(r) {
                Some(v) if !v.is_empty() => {
                    for sh in v {
                        out.push(format!("{}\\{}", r.trim_end_matches('\\'), sh));
                    }
                }
                _ => {
                    keep.push(root_prefix(r));
                    out.push(r.clone());
                }
            }
        } else {
            out.push(r.clone());
        }
    }
    (out, keep)
}

fn root_prefix(r: &str) -> String {
    let l = r.to_lowercase();
    if l.ends_with(SEP) {
        l
    } else {
        format!("{l}{SEP}")
    }
}

pub fn start_index(app: Arc<App>, full: bool) -> bool {
    if app.progress.running.swap(true, Relaxed) {
        return false;
    }
    app.progress.reset();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let r = run_index(&app, full);
        let mut i = app.progress.info.lock().unwrap();
        i.finished = now_secs();
        match r {
            Ok(true) => {
                i.phase = "완료".into();
                i.last_ok_finished = i.finished;
                i.last_duration = t0.elapsed().as_secs();
            }
            Ok(false) => i.phase = "중지됨".into(),
            Err(e) => {
                i.phase = "오류".into();
                i.message = format!("{e:#}");
            }
        }
        i.current.clear();
        drop(i);
        save_state(&app);
        app.progress.running.store(false, Relaxed);
    });
    true
}

type ReadMsg = (FileEntry, std::io::Result<(String, &'static str)>);

fn write_progress(path: &Path, rps: &[Arc<RootProg>]) {
    let mut t = format!("갱신 {}\n저장공간\t상태\t찾은 파일\t훑은 폴더\t못 연 폴더\t읽음\t읽을 것\t못 읽음\t지운 것\n", now_secs());
    for r in rps {
        t.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            r.root,
            r.state(),
            r.scanned.load(Relaxed),
            r.dirs.load(Relaxed),
            r.dir_errors.load(Relaxed),
            r.indexed.load(Relaxed),
            r.to_index.load(Relaxed),
            r.errors.load(Relaxed),
            r.deleted.load(Relaxed)
        ));
    }
    let _ = fs::write(path, t);
}

/// Ok(true)=끝까지 완료, Ok(false)=중지됨
fn run_index(app: &App, full: bool) -> anyhow::Result<bool> {
    let cfg = app.config.read().unwrap().clone();
    let p = &app.progress;
    let manifest_path = app.data_dir.join("manifest.tsv");
    p.phase("준비 중");

    let manifest = Mutex::new(if full { HashMap::new() } else { load_manifest(&manifest_path) });
    if full {
        let mut w = app.wr();
        w.delete_all_documents()?;
        w.commit()?;
    }
    p.phase("나스 공유폴더 찾는 중");
    let (roots, keep) = expand_roots(&cfg.roots);
    let rps: Vec<Arc<RootProg>> = roots.iter().map(|r| Arc::new(RootProg { root: r.clone(), ..Default::default() })).collect();
    *p.roots.lock().unwrap() = rps.clone();

    // 설정에서 빠진 저장공간의 색인은 지운다 (연결 안 된 나스 아래는 그대로)
    {
        let mut prefixes: Vec<String> = roots.iter().map(|r| root_prefix(r)).collect();
        prefixes.extend(keep);
        let mut m = manifest.lock().unwrap();
        let gone: Vec<String> = m.keys().filter(|k| !prefixes.iter().any(|pr| k.to_lowercase().starts_with(pr.as_str()))).cloned().collect();
        let w = app.wr();
        for k in &gone {
            w.delete_term(Term::from_field_text(app.f.path, k));
            m.remove(k);
        }
    }

    let exts: HashSet<String> = cfg.extensions.iter().cloned().collect();
    let excl = Excludes::new(&cfg.excludes);
    p.phase("색인 중");
    let (tx, rx) = crossbeam_channel::bounded::<ReadMsg>(512);
    // 저장공간마다 훑은 파일 목록(지워진 파일 판단용)
    let done = AtomicBool::new(false);
    let result: anyhow::Result<()> = std::thread::scope(|ts| {
        for (ri, rp) in rps.iter().enumerate() {
            let tx = tx.clone();
            let (manifest, cfg, exts, excl) = (&manifest, &cfg, &exts, &excl);
            let rp = rp.clone();
            ts.spawn(move || {
                index_root_full(app, ri, &rp, manifest, tx, cfg, exts, excl);
            });
        }
        drop(tx);
        let done_ref = &done;
        let rps_ref = &rps;
        let prog_path = app.data_dir.join("progress.txt");
        ts.spawn(move || {
            while !done_ref.load(Relaxed) {
                write_progress(&prog_path, rps_ref);
                for _ in 0..20 {
                    if done_ref.load(Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            write_progress(&prog_path, rps_ref);
        });
        let mut since = 0usize;
        let mut last = Instant::now();
        let mut n = 0u64;
        for (f, r) in rx {
            n += 1;
            let rp = &rps[f.ri];
            match r {
                Ok((text, enc)) => {
                    let doc = make_doc(app, &f, &text, enc);
                    {
                        let w = app.wr();
                        w.delete_term(Term::from_field_text(app.f.path, &f.path));
                        w.add_document(doc)?;
                    }
                    manifest.lock().unwrap().insert(f.path.clone(), (f.mtime, f.size));
                    rp.indexed.fetch_add(1, Relaxed);
                    since += 1;
                }
                Err(_) => {
                    rp.errors.fetch_add(1, Relaxed);
                    rp.indexed.fetch_add(1, Relaxed);
                }
            }
            if n % 50 == 0 {
                p.info.lock().unwrap().current = f.path.clone();
            }
            if since >= 5000 || (since > 0 && last.elapsed().as_secs() >= 10) {
                app.wr().commit()?;
                save_manifest(&manifest_path, &manifest.lock().unwrap())?;
                since = 0;
                last = Instant::now();
            }
        }
        done.store(true, Relaxed);
        Ok(())
    });
    result?;
    p.phase("저장 중");
    app.wr().commit()?;
    save_manifest(&manifest_path, &manifest.lock().unwrap())?;
    for rp in &rps {
        let s = rp.state();
        if s == "파일 읽는 중" {
            rp.set(if p.stop.load(Relaxed) { "중지됨" } else { "완료" });
        }
        if rp.finished.load(Relaxed) == 0 {
            rp.finished.store(now_secs(), Relaxed);
        }
    }
    Ok(!p.stop.load(Relaxed))
}

/// index_root + 사라진 파일 정리
#[allow(clippy::too_many_arguments)]
fn index_root_full(app: &App, ri: usize, rp: &RootProg, manifest: &Mutex<Manifest>, tx: crossbeam_channel::Sender<ReadMsg>, cfg: &crate::config::Config, exts: &HashSet<String>, excl: &Excludes) {
    let root = rp.root.clone();
    let stop = &app.progress.stop;
    rp.started.store(now_secs(), Relaxed);
    rp.set("연결 확인 중");
    if fs::read_dir(&root).is_err() {
        rp.set(if is_network(&root) { "연결 안 됨 (로그인/마운트 필요 또는 꺼짐)" } else { "연결 안 됨" });
        rp.finished.store(now_secs(), Relaxed);
        return;
    }
    rp.set("폴더 훑는 중");
    // 저장공간마다 따로 작업자를 둔다 (느린 나스가 로컬 하드를 붙잡지 않게)
    let cores = cfg.cores_used();
    let threads = if is_network(&root) { (cores * 2).max(16) } else { (cores * 2).max(2) };
    let pool = match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
        Ok(p) => p,
        Err(_) => {
            rp.set("오류: 작업자를 만들 수 없음");
            return;
        }
    };
    let root_arc: Arc<str> = Arc::from(root.as_str());
    let ctx = WalkCtx { prog: &app.progress, exts, excl, stop, rp, ri, found: Mutex::new(Vec::new()), failed: Mutex::new(HashSet::new()) };
    {
        let ctx = &ctx;
        let r = root_arc.clone();
        pool.scope(move |s| {
            s.spawn(move |s| walk(PathBuf::from(&*r), r.clone(), ctx, s));
        });
    }
    if stop.load(Relaxed) {
        rp.set("중지됨");
        return;
    }
    let found = ctx.found.into_inner().unwrap();
    let failed = ctx.failed.into_inner().unwrap();
    let prefix = root_prefix(&root);
    let todo: Vec<FileEntry> = {
        let mut m = manifest.lock().unwrap();
        let seen: HashSet<&str> = found.iter().map(|f| f.path.as_str()).collect();
        let dels: Vec<String> = m
            .keys()
            .filter(|k| {
                if seen.contains(k.as_str()) {
                    return false;
                }
                let l = k.to_lowercase();
                l.starts_with(prefix.as_str()) && !under_failed(&l, &failed)
            })
            .cloned()
            .collect();
        {
            let w = app.wr();
            for d in &dels {
                w.delete_term(Term::from_field_text(app.f.path, d));
            }
        }
        for d in &dels {
            m.remove(d);
        }
        rp.deleted.store(dels.len() as u64, Relaxed);
        found
            .iter()
            .filter(|f| match m.get(&f.path) {
                Some(&(mt, sz)) => mt != f.mtime || sz != f.size,
                None => true,
            })
            .cloned()
            .collect()
    };
    drop(found);
    rp.to_index.store(todo.len() as u64, Relaxed);
    rp.set("파일 읽는 중");
    let max = cfg.max_file_mb * 1024 * 1024;
    pool.install(|| {
        todo.into_par_iter().for_each_with(tx, |tx, f| {
            wait_if_paused(&app.progress);
            if stop.load(Relaxed) {
                return;
            }
            let r = read_file(&f.path, max);
            if let Ok((t, _)) = &r {
                rp.bytes.fetch_add(t.len() as u64, Relaxed);
            }
            let _ = tx.send((f, r));
        });
    });
    rp.set(if stop.load(Relaxed) { "중지됨" } else { "완료" });
    rp.finished.store(now_secs(), Relaxed);
}

