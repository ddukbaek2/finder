//! 검색어 해석, 결과 스트리밍, 줄 단위 일치 정보, 연관단어

use crate::{tokenize, App};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{AllQuery, BooleanQuery, BoostQuery, Occur, PhraseQuery, Query, RegexQuery, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Value};
use tantivy::{DocAddress, Order, Searcher, TantivyDocument, Term};

#[derive(Default, Clone, Debug)]
pub struct SearchParams {
    pub q: String,
    /// "and"(기본) | "or"
    pub mode: String,
    /// "score"(기본) | "mtime" | "ctime"
    pub sort: String,
    pub path: String,
    pub root: String,
    pub syn: bool,
    pub offset: usize,
    pub limit: usize,
    /// 함께 볼 키워드 (쉼표로 구분) - 검색 조건이 아니라 줄 표시용
    pub extra: String,
    /// 0 = 경로만(줄 분석 안 함, 가장 빠름), 1 = 키워드 줄 번호까지, 2 = 줄 내용까지
    pub detail: u8,
    /// 파일마다 보여 줄 줄 내용 수 (detail 2)
    pub preview: usize,
    /// 키워드마다 적을 줄 번호 최대 수
    pub linenums: usize,
    /// 줄 내용 최대 글자 수
    pub width: usize,
}

impl SearchParams {
    pub fn gui_default() -> Self {
        SearchParams { detail: 2, preview: 6, linenums: 400, width: 260, ..Default::default() }
    }
}

enum Clause {
    Word(String),
    Phrase(String),
}

/// 검색식: 띄어쓰기=AND(또는 "아무 단어" 모드면 OR), AND / OR / NOT, & | !, -단어, "붙은 문장", ( ) 묶기
enum Expr {
    Term(Clause),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
}

#[derive(Debug, PartialEq)]
enum Tok {
    LP,
    RP,
    And,
    Or,
    Not,
    Word(String),
    Phrase(String),
}

fn lex(q: &str) -> Vec<Tok> {
    let chars: Vec<char> = q.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '(' => {
                out.push(Tok::LP);
                i += 1;
            }
            ')' => {
                out.push(Tok::RP);
                i += 1;
            }
            '&' => {
                out.push(Tok::And);
                i += 1;
                while i < chars.len() && chars[i] == '&' {
                    i += 1;
                }
            }
            '|' => {
                out.push(Tok::Or);
                i += 1;
                while i < chars.len() && chars[i] == '|' {
                    i += 1;
                }
            }
            '!' | '-' if i + 1 < chars.len() && !chars[i + 1].is_whitespace() => {
                out.push(Tok::Not);
                i += 1;
            }
            '"' => {
                let start = i + 1;
                let mut j = start;
                while j < chars.len() && chars[j] != '"' {
                    j += 1;
                }
                let t: String = chars[start..j].iter().collect();
                if !t.trim().is_empty() {
                    out.push(Tok::Phrase(t.trim().to_string()));
                }
                i = j + 1;
            }
            _ => {
                let start = i;
                while i < chars.len() && !chars[i].is_whitespace() && !matches!(chars[i], '(' | ')' | '"') {
                    i += 1;
                }
                let w: String = chars[start..i].iter().collect();
                match w.as_str() {
                    "AND" | "그리고" => out.push(Tok::And),
                    "OR" | "또는" => out.push(Tok::Or),
                    "NOT" | "제외" => out.push(Tok::Not),
                    _ => out.push(Tok::Word(w)),
                }
            }
        }
    }
    out
}

