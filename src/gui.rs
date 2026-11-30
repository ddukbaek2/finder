//! egui 네이티브 화면

use crate::search::{self, Hit, Line, Msg, Related, SearchParams};
use crate::{indexer, App};
use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui::{self, text::LayoutJob, Align, Align2, Color32, FontFamily, FontId, Key, Layout, RichText, Sense, TextFormat};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

enum UiMsg {
    Search(u64, Msg),
    Related(u64, Related),
    Lines(String, Vec<Line>),
    Toast(String),
    Deleted(String, Result<String, String>, bool),
}

struct HitView {
    hit: Hit,
    all: Option<Vec<Line>>,
    loading: bool,
}

struct SettingsForm {
    roots: String,
    excludes: String,
    exts: String,
    max_mb: String,
    auto: String,
    syn: String,
    cores: usize,
}

struct DeleteState {
    idx: usize,
    path: String,
    err: Option<String>,
    busy: bool,
}

enum Act {
    Open(String),
    Folder(String),
    Copy(String),
    Delete(usize),
    AllLines(usize),
    AddQuery(String),
    ToggleExtra(String),
}

pub struct Gui {
    app: Arc<App>,
    tx: Sender<UiMsg>,
    rx: Receiver<UiMsg>,
    gen: Arc<AtomicU64>,
    cur_gen: u64,
    q: String,
    path_f: String,
    root: String,
    mode_or: bool,
    sort: String,
    syn: bool,
    detail: u8,
    extras: Vec<String>,
    results: Vec<HitView>,
    total: usize,
    needles: Vec<String>,
    extras_shown: Vec<String>,
    took: Option<u64>,
    loading: bool,
    dirty_at: Option<Instant>,
    related: Option<Related>,
    related_loading: bool,
    settings: Option<SettingsForm>,
    delete: Option<DeleteState>,
    toast: Option<(String, Instant)>,
    docs_at_search: u64,
    first_frame: bool,
    help_open: bool,
    show_side: bool,
    show_status: bool,
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // 한글 글꼴: OS 마다 있는 것 중 처음 찾은 것
    const UI_FONTS: &[&str] = &[
        "C:\\Windows\\Fonts\\malgun.ttf",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/nanum/NanumGothic.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ];
    const MONO_FONTS: &[&str] = &["C:\\Windows\\Fonts\\consola.ttf", "/System/Library/Fonts/Menlo.ttc", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/dejavu/DejaVuSansMono.ttf"];
    let first = |list: &[&str]| list.iter().find_map(|p| std::fs::read(p).ok());
    if let Some(b) = first(UI_FONTS) {
        fonts.font_data.insert("malgun".into(), egui::FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "malgun".into());
        fonts.families.get_mut(&FontFamily::Monospace).unwrap().push("malgun".into());
    }
    if let Some(b) = first(MONO_FONTS) {
        fonts.font_data.insert("consola".into(), egui::FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "consola".into());
    }
    ctx.set_fonts(fonts);
    apply_theme(ctx);
    ctx.all_styles_mut(|style| {
        use egui::TextStyle::*;
        style.text_styles.insert(Body, FontId::proportional(14.0));
        style.text_styles.insert(Button, FontId::proportional(13.5));
        style.text_styles.insert(Small, FontId::proportional(12.0));
        style.text_styles.insert(Monospace, FontId::monospace(13.0));
        style.text_styles.insert(Heading, FontId::proportional(19.0));
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.combo_width = 120.0;
    });
}

fn apply_theme(ctx: &egui::Context) {
    use egui::{Rounding, Stroke, Visuals};
    fn common(v: &mut Visuals, border: Color32) {
        v.window_rounding = Rounding::same(10.0);
        v.menu_rounding = Rounding::same(8.0);
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.rounding = Rounding::same(6.0);
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, border);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, border);
        v.window_stroke = Stroke::new(1.0, border);
        v.striped = true;
    }
    let mut d = Visuals::dark();
    d.panel_fill = Color32::from_rgb(22, 24, 29);
    d.window_fill = Color32::from_rgb(28, 31, 38);
    d.extreme_bg_color = Color32::from_rgb(14, 16, 20);
    d.faint_bg_color = Color32::from_rgb(27, 30, 37);
    d.code_bg_color = Color32::from_rgb(16, 18, 23);
    d.widgets.noninteractive.bg_fill = d.panel_fill;
    d.widgets.inactive.bg_fill = Color32::from_rgb(36, 40, 49);
    d.widgets.inactive.weak_bg_fill = Color32::from_rgb(36, 40, 49);
    d.widgets.hovered.bg_fill = Color32::from_rgb(46, 52, 64);
    d.widgets.hovered.weak_bg_fill = Color32::from_rgb(46, 52, 64);
    d.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(86, 110, 170));
    d.widgets.active.bg_fill = Color32::from_rgb(56, 64, 80);
    d.widgets.active.weak_bg_fill = Color32::from_rgb(56, 64, 80);
    d.selection.bg_fill = Color32::from_rgb(44, 76, 150);
    d.selection.stroke = Stroke::new(1.0, Color32::from_rgb(170, 196, 255));
    d.hyperlink_color = Color32::from_rgb(108, 157, 255);
    common(&mut d, Color32::from_rgb(42, 47, 58));
    let mut l = Visuals::light();
    l.panel_fill = Color32::from_rgb(250, 251, 252);
    l.window_fill = Color32::WHITE;
    l.extreme_bg_color = Color32::WHITE;
    l.faint_bg_color = Color32::from_rgb(245, 247, 250);
    l.code_bg_color = Color32::from_rgb(245, 247, 250);
    l.widgets.noninteractive.bg_fill = l.panel_fill;
    l.widgets.inactive.bg_fill = Color32::from_rgb(238, 240, 244);
    l.widgets.inactive.weak_bg_fill = Color32::from_rgb(238, 240, 244);
    l.widgets.hovered.bg_fill = Color32::from_rgb(226, 231, 239);
    l.widgets.hovered.weak_bg_fill = Color32::from_rgb(226, 231, 239);
    l.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(140, 170, 235));
    l.widgets.active.bg_fill = Color32::from_rgb(212, 220, 233);
    l.widgets.active.weak_bg_fill = Color32::from_rgb(212, 220, 233);
    l.selection.bg_fill = Color32::from_rgb(206, 222, 255);
    l.selection.stroke = Stroke::new(1.0, Color32::from_rgb(47, 111, 236));
    l.hyperlink_color = Color32::from_rgb(47, 111, 236);
    common(&mut l, Color32::from_rgb(224, 228, 235));
    ctx.set_visuals_of(egui::Theme::Dark, d);
    ctx.set_visuals_of(egui::Theme::Light, l);
}

fn fmt_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1 << 20 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else if n < 1 << 30 {
        format!("{:.1} MB", n as f64 / 1048576.0)
    } else {
        format!("{:.2} GB", n as f64 / 1073741824.0)
    }
}

pub fn fmt_date(t: u64) -> String {
    use chrono::TimeZone;
    if t == 0 {
        return "-".into();
    }
    chrono::Local.timestamp_opt(t as i64, 0).single().map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "-".into())
}