struct Parser {
    toks: Vec<Tok>,
    i: usize,
    implicit_or: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }
    fn or_expr(&mut self) -> Option<Expr> {
        let mut v = Vec::new();
        if let Some(e) = self.and_expr() {
            v.push(e);
        }
        while self.peek() == Some(&Tok::Or) {
            self.i += 1;
            if let Some(e) = self.and_expr() {
                v.push(e);
            }
        }
        match v.len() {
            0 => None,
            1 => v.pop(),
            _ => Some(Expr::Or(v)),
        }
    }
    fn and_expr(&mut self) -> Option<Expr> {
        let mut and_v: Vec<Expr> = Vec::new();
        let mut or_v: Vec<Expr> = Vec::new();
        if let Some(e) = self.unary() {
            and_v.push(e);
        }
        loop {
            match self.peek() {
                Some(Tok::And) => {
                    self.i += 1;
                    if let Some(e) = self.unary() {
                        and_v.push(e);
                    }
                }
                Some(Tok::Word(_)) | Some(Tok::Phrase(_)) | Some(Tok::LP) | Some(Tok::Not) => {
                    // 띄어쓰기만 있을 때
                    if self.implicit_or && !matches!(self.peek(), Some(Tok::Not)) {
                        or_v.push(wrap_and(std::mem::take(&mut and_v)));
                    }
                    if let Some(e) = self.unary() {
                        and_v.push(e);
                    }
                }
                _ => break,
            }
        }
        if !and_v.is_empty() {
            or_v.push(wrap_and(and_v));
        }
        or_v.retain(|e| !matches!(e, Expr::And(v) if v.is_empty()));
        match or_v.len() {
            0 => None,
            1 => or_v.pop(),
            _ => Some(Expr::Or(or_v)),
        }
    }
    fn unary(&mut self) -> Option<Expr> {
        match self.peek()? {
            Tok::Not => {
                self.i += 1;
                self.unary().map(|e| Expr::Not(Box::new(e)))
            }
            Tok::LP => {
                self.i += 1;
                let e = self.or_expr();
                if self.peek() == Some(&Tok::RP) {
                    self.i += 1;
                }
                e
            }
            Tok::RP => {
                self.i += 1;
                None
            }
            Tok::Word(_) | Tok::Phrase(_) => {
                let t = std::mem::replace(&mut self.toks[self.i], Tok::LP);
                self.i += 1;
                Some(Expr::Term(match t {
                    Tok::Word(w) => Clause::Word(w),
                    Tok::Phrase(p) => Clause::Phrase(p),
                    _ => unreachable!(),
                }))
            }
            Tok::And | Tok::Or => {
                self.i += 1;
                self.unary()
            }
        }
    }
}

fn wrap_and(mut v: Vec<Expr>) -> Expr {
    if v.len() == 1 {
        v.pop().unwrap()
    } else {
        Expr::And(v)
    }
}

fn parse_expr(q: &str, implicit_or: bool) -> Option<Expr> {
    let mut p = Parser { toks: lex(q), i: 0, implicit_or };
    let mut parts = Vec::new();
    while p.i < p.toks.len() {
        let before = p.i;
        if let Some(e) = p.or_expr() {
            parts.push(e);
        }
        if p.i == before {
            p.i += 1; // 짝 안 맞는 ) 같은 것 건너뛰기
        }
    }
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ => Some(if implicit_or { Expr::Or(parts) } else { Expr::And(parts) }),
    }
}

fn boxed<Q: Query + 'static>(q: Q) -> Box<dyn Query> {
    Box::new(q)
}

/// 한 필드에서 text 를 찾는 질의. 여러 토큰이면 붙어 있는 구절로 찾는다.
pub fn field_query(field: Field, text: &str) -> Option<Box<dyn Query>> {
    let toks = tokenize::bigram_tokens(text);
    if toks.is_empty() {
        return None;
    }
    if toks.len() == 1 {
        let t = &toks[0].2;
        let tq = boxed(TermQuery::new(Term::from_field_text(field, t), IndexRecordOption::WithFreqs));
        let n = t.chars().count();
        let first = t.chars().next().unwrap();
        if tokenize::is_cjk(first) && n == 1 {
            let mut v = vec![(Occur::Should, tq)];
            if let Ok(r) = RegexQuery::from_pattern(&format!("{t}."), field) {
                v.push((Occur::Should, boxed(r)));
            }
            if let Ok(r) = RegexQuery::from_pattern(&format!(".{t}"), field) {
                v.push((Occur::Should, boxed(r)));
            }
            return Some(boxed(BooleanQuery::new(v)));
        }
        if !tokenize::is_cjk(first) && n >= 3 {
            if let Ok(r) = RegexQuery::from_pattern(&format!("{t}.+"), field) {
                return Some(boxed(BooleanQuery::new(vec![(Occur::Should, tq), (Occur::Should, boxed(r))])));
            }
        }
        return Some(tq);
    }
    let terms: Vec<(usize, Term)> = toks.iter().enumerate().map(|(i, t)| (i, Term::from_field_text(field, &t.2))).collect();
    Some(boxed(PhraseQuery::new_with_offset(terms)))
}