fn num(n: impl Into<u64>) -> String {
    let s = n.into().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

struct Colors {
    mark: Color32,
    mark_fg: Color32,
    xmark: Color32,
    text: Color32,
    weak: Color32,
    code: Color32,
    accent: Color32,
    danger: Color32,
    card: Color32,
    border: Color32,
    ok: Color32,
    warn: Color32,
    bg: Color32,
}

fn colors(ui: &egui::Ui) -> Colors {
    let v = ui.visuals();
    if v.dark_mode {
        Colors {
            mark: Color32::from_rgb(122, 99, 18),
            mark_fg: Color32::from_rgb(255, 246, 213),
            xmark: Color32::from_rgb(31, 90, 53),
            text: v.text_color(),
            weak: v.weak_text_color(),
            code: Color32::from_rgb(16, 18, 23),
            accent: Color32::from_rgb(108, 157, 255),
            danger: Color32::from_rgb(255, 107, 107),
            card: Color32::from_rgb(28, 31, 38),
            border: Color32::from_rgb(42, 47, 58),
            ok: Color32::from_rgb(74, 190, 120),
            warn: Color32::from_rgb(240, 180, 70),
            bg: Color32::from_rgb(17, 19, 23),
        }
    } else {
        Colors {
            mark: Color32::from_rgb(255, 229, 138),
            mark_fg: Color32::from_rgb(29, 33, 39),
            xmark: Color32::from_rgb(201, 240, 214),
            text: v.text_color(),
            weak: v.weak_text_color(),
            code: Color32::from_rgb(245, 247, 250),
            accent: Color32::from_rgb(47, 111, 236),
            danger: Color32::from_rgb(217, 61, 61),
            card: Color32::WHITE,
            border: Color32::from_rgb(224, 228, 235),
            ok: Color32::from_rgb(36, 150, 80),
            warn: Color32::from_rgb(200, 130, 20),
            bg: Color32::from_rgb(242, 244, 247),
        }
    }
}

/// text 안의 키워드를 강조해서 job 에 붙인다. kws: (소문자 키워드, 함께보기 여부)
fn append_hl(job: &mut LayoutJob, text: &str, kws: &[(String, bool)], font: &FontId, c: &Colors, base: Color32) {
    let plain = TextFormat { font_id: font.clone(), color: base, ..Default::default() };
    let low = text.to_lowercase();
    let hay: &str = if low.len() == text.len() { &low } else { text };
    let mut i = 0;
    while i < text.len() {
        let mut best: Option<(usize, usize, bool)> = None;
        for (k, x) in kws {
            if k.is_empty() {
                continue;
            }
            if let Some(p) = hay[i..].find(k.as_str()) {
                let s = i + p;
                if best.map_or(true, |b| s < b.0 || (s == b.0 && k.len() > b.1)) {
                    best = Some((s, k.len(), *x));
                }
            }
        }
        match best {
            Some((s, l, x)) if text.is_char_boundary(s) && text.is_char_boundary(s + l) => {
                if s > i {
                    job.append(&text[i..s], 0.0, plain.clone());
                }
                let fmt = TextFormat {
                    font_id: font.clone(),
                    color: if x { c.text } else { c.mark_fg },
                    background: if x { c.xmark } else { c.mark },
                    ..Default::default()
                };
                job.append(&text[s..s + l], 0.0, fmt);
                i = s + l;
            }
            _ => {
                job.append(&text[i..], 0.0, plain.clone());
                break;
            }
        }
    }
}

fn line_list(ls: &[usize]) -> String {
    let mut s: Vec<String> = ls.iter().take(40).map(|n| num(*n as u64)).collect::<Vec<_>>();
    let mut out = s.join(", ");
    out.push('줄');
    if ls.len() > 40 {
        out.push_str(&format!(" 외 {}곳{}", num((ls.len() - 40) as u64), if ls.len() >= 400 { "+" } else { "" }));
    }
    s.clear();
    out
}

/// 관리자 권한으로 다시 켜고 지금 창은 닫는다 (UAC 확인 창이 뜸)
#[cfg(not(windows))]
fn relaunch_as_admin() {}

#[cfg(windows)]
fn relaunch_as_admin() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut c = std::process::Command::new("powershell");
    c.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &format!("Start-Process -FilePath '{}' -Verb RunAs", exe.display())]);
    if let Ok(dir) = std::env::current_dir() {
        c.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    if c.spawn().is_ok() {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            std::process::exit(0);
        });
    }
}

#[cfg(windows)]
fn open_in_explorer(path: &str, folder: bool) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new("explorer.exe");
    if folder {
        c.raw_arg(format!("/select,\"{path}\""));
    } else {
        c.raw_arg(format!("\"{path}\""));
    }
    c.spawn().map(|_| ())
}
#[cfg(target_os = "macos")]
fn open_in_explorer(path: &str, folder: bool) -> std::io::Result<()> {
    let mut c = std::process::Command::new("open");
    if folder {
        c.arg("-R");
    }
    c.arg(path).spawn().map(|_| ())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_in_explorer(path: &str, folder: bool) -> std::io::Result<()> {
    use std::process::Command;
    if folder {
        // 파일 관리자에서 그 파일 선택 (freedesktop FileManager1). 안 되면 폴더만 연다
        let mut uri = String::from("file://");
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
                uri.push(b as char);
            } else {
                uri.push_str(&format!("%{b:02X}"));
            }
        }
        let ok = Command::new("dbus-send")
            .args(["--session", "--dest=org.freedesktop.FileManager1", "--type=method_call", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems", &format!("array:string:{uri}"), "string:"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Ok(());
        }
        let dir = std::path::Path::new(path).parent().map(|p| p.to_path_buf()).unwrap_or_default();
        return Command::new("xdg-open").arg(dir).spawn().map(|_| ());
    }
    Command::new("xdg-open").arg(path).spawn().map(|_| ())
}

impl Gui {
    pub fn new(cc: &eframe::CreationContext<'_>, app: Arc<App>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let (show_side, show_status) = cc
            .storage
            .map(|st| (eframe::get_value(st, "show_side").unwrap_or(true), eframe::get_value(st, "show_status").unwrap_or(true)))
            .unwrap_or((true, true));
        let (tx, rx) = unbounded();
        // finder.exe 검색어  → 켜자마자 그 말로 검색
        let init_q = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect::<Vec<_>>().join(" ");
        let dirty_at = (!init_q.trim().is_empty()).then(Instant::now);
        Gui {
            app,
            tx,
            rx,
            gen: Arc::new(AtomicU64::new(0)),
            cur_gen: 0,
            q: init_q,
            path_f: String::new(),
            root: String::new(),
            mode_or: false,
            sort: "score".into(),
            detail: 2,
            syn: false,
            extras: vec![],
            results: vec![],
            total: 0,
            needles: vec![],
            extras_shown: vec![],
            took: None,
            loading: false,
            dirty_at,
            related: None,
            related_loading: false,
            settings: None,
            delete: None,
            toast: None,
            docs_at_search: 0,
            first_frame: true,
            help_open: false,
            show_side,
            show_status,
        }
    }

    fn params(&self, offset: usize) -> SearchParams {
        SearchParams {
            q: self.q.clone(),
            mode: if self.mode_or { "or".into() } else { "and".into() },
            sort: self.sort.clone(),
            path: self.path_f.clone(),
            root: self.root.clone(),
            syn: self.syn,
            offset,
            limit: 200,
            extra: self.extras.join(","),
            detail: self.detail,
            ..SearchParams::gui_default()
        }
    }

    fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    fn kws(&self) -> Vec<(String, bool)> {
        self.needles.iter().map(|n| (n.clone(), false)).chain(self.extras_shown.iter().map(|e| (e.clone(), true))).collect()
    }

    fn search(&mut self, ctx: &egui::Context, append: bool) {
        self.dirty_at = None;
        let g = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.cur_gen = g;
        if !append {
            self.results.clear();
            self.total = 0;
            self.took = None;
            self.related = None;
            self.docs_at_search = self.app.reader.searcher().num_docs();
        }
        if self.q.trim().is_empty() && self.path_f.trim().is_empty() && self.root.is_empty() {
            self.loading = false;
            self.needles.clear();
            return;
        }
        self.loading = true;
        let p = self.params(if append { self.results.len() } else { 0 });
        let (app, tx, gen, ctx) = (self.app.clone(), self.tx.clone(), self.gen.clone(), ctx.clone());
        std::thread::spawn(move || {
            search::stream_search(&app, &p, &mut |m| {
                if gen.load(Ordering::SeqCst) != g {
                    return false;
                }
                let _ = tx.send(UiMsg::Search(g, m));
                ctx.request_repaint();
                true
            });
        });
    }

    fn load_related(&mut self, ctx: &egui::Context) {
        self.related_loading = true;
        let mut p = self.params(0);
        p.extra.clear();
        let (app, tx, g, ctx) = (self.app.clone(), self.tx.clone(), self.cur_gen, ctx.clone());
        std::thread::spawn(move || {
            let r = search::related(&app, &p);
            let _ = tx.send(UiMsg::Related(g, r));
            ctx.request_repaint();
        });
    }

    fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                UiMsg::Search(g, m) if g == self.cur_gen => match m {
                    Msg::Meta { total, needles, extras, took_ms } => {
                        self.total = total;
                        self.needles = needles;
                        self.extras_shown = extras;
                        self.took = Some(took_ms);
                    }
                    Msg::Hit(h) => self.results.push(HitView { hit: h, all: None, loading: false }),
                    Msg::Done { took_ms } => {
                        self.loading = false;
                        let first_page = self.results.len() <= 200;
                        if first_page {
                            self.took = Some(took_ms);
                            if self.related.is_none() {
                                self.load_related(ctx);
                            }
                        }
                    }
                    Msg::Error(e) => {
                        self.loading = false;
                        self.toast(format!("검색 오류: {e}"));
                    }
                },
                UiMsg::Search(..) => {}
                UiMsg::Related(g, r) => {
                    if g == self.cur_gen {
                        self.related = Some(r);
                        self.related_loading = false;
                    }
                }
                UiMsg::Lines(path, lines) => {
                    if let Some(v) = self.results.iter_mut().find(|v| v.hit.path == path) {
                        v.all = Some(lines);
                        v.loading = false;
                    }
                }
                UiMsg::Toast(s) => self.toast(s),
                UiMsg::Deleted(path, r, permanent) => match r {
                    Ok(msg) => {
                        if let Some(i) = self.results.iter().position(|v| v.hit.path == path) {
                            self.results.remove(i);
                            self.total = self.total.saturating_sub(1);
                        }
                        self.delete = None;
                        self.toast(msg);
                    }
                    Err(e) => {
                        if let Some(d) = &mut self.delete {
                            d.busy = false;
                            d.err = Some(if permanent { format!("지우지 못했습니다: {e}") } else { format!("휴지통으로 보내지 못했습니다: {e}\n나스 파일은 휴지통이 없을 수 있습니다.") });
                        }
                    }
                },
            }
        }
    }

    fn do_act(&mut self, ctx: &egui::Context, a: Act) {
        match a {
            Act::Open(p) => {
                if !std::path::Path::new(&p).exists() {
                    self.toast("파일이 지금 그 자리에 없습니다 (옮겨졌거나 지워졌거나 나스가 꺼져 있음)");
                } else if let Err(e) = open_in_explorer(&p, false) {
                    self.toast(format!("열지 못했습니다: {e}"));
                }
            }
            Act::Folder(p) => {
                if let Err(e) = open_in_explorer(&p, true) {
                    self.toast(format!("열지 못했습니다: {e}"));
                }
            }
            Act::Copy(p) => {
                ctx.output_mut(|o| o.copied_text = p);
                self.toast("경로를 복사했습니다");
            }
            Act::Delete(i) => {
                if let Some(v) = self.results.get(i) {
                    self.delete = Some(DeleteState { idx: i, path: v.hit.path.clone(), err: None, busy: false });
                }
            }
            Act::AllLines(i) => {
                let kws = self.kws();
                if let Some(v) = self.results.get_mut(i) {
                    v.loading = true;
                    let (app, tx, path, ctx) = (self.app.clone(), self.tx.clone(), v.hit.path.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let lines = search::lines_of(&app, &path, &kws);
                        let _ = tx.send(UiMsg::Lines(path, lines));
                        ctx.request_repaint();
                    });
                }
            }
            Act::AddQuery(w) => {
                self.q = format!("{} {}", self.q.trim(), w).trim().to_string();
                self.extras.retain(|x| *x != w);
                self.search(ctx, false);
            }
            Act::ToggleExtra(w) => {
                if let Some(i) = self.extras.iter().position(|x| *x == w) {
                    self.extras.remove(i);
                } else {
                    self.extras.push(w);
                }
                let keep = self.related.take();
                self.search(ctx, false);
                self.related = keep;
            }
        }
    }

    fn start_delete(&mut self, ctx: &egui::Context, permanent: bool) {
        let Some(d) = &mut self.delete else { return };
        d.busy = true;
        d.err = None;
        let (app, tx, path, ctx) = (self.app.clone(), self.tx.clone(), d.path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let p = std::path::Path::new(&path);
            let r: Result<String, String> = (|| {
                if !p.exists() {
                    app.remove_from_index(&path).map_err(|e| e.to_string())?;
                    return Ok("이미 없는 파일이라 목록에서만 뺐습니다".to_string());
                }
                if permanent {
                    std::fs::remove_file(p).map_err(|e| e.to_string())?;
                } else {
                    trash::delete(p).map_err(|e| e.to_string())?;
                }
                app.remove_from_index(&path).map_err(|e| e.to_string())?;
                Ok(if permanent { "영구 삭제했습니다".to_string() } else { "휴지통으로 보냈습니다".to_string() })
            })();
            let _ = tx.send(UiMsg::Deleted(path, r, permanent));
            ctx.request_repaint();
        });
    }

    fn export_csv(&mut self, ctx: &egui::Context) {
        let name = format!("finder_{}.csv", self.q.trim().chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).take(40).collect::<String>());
        let Some(file) = rfd::FileDialog::new().set_file_name(&name).add_filter("CSV", &["csv"]).save_file() else { return };
        let (app, tx, p, ctx) = (self.app.clone(), self.tx.clone(), self.params(0), ctx.clone());
        self.toast("목록 만드는 중…");
        std::thread::spawn(move || {
            let items = search::list(&app, &p);
            let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
            let mut csv = String::from("\u{feff}경로,파일 이름,폴더,크기(바이트),만든 날,고친 날,인코딩\r\n");
            for (path, size, c, m, enc) in &items {
                let (dir, name) = path.rsplit_once(std::path::MAIN_SEPARATOR).unwrap_or(("", path));
                csv.push_str(&format!("{},{},{},{},{},{},{}\r\n", q(path), q(name), q(dir), size, fmt_date(*c), fmt_date(*m), q(enc)));
            }
            let msg = match std::fs::write(&file, csv) {
                Ok(_) => format!("{}개를 CSV로 저장했습니다", num(items.len() as u64)),
                Err(e) => format!("저장하지 못했습니다: {e}"),
            };
            let _ = tx.send(UiMsg::Toast(msg));
            ctx.request_repaint();
        });
    }

    fn copy_all(&mut self, ctx: &egui::Context) {
        let items = search::list(&self.app, &self.params(0));
        let s = items.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join("\r\n");
        ctx.output_mut(|o| o.copied_text = s);
        self.toast(format!("경로 {}개를 복사했습니다", num(items.len() as u64)));
    }

    fn open_settings(&mut self) {
        let c = self.app.config.read().unwrap().clone();
        self.settings = Some(SettingsForm {
            roots: c.roots.join("\n"),
            excludes: c.excludes.join("\n"),
            exts: c.extensions.join(", "),
            max_mb: c.max_file_mb.to_string(),
            auto: c.auto_rescan_minutes.to_string(),
            syn: c.synonyms.iter().map(|g| g.join(", ")).collect::<Vec<_>>().join("\n"),
            cores: c.cores,
        });
    }

    fn save_settings(&mut self) -> bool {
        let Some(f) = &self.settings else { return false };
        let mut c = self.app.config.read().unwrap().clone();
        c.roots = f.roots.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        c.excludes = f.excludes.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        c.extensions = f.exts.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        c.max_file_mb = f.max_mb.trim().parse().unwrap_or(20);
        c.auto_rescan_minutes = f.auto.trim().parse().unwrap_or(0);
        c.synonyms = f.syn.lines().map(|l| l.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>()).filter(|g| g.len() > 1).collect();
        c.cores = f.cores;
        let c = c.normalized();
        match c.save(&self.app.config_path) {
            Ok(_) => {
                *self.app.config.write().unwrap() = c;
                self.toast("저장했습니다");
                true
            }
            Err(e) => {
                self.toast(format!("저장하지 못했습니다: {e}"));
                false
            }
        }
    }

    fn start_index(&mut self, full: bool) {
        if indexer::start_index(self.app.clone(), full) {
            self.toast(if full { "전체 다시 색인을 시작했습니다" } else { "색인 갱신을 시작했습니다 (바뀐 파일만)" });
        } else {
            self.toast("이미 색인 중입니다");
        }
    }

    // ---------------- 화면 ----------------

    fn top_panel(&mut self, ctx: &egui::Context) {
        let fill = ctx.style().visuals.panel_fill;
        egui::TopBottomPanel::top("top").frame(egui::Frame::none().fill(fill).inner_margin(egui::Margin { left: 16.0, right: 16.0, top: 6.0, bottom: 10.0 })).show(ctx, |ui| {
            let mut go_now = false;
            ui.horizontal(|ui| {
                let w = ui.available_width();
                let r = ui.add_sized(
                    [w, 40.0],
                    egui::TextEdit::singleline(&mut self.q)
                        .hint_text("찾을 말  예) 사과 AND (품종 OR 재배) NOT 초안   · 띄어쓰기=AND · -단어=NOT · \"붙은 문장\"")
                        .font(FontId::proportional(18.0))
                        .margin(egui::vec2(14.0, 8.0)),
                );
                if self.first_frame {
                    r.request_focus();
                }
                if r.changed() {
                    self.dirty_at = Some(Instant::now());
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    go_now = true;
                }
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let mut changed = false;
                if ui.selectable_label(!self.mode_or, "모든 단어").clicked() {
                    self.mode_or = false;
                    changed = true;
                }
                if ui.selectable_label(self.mode_or, "아무 단어").clicked() {
                    self.mode_or = true;
                    changed = true;
                }
                ui.separator();
                ui.label("정렬");
                let sort_name = match self.sort.as_str() {
                    "mtime" => "고친 날 최신",
                    "ctime" => "만든 날 최신",
                    _ => "관련 높은 순",
                };
                egui::ComboBox::new("sort", "").selected_text(sort_name).show_ui(ui, |ui| {
                    for (v, n) in [("score", "관련 높은 순"), ("mtime", "고친 날 최신"), ("ctime", "만든 날 최신")] {
                        if ui.selectable_value(&mut self.sort, v.to_string(), n).clicked() {
                            changed = true;
                        }
                    }
                });
                ui.label("위치");
                let mut roots: Vec<String> = self.app.progress.roots().iter().map(|r| r.root.clone()).collect();
                if roots.is_empty() {
                    roots = self.app.config.read().unwrap().roots.clone();
                }
                let rname = if self.root.is_empty() { "전체".to_string() } else { self.root.clone() };
                egui::ComboBox::new("root", "").selected_text(rname).width(200.0).show_ui(ui, |ui| {
                    if ui.selectable_value(&mut self.root, String::new(), "전체").clicked() {
                        changed = true;
                    }
                    for r in roots {
                        if ui.selectable_value(&mut self.root, r.clone(), r).clicked() {
                            changed = true;
                        }
                    }
                });
                ui.label("경로에");
                if ui.add(egui::TextEdit::singleline(&mut self.path_f).hint_text("예: 회의록").desired_width(140.0)).changed() {
                    self.dirty_at = Some(Instant::now());
                }
                ui.separator();
                ui.label("보기");
                for (v, n, tip) in [(0u8, "경로만", "줄 분석을 건너뛰어 가장 빠름"), (1, "줄 번호까지", "키워드가 몇째 줄에 있는지만"), (2, "줄 내용까지", "일치한 줄 내용도 보여 줌")] {
                    if ui.selectable_label(self.detail == v, n).on_hover_text(tip).clicked() {
                        self.detail = v;
                        changed = true;
                    }
                }
                ui.separator();
                if ui.checkbox(&mut self.syn, "동의어 함께").changed() {
                    changed = true;
                }
                if changed {
                    go_now = true;
                }
            });
            if go_now {
                self.search(ctx, false);
            }
        });
    }

    /// 맨 아래 한 줄: 색인 상태 요약 + 영역 접기/펴기
    fn status_bar(&mut self, ctx: &egui::Context) {
        let app = self.app.clone();
        let p = &app.progress;
        let info = p.info.lock().unwrap().clone();
        let running = p.running.load(Relaxed);
        let paused = p.paused.load(Relaxed);
        let num_docs = app.reader.searcher().num_docs();
        let roots_empty = app.config.read().unwrap().roots.is_empty();
        let (mut ti, mut ix) = (0u64, 0u64);
        for rp in p.roots().iter() {
            ti += rp.to_index.load(Relaxed);
            ix += rp.indexed.load(Relaxed).min(rp.to_index.load(Relaxed));
        }
        let mut reidx = false;
        let mut stop = false;
        let mut research = false;
        let fill = ctx.style().visuals.panel_fill;
        egui::TopBottomPanel::bottom("statusbar").exact_height(30.0).frame(egui::Frame::none().fill(fill).inner_margin(egui::Margin::symmetric(12.0, 0.0))).show(ctx, |ui| {
            let c = colors(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.selectable_label(self.show_side, "연관어").on_hover_text("오른쪽 연관어 영역 접기/펴기").clicked() {
                    self.show_side = !self.show_side;
                }
                if ui.selectable_label(self.show_status, "진행 상황").on_hover_text("저장공간별 진행 영역 접기/펴기").clicked() {
                    self.show_status = !self.show_status;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let col = if info.phase == "오류" {
                        c.danger
                    } else if running && paused {
                        c.warn
                    } else if running {
                        c.accent
                    } else {
                        c.ok
                    };
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, col);
                    let state = if running && paused {
                        format!("일시중지됨 · {}", info.phase)
                    } else if running {
                        format!("색인 중 · {}", info.phase)
                    } else {
                        "쉬는 중".to_string()
                    };
                    ui.label(RichText::new(state).small().color(c.text));
                    if running && ti > 0 {
                        ui.label(RichText::new(format!("{} / {} ({:.0}%)", num(ix), num(ti), ix as f64 * 100.0 / ti as f64)).small().color(c.weak));
                    }
                    ui.label(RichText::new(format!("· 색인된 파일 {}개", num(num_docs))).small().color(c.weak));
                    if !running && info.last_ok_finished > 0 {
                        let d = info.last_duration;
                        ui.label(
                            RichText::new(format!("· 마지막 {} ({} 걸림)", fmt_date(info.last_ok_finished), if d < 60 { format!("{d}초") } else { format!("{}분", d / 60) }))
                                .small()
                                .color(c.weak),
                        );
                    }
                    if roots_empty {
                        ui.label(RichText::new("· 찾을 폴더가 없습니다 → 설정").small().color(c.danger));
                    }
                    if info.phase == "오류" {
                        ui.label(RichText::new(format!("· 색인 오류: {}", info.message)).small().color(c.danger));
                    }
                    if running {
                        if ui.small_button(if paused { "▶ 계속" } else { "⏸ 일시중지" }).clicked() {
                            p.paused.store(!paused, Relaxed);
                        }
                        if ui.small_button("■ 중지").clicked() {
                            stop = true;
                        }
                        if !self.q.trim().is_empty() && num_docs != self.docs_at_search && ui.link(RichText::new("새로 색인된 파일 있음 · 다시 검색").small()).clicked() {
                            research = true;
                        }
                    } else if ui.small_button("지금 색인 갱신").clicked() {
                        reidx = true;
                    }
                });
            });
        });
        if running {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        if reidx {
            self.start_index(false);
        }
        if stop {
            p.stop.store(true, Relaxed);
            self.toast("멈추는 중… (지금까지 한 것은 저장됩니다)");
        }
        if research {
            self.search(ctx, false);
        }
    }

    /// 저장공간별 진행 표 (위 경계를 끌어 높이 조절, 접기 가능)
    fn progress_panel(&mut self, ctx: &egui::Context) {
        let app = self.app.clone();
        let rps = app.progress.roots();
        let running = app.progress.running.load(Relaxed);
        let info = app.progress.info.lock().unwrap().clone();
        let fill = ctx.style().visuals.panel_fill;
        egui::TopBottomPanel::bottom("progress")
            .resizable(true)
            .default_height(150.0)
            .height_range(80.0..=720.0)
            .frame(egui::Frame::none().fill(fill).inner_margin(egui::Margin::symmetric(16.0, 8.0)))
            .show_animated(ctx, self.show_status, |ui| {
                let c = colors(ui);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("×").size(16.0).color(c.weak)).frame(false)).on_hover_text("접기 (아래 상태줄에서 다시 펼침)").clicked() {
                            self.show_status = false;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new("저장공간별 진행").strong());
                            if running {
                                ui.add(egui::Label::new(RichText::new(info.current.clone()).small().color(c.weak)).truncate());
                            }
                        });
                    });
                });
                ui.add_space(2.0);
                if rps.is_empty() {
                    ui.label(RichText::new("아직 색인 기록이 없습니다").small().color(c.weak));
                    return;
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Grid::new("roots").striped(true).num_columns(8).spacing([18.0, 6.0]).min_col_width(40.0).show(ui, |ui| {
                        for h in ["저장공간", "상태", "찾은 파일", "훑은 폴더", "읽음 / 읽을 것", "진행", "못 읽음", "지운 것"] {
                            ui.label(RichText::new(h).small().color(c.weak));
                        }
                        ui.end_row();
                        for rp in &rps {
                            let st = rp.state();
                            let ti = rp.to_index.load(Relaxed);
                            let ix = rp.indexed.load(Relaxed);
                            ui.label(RichText::new(&rp.root).monospace());
                            let col = if st == "완료" {
                                c.ok
                            } else if st.starts_with("연결 안 됨") || st == "중지됨" {
                                c.danger
                            } else {
                                c.accent
                            };
                            ui.label(RichText::new(&st).small().color(col));
                            ui.label(RichText::new(num(rp.scanned.load(Relaxed))).small());
                            let de = rp.dir_errors.load(Relaxed);
                            ui.label(RichText::new(if de > 0 { format!("{} (못 연 폴더 {})", num(rp.dirs.load(Relaxed)), num(de)) } else { num(rp.dirs.load(Relaxed)) }).small());
                            ui.label(RichText::new(format!("{} / {}", num(ix.min(ti)), num(ti))).small());
                            let frac = if st == "완료" { 1.0 } else if ti > 0 { ix as f32 / ti as f32 } else { 0.0 };
                            ui.add(egui::ProgressBar::new(frac).desired_width(170.0).desired_height(12.0).rounding(6.0).fill(col).text(RichText::new(format!("{:.0}%", frac * 100.0)).small()));
                            ui.label(RichText::new(num(rp.errors.load(Relaxed))).small());
                            ui.label(RichText::new(num(rp.deleted.load(Relaxed))).small());
                            ui.end_row();
                        }
                    });
                });
            });
    }

    fn side_panel(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let fill = ctx.style().visuals.panel_fill;
        egui::SidePanel::right("side")
            .resizable(true)
            .default_width(300.0)
            .width_range(200.0..=640.0)
            .frame(egui::Frame::none().fill(fill).inner_margin(egui::Margin::symmetric(14.0, 10.0)))
            .show_animated(ctx, self.show_side, |ui| {
                let c = colors(ui);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("×").size(16.0).color(c.weak)).frame(false)).on_hover_text("접기 (아래 상태줄에서 다시 펼침)").clicked() {
                            self.show_side = false;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new("연관어").size(15.0).strong());
                        });
                    });
                });
                ui.add_space(6.0);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if !self.extras.is_empty() {
                    ui.label(RichText::new("함께 표시하는 키워드").strong());
                    ui.horizontal_wrapped(|ui| {
                        for w in self.extras.clone() {
                            if ui.add(egui::Button::new(RichText::new(format!("{w}  ×")).color(c.text)).fill(c.xmark).rounding(10.0)).on_hover_text("빼기").clicked() {
                                acts.push(Act::ToggleExtra(w));
                            }
                        }
                    });
                    ui.label(RichText::new("결과는 그대로 두고, 이 단어가 몇째 줄에 있는지 초록색으로 같이 보여 줍니다.").small().color(c.weak));
                    ui.separator();
                }
                let chips = |ui: &mut egui::Ui, list: &[(String, u32)], extras: &[String], acts: &mut Vec<Act>| {
                    ui.horizontal_wrapped(|ui| {
                        for (w, df) in list {
                            let on = extras.contains(w);
                            let mut b = egui::Button::new(RichText::new(format!("{w}  {df}"))).rounding(12.0);
                            if on {
                                b = b.fill(c.xmark);
                            }
                            let r = ui.add(b).on_hover_text("누르면 줄 위치 함께 보기 · 오른쪽 클릭하면 검색어에 더하기");
                            if r.clicked() {
                                acts.push(Act::ToggleExtra(w.clone()));
                            }
                            if r.secondary_clicked() {
                                acts.push(Act::AddQuery(w.clone()));
                            }
                        }
                    });
                };
                ui.label(RichText::new("연관 키워드").strong());
                match &self.related {
                    Some(r) if !r.related.is_empty() => chips(ui, &r.related, &self.extras, acts),
                    Some(_) => {
                        ui.label(RichText::new("없음").small().color(c.weak));
                    }
                    None => {
                        ui.label(RichText::new(if self.related_loading && self.loading { "찾는 중…" } else { "검색하면 나옵니다" }).small().color(c.weak));
                    }
                }
                ui.label(
                    RichText::new("검색된 파일들에 유난히 자주 함께 나오는 단어입니다 (숫자=그 단어가 든 파일 수). 누르면 각 파일에서 그 단어가 몇째 줄에 있는지 같이 보여 주고, 오른쪽 클릭하면 검색어에 더합니다.")
                        .small()
                        .color(c.weak),
                );
                ui.add_space(10.0);
                ui.label(RichText::new("검색어가 들어간 단어").strong());
                match &self.related {
                    Some(r) if !r.variants.is_empty() => chips(ui, &r.variants, &self.extras, acts),
                    Some(_) => {
                        ui.label(RichText::new("없음").small().color(c.weak));
                    }
                    None => {
                        ui.label(RichText::new("검색하면 나옵니다").small().color(c.weak));
                    }
                }
                });
            });
    }

    fn central(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let bg = if ctx.style().visuals.dark_mode { Color32::from_rgb(17, 19, 23) } else { Color32::from_rgb(242, 244, 247) };
        egui::CentralPanel::default().frame(egui::Frame::none().fill(bg).inner_margin(egui::Margin { left: 16.0, right: 12.0, top: 10.0, bottom: 4.0 })).show(ctx, |ui| {
            let c = colors(ui);
            let mut more = false;
            let mut csv = false;
            let mut copy_all = false;
            let empty_query = self.q.trim().is_empty() && self.path_f.trim().is_empty() && self.root.is_empty();
            if empty_query {
                let n = self.app.reader.searcher().num_docs();
                ui.add_space(60.0);
                ui.vertical_centered(|ui| {
                    if n == 0 {
                        ui.label(RichText::new("아직 색인된 파일이 없습니다.").color(c.weak));
                        if ui.button("찾을 폴더 정하기").clicked() {
                            self.open_settings();
                        }
                    } else {
                        ui.label(RichText::new(format!("찾을 말을 입력하세요 · 색인된 파일 {}개", num(n))).color(c.weak));
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                let shown = self.results.len();
                let mut s = format!("{}개 파일", num(self.total as u64));
                if self.total > shown {
                    s.push_str(&format!(" 중 {}개 표시", num(shown as u64)));
                }
                if self.loading {
                    s.push_str(" · 불러오는 중…");
                } else if let Some(t) = self.took {
                    s.push_str(&format!(" · {}", if t < 1000 { format!("{t}ms") } else { format!("{:.2}초", t as f64 / 1000.0) }));
                }
                ui.label(RichText::new(s).size(15.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.show_side && ui.button("연관어 펼치기").on_hover_text("연관어 영역 펼치기").clicked() {
                        self.show_side = true;
                    }
                    if self.total > 0 {
                        if ui.button("경로 모두 복사").clicked() {
                            copy_all = true;
                        }
                        if ui.button("목록 CSV로 저장").clicked() {
                            csv = true;
                        }
                    }
                });
            });
            ui.add_space(6.0);
            if !self.loading && self.total == 0 {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("찾는 말이 들어간 파일이 없습니다").color(c.weak)));
            }
            let kws = self.kws();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (i, v) in self.results.iter().enumerate() {
                    card(ui, i, v, &kws, &c, acts);
                    ui.add_space(8.0);
                }
                if !self.loading && self.results.len() < self.total {
                    ui.vertical_centered(|ui| {
                        if ui.button(format!("더 보기 ({}개 남음)", num((self.total - self.results.len()) as u64))).clicked() {
                            more = true;
                        }
                    });
                    ui.add_space(20.0);
                }
            });
            if more {
                self.search(ctx, true);
            }
            if csv {
                self.export_csv(ctx);
            }
            if copy_all {
                self.copy_all(ctx);
            }
        });
    }

    /// 창 테두리를 끌어 크기 바꾸기 (제목줄을 직접 그리므로)
    fn edge_resize(&mut self, ctx: &egui::Context) {
        use egui::viewport::ResizeDirection as D;
        use egui::CursorIcon as C;
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let rect = ctx.screen_rect();
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let m = 6.0;
        let (l, r, t, b) = (pos.x < rect.left() + m, pos.x > rect.right() - m, pos.y < rect.top() + m, pos.y > rect.bottom() - m);
        let dir = match (l, r, t, b) {
            (true, _, true, _) => Some((D::NorthWest, C::ResizeNorthWest)),
            (_, true, true, _) => Some((D::NorthEast, C::ResizeNorthEast)),
            (true, _, _, true) => Some((D::SouthWest, C::ResizeSouthWest)),
            (_, true, _, true) => Some((D::SouthEast, C::ResizeSouthEast)),
            (true, _, _, _) => Some((D::West, C::ResizeWest)),
            (_, true, _, _) => Some((D::East, C::ResizeEast)),
            (_, _, true, _) => Some((D::North, C::ResizeNorth)),
            (_, _, _, true) => Some((D::South, C::ResizeSouth)),
            _ => None,
        };
        if let Some((d, c)) = dir {
            ctx.set_cursor_icon(c);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
            }
        }
    }

    /// 요즘 앱처럼 제목줄 안에 메뉴
    fn title_bar(&mut self, ctx: &egui::Context) {
        let mut act_csv = false;
        let mut act_copy = false;
        egui::TopBottomPanel::top("title").exact_height(36.0).frame(egui::Frame::none().fill(ctx.style().visuals.panel_fill).inner_margin(egui::Margin::symmetric(10.0, 0.0))).show(ctx, |ui| {
            let c = colors(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let wb = |ui: &mut egui::Ui, t: &str, danger: bool| -> bool {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(46.0, 36.0), Sense::click());
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 0.0, if danger { Color32::from_rgb(196, 43, 28) } else { ui.visuals().widgets.hovered.bg_fill });
                    }
                    let col = if danger && r.hovered() { Color32::WHITE } else { ui.visuals().text_color() };
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, t, FontId::proportional(15.0), col);
                    r.clicked()
                };
                if wb(ui, "×", true) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let m = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                if wb(ui, if m { "❐" } else { "□" }, false) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!m));
                }
                if wb(ui, "—", false) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.style_mut().visuals.button_frame = false;
                    ui.label(RichText::new("finder").size(16.0).strong().color(c.accent));
                    ui.add_space(8.0);
                    ui.menu_button("파일", |ui| {
                        if ui.button("목록 CSV로 저장…").clicked() {
                            act_csv = true;
                            ui.close_menu();
                        }
                        if ui.button("경로 모두 복사").clicked() {
                            act_copy = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("끝내기").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.menu_button("색인", |ui| {
                        let running = self.app.progress.running.load(Relaxed);
                        let paused = self.app.progress.paused.load(Relaxed);
                        if ui.add_enabled(!running, egui::Button::new("지금 색인 갱신 (바뀐 것만)")).clicked() {
                            self.start_index(false);
                            ui.close_menu();
                        }
                        if ui.add_enabled(!running, egui::Button::new("전체 다시 색인")).clicked() {
                            self.start_index(true);
                            ui.close_menu();
                        }
                        if ui.add_enabled(running, egui::Button::new(if paused { "▶ 계속" } else { "⏸ 일시중지" })).clicked() {
                            self.app.progress.paused.store(!paused, Relaxed);
                            ui.close_menu();
                        }
                        if ui.add_enabled(running, egui::Button::new("■ 중지")).clicked() {
                            self.app.progress.stop.store(true, Relaxed);
                            self.toast("멈추는 중… (지금까지 한 것은 저장됩니다)");
                            ui.close_menu();
                        }
                        ui.separator();
                        if cfg!(windows) && ui.button("관리자 권한으로 다시 실행").on_hover_text("권한이 없어 못 연 폴더까지 읽습니다").clicked() {
                            relaunch_as_admin();
                            ui.close_menu();
                        }
                    });
                    if ui.add(egui::Button::new("설정").frame(false)).clicked() {
                        self.open_settings();
                    }
                    ui.menu_button("보기", |ui| {
                        ui.checkbox(&mut self.show_side, "연관어 영역 (오른쪽)");
                        ui.checkbox(&mut self.show_status, "저장공간별 진행 영역 (아래)");
                    });
                    ui.menu_button("도움말", |ui| {
                        if ui.button("검색식 도움말").clicked() {
                            self.help_open = true;
                            ui.close_menu();
                        }
                    });
                    // 남는 자리: 끌어서 창 옮기기, 두 번 눌러 최대화
                    let cores = self.app.config.read().unwrap().cores_used();
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(0.0), 36.0), Sense::click_and_drag());
                    ui.painter().text(rect.right_center() - egui::vec2(10.0, 0.0), Align2::RIGHT_CENTER, format!("코어 {}개 중 {}개 사용", crate::config::cpu_count(), cores), FontId::proportional(12.0), c.weak);
                    if resp.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    if resp.double_clicked() {
                        let m = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!m));
                    }
                });
            });
        });
        if act_csv {
            self.export_csv(ctx);
        }
        if act_copy {
            self.copy_all(ctx);
        }
        if self.help_open {
            let mut open = true;
            egui::Window::new("검색식 도움말").open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_TOP, [0.0, 80.0]).show(ctx, |ui| {
                egui::Grid::new("help").num_columns(2).striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                    for (a, b) in [
                        ("사과 과수원", "둘 다 들어간 파일 (띄어쓰기 = AND)"),
                        ("사과 AND 과수원", "위와 같음 (& 도 됨)"),
                        ("사과 OR 배", "하나라도 들어간 파일 (| 도 됨)"),
                        ("사과 NOT 부사", "사과는 있고 부사는 없는 파일 (-부사, !부사 도 됨)"),
                        ("(사과 OR 배) AND 과수원", "괄호로 묶기"),
                        ("\"사과 품종\"", "띄어쓰기까지 그대로 붙은 문장"),
                        ("config", "영문은 앞부분 일치 (configuration 도 찾음)"),
                    ] {
                        ui.label(RichText::new(a).monospace());
                        ui.label(b);
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
                ui.label(RichText::new("파일 이름(제목)과 내용을 모두 찾습니다. 한글은 두 글자 단위로 찾으므로 \"사과\"로 \"사과를\", \"사과나무\"도 나옵니다.").small().weak());
            });
            self.help_open = open;
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        // 설정
        if self.settings.is_some() {
            let mut close = false;
            let mut action: Option<u8> = None; // 1=저장, 2=저장+색인, 3=전체 다시
            egui::Window::new("설정").collapsible(false).resizable(true).default_width(680.0).anchor(Align2::CENTER_TOP, [0.0, 40.0]).show(ctx, |ui| {
                let f = self.settings.as_mut().unwrap();
                ui.label(if cfg!(windows) {
                    "찾을 폴더 (한 줄에 하나 · 드라이브는 D:\\ , 나스는 \\\\나스이름 또는 \\\\나스이름\\공유폴더)"
                } else if cfg!(target_os = "macos") {
                    "찾을 폴더 (한 줄에 하나 · 예: ~/Documents , 나스는 연결한 곳 /Volumes/공유폴더)"
                } else {
                    "찾을 폴더 (한 줄에 하나 · 예: ~/문서 , 나스는 마운트한 곳 /mnt/nas)"
                });
                ui.add(egui::TextEdit::multiline(&mut f.roots).desired_rows(4).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
                if ui.button("폴더 고르기…").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        if !f.roots.trim().is_empty() && !f.roots.ends_with('\n') {
                            f.roots.push('\n');
                        }
                        f.roots.push_str(&dir.to_string_lossy());
                    }
                }
                ui.add_space(6.0);
                ui.label("건너뛸 폴더 (한 줄에 하나 · 이름만 쓰면 어디에 있든 그 이름의 폴더, 전체 경로를 쓰면 그 아래 전부)");
                ui.add(egui::TextEdit::multiline(&mut f.excludes).desired_rows(4).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
                ui.add_space(6.0);
                egui::Grid::new("g").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("확장자 (쉼표로)");
                    ui.text_edit_singleline(&mut f.exts);
                    ui.end_row();
                    ui.label("파일 하나 최대 읽기 (MB)");
                    ui.text_edit_singleline(&mut f.max_mb);
                    ui.end_row();
                    ui.label("사용할 코어 수");
                    let cpus = crate::config::cpu_count();
                    let cur = if f.cores == 0 { format!("자동 ({cpus}개 전부)") } else { format!("{}개", f.cores) };
                    egui::ComboBox::new("cores", "").selected_text(cur).show_ui(ui, |ui| {
                        ui.selectable_value(&mut f.cores, 0, format!("자동 ({cpus}개 전부)"));
                        for n in 1..=cpus {
                            ui.selectable_value(&mut f.cores, n, format!("{n}개"));
                        }
                    });
                    ui.end_row();
                    ui.label("자동 갱신 (분, 0=안 함)");
                    ui.text_edit_singleline(&mut f.auto);
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.label("동의어 묶음 (한 줄에 한 묶음, 쉼표로 · 예: 자동차, 차량, car)");
                ui.add(egui::TextEdit::multiline(&mut f.syn).desired_rows(3).desired_width(f32::INFINITY));
                ui.label(RichText::new(format!("색인 저장 위치: {}", self.app.data_dir.display())).small().weak());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("전체 다시 색인").clicked() {
                        action = Some(3);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(RichText::new("저장하고 색인").strong()).clicked() {
                            action = Some(2);
                        }
                        if ui.button("저장").clicked() {
                            action = Some(1);
                        }
                        if ui.button("닫기").clicked() {
                            close = true;
                        }
                    });
                });
            });
            if let Some(a) = action {
                if self.save_settings() {
                    close = true;
                    if a == 2 {
                        self.start_index(false);
                    } else if a == 3 {
                        self.start_index(true);
                    }
                }
            }
            if close || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.settings = None;
            }
        }
        // 삭제
        if self.delete.is_some() {
            let mut cancel = false;
            let mut go: Option<bool> = None;
            egui::Window::new("파일 삭제").collapsible(false).resizable(false).default_width(520.0).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                let c = colors(ui);
                let d = self.delete.as_ref().unwrap();
                ui.label("이 파일을 휴지통으로 보낼까요?");
                egui::Frame::none().fill(c.code).rounding(6.0).inner_margin(8.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&d.path).monospace()).wrap());
                });
                if let Some(e) = &d.err {
                    ui.label(RichText::new(e).color(c.danger));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!d.busy, |ui| {
                        if ui.button(RichText::new("휴지통으로").strong()).clicked() {
                            go = Some(false);
                        }
                        if d.err.is_some() && ui.button(RichText::new("영구 삭제").color(c.danger)).clicked() {
                            go = Some(true);
                        }
                    });
                    if ui.button("취소").clicked() {
                        cancel = true;
                    }
                });
                let _ = d.idx;
            });
            if let Some(p) = go {
                self.start_delete(ctx, p);
            }
            if cancel || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.delete = None;
            }
        }
        // 알림
        if let Some((s, t)) = &self.toast {
            if t.elapsed() > Duration::from_millis(2600) {
                self.toast = None;
            } else {
                let s = s.clone();
                egui::Area::new(egui::Id::new("toast")).anchor(Align2::CENTER_BOTTOM, [0.0, -24.0]).interactable(false).show(ctx, |ui| {
                    egui::Frame::none().fill(Color32::from_rgba_unmultiplied(30, 30, 30, 235)).rounding(8.0).inner_margin(egui::vec2(14.0, 8.0)).show(ui, |ui| {
                        ui.label(RichText::new(s).color(Color32::WHITE));
                    });
                });
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
    }
}