fn synonyms_of(app: &App, w: &str) -> Vec<String> {
    let lw = w.to_lowercase();
    let cfg = app.config.read().unwrap();
    for g in &cfg.synonyms {
        if g.iter().any(|x| *x == lw) {
            return g.clone();
        }
    }
    vec![lw]
}

fn clause_texts(app: &App, c: &Clause, syn: bool) -> Vec<String> {
    match c {
        Clause::Word(w) if syn => synonyms_of(app, w),
        Clause::Word(w) => vec![w.to_lowercase()],
        Clause::Phrase(p) => vec![p.to_lowercase()],
    }
}

fn text_query(app: &App, text: &str) -> Option<Box<dyn Query>> {
    let mut v = Vec::new();
    if let Some(q) = field_query(app.f.body, text) {
        v.push((Occur::Should, q));
    }
    if let Some(q) = field_query(app.f.name, text) {
        v.push((Occur::Should, boxed(BoostQuery::new(q, 2.0))));
    }
    match v.len() {
        0 => None,
        1 => Some(v.pop().unwrap().1),
        _ => Some(boxed(BooleanQuery::new(v))),
    }
}

fn expr_query(app: &App, e: &Expr, syn: bool, negated: bool, needles: &mut Vec<String>) -> Option<Box<dyn Query>> {
    match e {
        Expr::Term(c) => {
            let mut v = Vec::new();
            for t in clause_texts(app, c, syn && !negated) {
                if let Some(q) = text_query(app, &t) {
                    v.push((Occur::Should, q));
                    if !negated {
                        needles.push(t);
                    }
                }
            }
            match v.len() {
                0 => None,
                1 => Some(v.pop().unwrap().1),
                _ => Some(boxed(BooleanQuery::new(v))),
            }
        }
        Expr::Not(inner) => {
            let q = expr_query(app, inner, syn, !negated, needles)?;
            Some(boxed(BooleanQuery::new(vec![(Occur::Must, boxed(AllQuery)), (Occur::MustNot, q)])))
        }
        Expr::And(v) => {
            let mut subs = Vec::new();
            let mut has_pos = false;
            for x in v {
                if let Expr::Not(inner) = x {
                    if let Some(q) = expr_query(app, inner, syn, !negated, needles) {
                        subs.push((Occur::MustNot, q));
                    }
                } else if let Some(q) = expr_query(app, x, syn, negated, needles) {
                    subs.push((Occur::Must, q));
                    has_pos = true;
                }
            }
            if subs.is_empty() {
                return None;
            }
            if !has_pos {
                subs.push((Occur::Must, boxed(AllQuery)));
            }
            Some(boxed(BooleanQuery::new(subs)))
        }
        Expr::Or(v) => {
            let subs: Vec<(Occur, Box<dyn Query>)> = v.iter().filter_map(|x| expr_query(app, x, syn, negated, needles)).map(|q| (Occur::Should, q)).collect();
            match subs.len() {
                0 => None,
                _ => Some(boxed(BooleanQuery::new(subs))),
            }
        }
    }
}