fn badge(ui: &mut egui::Ui, s: &str, c: &Colors) {
    egui::Frame::none().fill(c.code).stroke(egui::Stroke::new(1.0, c.border)).rounding(9.0).inner_margin(egui::Margin::symmetric(7.0, 1.0)).show(ui, |ui| {
        ui.label(RichText::new(s).small().color(c.weak));
    });
}

fn card(ui: &mut egui::Ui, i: usize, v: &HitView, kws: &[(String, bool)], c: &Colors, acts: &mut Vec<Act>) {
    let h = &v.hit;
    egui::Frame::none().fill(c.card).stroke(egui::Stroke::new(1.0, c.border)).rounding(10.0).inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button(RichText::new("삭제").color(c.danger)).on_hover_text("휴지통으로 보내기").clicked() {
                    acts.push(Act::Delete(i));
                }
                if ui.small_button("경로 복사").clicked() {
                    acts.push(Act::Copy(h.path.clone()));
                }
                if ui.small_button("위치 열기").on_hover_text("탐색기에서 이 파일 선택").clicked() {
                    acts.push(Act::Folder(h.path.clone()));
                }
                if ui.small_button("열기").on_hover_text("기본 프로그램으로 열기").clicked() {
                    acts.push(Act::Open(h.path.clone()));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let mut job = LayoutJob::default();
                    let main_kws: Vec<(String, bool)> = kws.iter().filter(|k| !k.1).cloned().collect();
                    append_hl(&mut job, &h.name, &main_kws, &FontId::proportional(16.5), c, c.text);
                    if ui.add(egui::Label::new(job).sense(Sense::click()).truncate()).on_hover_text("파일 열기").clicked() {
                        acts.push(Act::Open(h.path.clone()));
                    }
                    badge(ui, &h.enc, c);
                    badge(ui, &fmt_size(h.size), c);
                });
            });
        });
        if ui.add(egui::Label::new(RichText::new(&h.dir).color(c.weak)).sense(Sense::click()).wrap()).on_hover_text("파일 위치 열기").clicked() {
            acts.push(Act::Folder(h.path.clone()));
        }
        ui.label(
            RichText::new(format!(
                "만든 날 {} · 고친 날 {} · 총 {}줄 · 일치 {}줄{}",
                fmt_date(h.ctime),
                fmt_date(h.mtime),
                num(h.total_lines as u64),
                num(h.matched_lines as u64),
                if h.name_match { " · 파일 이름 일치" } else { "" }
            ))
            .small()
            .color(c.weak),
        );
        if !h.kws.is_empty() {
            ui.add_space(2.0);
            for k in &h.kws {
                let mut job = LayoutJob::default();
                job.append(
                    &format!(" {} ", k.kw),
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(13.0),
                        color: if k.extra { c.text } else { c.mark_fg },
                        background: if k.extra { c.xmark } else { c.mark },
                        ..Default::default()
                    },
                );
                job.append(&format!("  {}번 · {}", num(k.count as u64), line_list(&k.lines)), 0.0, TextFormat { font_id: FontId::proportional(13.0), color: c.weak, ..Default::default() });
                ui.add(egui::Label::new(job).wrap());
            }
        }
        let lines: &[Line] = v.all.as_deref().unwrap_or(&h.preview);
        if !lines.is_empty() {
            ui.add_space(3.0);
            let draw = |ui: &mut egui::Ui| {
                for l in lines {
                    let mut job = LayoutJob::default();
                    job.append(&format!("{:>6}  ", num(l.n as u64)), 0.0, TextFormat { font_id: FontId::monospace(12.5), color: c.weak, ..Default::default() });
                    append_hl(&mut job, &l.t, kws, &FontId::monospace(12.5), c, c.text);
                    ui.add(egui::Label::new(job).wrap());
                }
            };
            egui::Frame::none().fill(c.code).rounding(8.0).inner_margin(egui::Margin::symmetric(10.0, 6.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if v.all.is_some() {
                    egui::ScrollArea::vertical().id_salt(("all", i)).max_height(420.0).show(ui, draw);
                } else {
                    draw(ui);
                }
            });
        }
        if v.all.is_none() && h.matched_lines > h.preview.len() {
            ui.add_space(2.0);
            let label = if v.loading { "불러오는 중…".to_string() } else { format!("일치하는 줄 모두 보기 ({}줄)", num(h.matched_lines as u64)) };
            if ui.add_enabled(!v.loading, egui::Button::new(RichText::new(label).small())).clicked() {
                acts.push(Act::AllLines(i));
            }
        }
    });
}

impl eframe::App for Gui {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "show_side", &self.show_side);
        eframe::set_value(storage, "show_status", &self.show_status);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain(ctx);
        if let Some(t) = self.dirty_at {
            let wait = Duration::from_millis(120);
            if t.elapsed() >= wait {
                self.search(ctx, false);
            } else {
                ctx.request_repaint_after(wait - t.elapsed());
            }
        }
        if self.settings.is_none() && self.delete.is_none() && ctx.input(|i| i.key_pressed(Key::Escape)) && !self.q.is_empty() {
            self.q.clear();
            self.search(ctx, false);
        }
        let mut acts = Vec::new();
        self.edge_resize(ctx);
        self.title_bar(ctx);
        self.top_panel(ctx);
        self.status_bar(ctx);
        self.progress_panel(ctx);
        self.side_panel(ctx, &mut acts);
        self.central(ctx, &mut acts);
        self.dialogs(ctx);
        for a in acts {
            self.do_act(ctx, a);
        }
        self.first_frame = false;
    }
}