/// (질의, 강조할 단어들). 아무 조건도 없으면 None
pub fn build_query(app: &App, p: &SearchParams) -> Option<(Box<dyn Query>, Vec<String>)> {
    let mut needles: Vec<String> = Vec::new();
    let main = parse_expr(&p.q, p.mode == "or").and_then(|e| expr_query(app, &e, p.syn, false, &mut needles));
    let mut subs: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    if let Some(q) = main {
        subs.push((Occur::Must, q));
    }
    for w in p.path.split_whitespace() {
        if let Some(q) = field_query(app.f.pathtok, w) {
            subs.push((Occur::Must, q));
        }
    }
    if !p.root.trim().is_empty() {
        subs.push((Occur::Must, boxed(TermQuery::new(Term::from_field_text(app.f.root, p.root.trim()), IndexRecordOption::Basic))));
    }
    if subs.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    needles.retain(|n| seen.insert(n.clone()));
    Some((boxed(BooleanQuery::new(subs)), needles))
}

fn top_docs(s: &Searcher, q: &dyn Query, sort: &str, offset: usize, limit: usize) -> tantivy::Result<(Vec<DocAddress>, usize)> {
    match sort {
        "mtime" | "ctime" => {
            let c = TopDocs::with_limit(limit).and_offset(offset).order_by_fast_field::<u64>(sort.to_string(), Order::Desc);
            let (v, n) = s.search(q, &(c, Count))?;
            Ok((v.into_iter().map(|x| x.1).collect(), n))
        }
        _ => {
            let (v, n) = s.search(q, &(TopDocs::with_limit(limit).and_offset(offset), Count))?;
            Ok((v.into_iter().map(|x| x.1).collect(), n))
        }
    }
}

pub fn get_str(d: &TantivyDocument, f: Field) -> String {
    d.get_first(f).and_then(|v| v.as_str()).unwrap_or("").to_string()
}
pub fn get_u64(d: &TantivyDocument, f: Field) -> u64 {
    d.get_first(f).and_then(|v| v.as_u64()).unwrap_or(0)
}

fn clip(line: &str, hay: &str, pos: Option<usize>, max: usize) -> String {
    let total = line.chars().count();
    if total <= max {
        return line.to_string();
    }
    let ci = pos.map(|p| hay.get(..p).map(|s| s.chars().count()).unwrap_or(0)).unwrap_or(0);
    let start = ci.saturating_sub(max / 3).min(total.saturating_sub(max));
    let mut s: String = line.chars().skip(start).take(max).collect();
    if start > 0 {
        s.insert(0, '…');
    }
    if start + max < total {
        s.push('…');
    }
    s
}

#[derive(Clone, Debug, Default)]
pub struct KwHit {
    pub kw: String,
    pub count: usize,
    pub lines: Vec<usize>,
    pub extra: bool,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub n: usize,
    pub t: String,
}

#[derive(Clone, Debug, Default)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub dir: String,
    pub size: u64,
    pub mtime: u64,
    pub ctime: u64,
    pub enc: String,
    pub total_lines: usize,
    pub matched_lines: usize,
    pub kws: Vec<KwHit>,
    pub preview: Vec<Line>,
    pub name_match: bool,
}

pub enum Msg {
    Meta { total: usize, needles: Vec<String>, extras: Vec<String>, took_ms: u64 },
    Hit(Hit),
    Done { took_ms: u64 },
    Error(String),
}

pub struct Analysis {
    pub kws: Vec<KwHit>,
    pub preview: Vec<Line>,
    pub matched_lines: usize,
    pub total_lines: usize,
}

/// 본문을 한 줄씩 보며 키워드별 일치 줄 번호와 미리보기 줄을 모은다.
pub fn analyze(body: &str, kws: &[(String, bool)], max_preview: usize, max_lines_per_kw: usize) -> Analysis {
    let need_lower = kws.iter().any(|(k, _)| k.chars().any(|c| c.is_lowercase() || c.is_uppercase()));
    let mut counts = vec![0usize; kws.len()];
    let mut lines: Vec<Vec<usize>> = vec![Vec::new(); kws.len()];
    let mut preview = Vec::new();
    let mut matched = 0usize;
    let mut total = 0usize;
    if !body.is_empty() {
        for (i, raw) in body.split('\n').enumerate() {
            total = i + 1;
            if kws.is_empty() {
                continue;
            }
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let low;
            let hay: &str = if need_lower {
                low = line.to_lowercase();
                &low
            } else {
                line
            };
            let mut first_pos: Option<usize> = None;
            let mut main_hit = false;
            let mut any = false;
            for (k, (kw, extra)) in kws.iter().enumerate() {
                if let Some(pos) = hay.find(kw.as_str()) {
                    any = true;
                    counts[k] += hay.matches(kw.as_str()).count();
                    if lines[k].len() < max_lines_per_kw {
                        lines[k].push(i + 1);
                    }
                    if !extra && !main_hit {
                        main_hit = true;
                        first_pos = Some(pos);
                    } else if first_pos.is_none() {
                        first_pos = Some(pos);
                    }
                }
            }
            if any {
                matched += 1;
                if preview.len() < max_preview {
                    preview.push(Line { n: i + 1, t: clip(line, hay, first_pos, 260) });
                }
            }
        }
        if body.ends_with('\n') {
            total -= 1;
        }
    }
    let kws_out = kws
        .iter()
        .enumerate()
        .filter(|(k, _)| counts[*k] > 0)
        .map(|(k, (kw, extra))| KwHit { kw: kw.clone(), count: counts[k], lines: std::mem::take(&mut lines[k]), extra: *extra })
        .collect();
    Analysis { kws: kws_out, preview, matched_lines: matched, total_lines: total }
}

fn extras_of(p: &SearchParams, needles: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = needles.iter().cloned().collect();
    p.extra
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect()
}

fn make_hit(app: &App, p: &SearchParams, d: &TantivyDocument, kws: &[(String, bool)]) -> Hit {
    let f = &app.f;
    let path = get_str(d, f.path);
    let body = d.get_first(f.body).and_then(|v| v.as_str()).unwrap_or("");
    let a = if p.detail == 0 {
        Analysis { kws: vec![], preview: vec![], matched_lines: 0, total_lines: 0 }
    } else {
        let mut a = analyze(body, kws, if p.detail >= 2 { p.preview } else { 0 }, p.linenums.max(1));
        if p.width > 0 {
            for l in &mut a.preview {
                if l.t.chars().count() > p.width {
                    l.t = l.t.chars().take(p.width).collect::<String>() + "…";
                }
            }
        }
        a
    };
    let name = get_str(d, f.name);
    let lname = name.to_lowercase();
    let name_match = kws.iter().any(|(k, e)| !e && lname.contains(k.as_str()));
    let dir = std::path::Path::new(&path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Hit {
        path,
        name,
        dir,
        size: get_u64(d, f.size),
        mtime: get_u64(d, f.mtime),
        ctime: get_u64(d, f.ctime),
        enc: get_str(d, f.enc),
        total_lines: a.total_lines,
        matched_lines: a.matched_lines,
        kws: a.kws,
        preview: a.preview,
        name_match,
    }
}

/// 결과를 하나씩 바로 흘려보낸다. emit 이 false 를 주면 (새 검색이 시작됨) 멈춘다.
pub fn stream_search(app: &App, p: &SearchParams, emit: &mut dyn FnMut(Msg) -> bool) {
    let t0 = Instant::now();
    let limit = if p.limit == 0 { 200 } else { p.limit.min(5000) };
    let Some((q, needles)) = build_query(app, p) else {
        emit(Msg::Meta { total: 0, needles: vec![], extras: vec![], took_ms: 0 });
        emit(Msg::Done { took_ms: 0 });
        return;
    };
    let extras = extras_of(p, &needles);
    let kws: Vec<(String, bool)> = needles.iter().map(|n| (n.clone(), false)).chain(extras.iter().map(|e| (e.clone(), true))).collect();
    let searcher = app.reader.searcher();
    let (addrs, total) = match top_docs(&searcher, &*q, &p.sort, p.offset, limit) {
        Ok(x) => x,
        Err(e) => {
            emit(Msg::Error(e.to_string()));
            return;
        }
    };
    if !emit(Msg::Meta { total, needles, extras, took_ms: t0.elapsed().as_millis() as u64 }) {
        return;
    }
    for a in addrs {
        let Ok(d) = searcher.doc::<TantivyDocument>(a) else { continue };
        if !emit(Msg::Hit(make_hit(app, p, &d, &kws))) {
            return;
        }
    }
    emit(Msg::Done { took_ms: t0.elapsed().as_millis() as u64 });
}

/// 파일 하나의 일치하는 줄 전부
pub fn lines_of(app: &App, path: &str, kws: &[(String, bool)]) -> Vec<Line> {
    let Some(d) = app.doc_by_path(path) else { return vec![] };
    let body = d.get_first(app.f.body).and_then(|v| v.as_str()).unwrap_or("");
    analyze(body, kws, 20000, 0).preview
}

/// 결과 목록만 (CSV 내보내기, 경로 복사용): (경로, 크기, 만든 날, 고친 날, 인코딩)
pub fn list(app: &App, p: &SearchParams) -> Vec<(String, u64, u64, u64, String)> {
    let Some((q, _)) = build_query(app, p) else { return vec![] };
    let s = app.reader.searcher();
    let Ok((addrs, _)) = top_docs(&s, &*q, &p.sort, 0, 100_000) else { return vec![] };
    let f = &app.f;
    addrs
        .into_iter()
        .filter_map(|a| s.doc::<TantivyDocument>(a).ok())
        .map(|d| (get_str(&d, f.path), get_u64(&d, f.size), get_u64(&d, f.ctime), get_u64(&d, f.mtime), get_str(&d, f.enc)))
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Related {
    /// (단어, 들어 있는 파일 수)
    pub related: Vec<(String, u32)>,
    pub variants: Vec<(String, u32)>,
}

/// 연관단어: 검색된 문서들에 유난히 많이 나오는 단어 + 검색어가 들어간 다른 단어
pub fn related(app: &App, p: &SearchParams) -> Related {
    let Some((q, needles)) = build_query(app, p) else { return Related::default() };
    let s = app.reader.searcher();
    let Ok(top) = s.search(&*q, &TopDocs::with_limit(300)) else { return Related::default() };
    let mut fg: HashMap<String, u32> = HashMap::new();
    let mut var: HashMap<String, u32> = HashMap::new();
    for (_, a) in &top {
        let Ok(d) = s.doc::<TantivyDocument>(*a) else { continue };
        let body = d.get_first(app.f.body).and_then(|v| v.as_str()).unwrap_or("");
        let mut cut = body.len().min(256 * 1024);
        while !body.is_char_boundary(cut) {
            cut -= 1;
        }
        let uniq: HashSet<String> = tokenize::word_tokens(&body[..cut]).into_iter().map(|t| t.2).collect();
        for w in uniq {
            if needles.iter().any(|n| w.contains(n.as_str())) {
                if !needles.contains(&w) {
                    *var.entry(w).or_default() += 1;
                }
            } else if !needles.iter().any(|n| n.contains(w.as_str())) {
                *fg.entry(w).or_default() += 1;
            }
        }
    }
    let fg_n = top.len().max(1) as f64;
    let n_all = s.num_docs().max(1) as f64;
    let min_df = if top.len() >= 20 { 3 } else if top.len() >= 5 { 2 } else { 1 };
    let mut cands: Vec<(String, u32)> = fg.into_iter().filter(|(_, c)| *c >= min_df).collect();
    cands.sort_by(|a, b| b.1.cmp(&a.1));
    cands.truncate(5000);
    let mut scored: Vec<(String, u32, f64)> = cands
        .into_iter()
        .filter_map(|(w, c)| {
            let bg = s.doc_freq(&Term::from_field_text(app.f.words, &w)).unwrap_or(0).max(c as u64) as f64;
            let fp = c as f64 / fg_n;
            let bp = bg / n_all;
            (fp > bp).then(|| (w, c, (fp - bp) * (fp / bp)))
        })
        .collect();
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(40);
    let mut vars: Vec<(String, u32)> = var.into_iter().collect();
    vars.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.len().cmp(&b.0.len())));
    vars.truncate(40);
    Related { related: scored.into_iter().map(|(w, c, _)| (w, c)).collect(), variants: vars }
}
