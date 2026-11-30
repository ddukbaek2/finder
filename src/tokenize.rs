//! 한글/한자/가나는 두 글자(바이그램)로, 영문·숫자는 단어 단위(소문자)로 쪼갠다.
//! 문서와 검색어에 같은 규칙을 쓰므로 "사과" 로 "사과를", "사과나무" 도 찾힌다.

use tantivy::tokenizer::{Token, TokenStream, Tokenizer};

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0xAC00..=0xD7A3   // 한글 음절
        | 0x1100..=0x11FF // 한글 자모
        | 0x3130..=0x318F // 호환 자모 (ㅋㅋ)
        | 0xA960..=0xA97F
        | 0xD7B0..=0xD7FF
        | 0x3040..=0x30FF // 히라가나/가타카나
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF // 한자
        | 0xF900..=0xFAFF
        | 0xFF66..=0xFF9F)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Cjk,
    Word,
    Sep,
}

fn kind(c: char) -> Kind {
    if is_cjk(c) {
        Kind::Cjk
    } else if c.is_alphanumeric() || c == '_' {
        Kind::Word
    } else {
        Kind::Sep
    }
}

const MAX_WORD_CHARS: usize = 64;

/// (byte_from, byte_to, text) 목록. 위치(position)는 목록 순서.
pub fn bigram_tokens(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut run: Vec<(usize, char)> = Vec::new();
    let mut run_kind = Kind::Sep;

    let flush = |run: &mut Vec<(usize, char)>, k: Kind, end: usize, out: &mut Vec<(usize, usize, String)>| {
        if run.is_empty() {
            return;
        }
        match k {
            Kind::Cjk => {
                if run.len() == 1 {
                    let (s, c) = run[0];
                    out.push((s, end, c.to_string()));
                } else {
                    for i in 0..run.len() - 1 {
                        let (s, a) = run[i];
                        let (_, b) = run[i + 1];
                        let e = if i + 2 < run.len() { run[i + 2].0 } else { end };
                        let mut t = String::with_capacity(8);
                        t.push(a);
                        t.push(b);
                        out.push((s, e, t));
                    }
                }
            }
            Kind::Word => {
                if run.len() <= MAX_WORD_CHARS {
                    let s = run[0].0;
                    let t: String = run.iter().flat_map(|(_, c)| c.to_lowercase()).collect();
                    out.push((s, end, t));
                }
            }
            Kind::Sep => {}
        }
        run.clear();
    };

    for (i, c) in text.char_indices() {
        let k = kind(c);
        if k != run_kind {
            flush(&mut run, run_kind, i, &mut out);
            run_kind = k;
        }
        if k != Kind::Sep {
            run.push((i, c));
        }
    }
    flush(&mut run, run_kind, text.len(), &mut out);
    out
}

// 연관단어용 단어 쪼개기: 조사를 대충 떼어낸 단어
const JOSA: &[&str] = &[
    "에서부터", "으로부터", "에게서는", "이라고는", "에서는", "으로는", "이라고", "이라는", "에서도", "까지는", "부터는",
    "에게는", "한테서", "께서는", "입니다", "습니다", "에서", "에게", "한테", "께서", "으로", "까지", "부터", "처럼",
    "보다", "마다", "조차", "이나", "이란", "이며", "이고", "이다", "은", "는", "을", "를", "의", "에", "와", "과",
];

pub fn strip_josa(w: &str) -> &str {
    let n = w.chars().count();
    for j in JOSA {
        if w.ends_with(j) {
            let jn = j.chars().count();
            if n >= jn + 2 {
                return &w[..w.len() - j.len()];
            }
        }
    }
    w
}

/// 연관단어 분석용 단어 목록 (소문자, 조사 제거, 2~20자, 숫자만은 제외)
pub fn word_tokens(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let push = |s: usize, e: usize, out: &mut Vec<(usize, usize, String)>| {
        let raw = &text[s..e];
        let has_cjk = raw.chars().any(is_cjk);
        let w: String = if has_cjk { strip_josa(raw).to_lowercase() } else { raw.to_lowercase() };
        let n = w.chars().count();
        if n >= 2 && n <= 20 && !w.chars().all(|c| c.is_ascii_digit()) {
            out.push((s, e, w));
        }
    };
    for (i, c) in text.char_indices() {
        let k = kind(c);
        if k == Kind::Sep {
            if let Some(s) = start.take() {
                push(s, i, &mut out);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        push(s, text.len(), &mut out);
    }
    out
}

pub struct VecTokenStream {
    tokens: Vec<Token>,
    idx: usize,
}

impl VecTokenStream {
    fn new(list: Vec<(usize, usize, String)>) -> Self {
        let tokens = list
            .into_iter()
            .enumerate()
            .map(|(pos, (s, e, t))| Token { offset_from: s, offset_to: e, position: pos, text: t, position_length: 1 })
            .collect();
        VecTokenStream { tokens, idx: 0 }
    }
}

impl TokenStream for VecTokenStream {
    fn advance(&mut self) -> bool {
        if self.idx < self.tokens.len() {
            self.idx += 1;
            true
        } else {
            false
        }
    }
    fn token(&self) -> &Token {
        &self.tokens[self.idx - 1]
    }
    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.idx - 1]
    }
}

#[derive(Clone, Default)]
pub struct BigramTokenizer;

impl Tokenizer for BigramTokenizer {
    type TokenStream<'a> = VecTokenStream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> VecTokenStream {
        VecTokenStream::new(bigram_tokens(text))
    }
}

#[derive(Clone, Default)]
pub struct WordTokenizer;

impl Tokenizer for WordTokenizer {
    type TokenStream<'a> = VecTokenStream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> VecTokenStream {
        VecTokenStream::new(word_tokens(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bigrams() {
        let t: Vec<String> = bigram_tokens("사과나무를 Config.TXT 삼").into_iter().map(|x| x.2).collect();
        assert_eq!(t, vec!["사과", "과나", "나무", "무를", "config", "txt", "삼"]);
    }
    #[test]
    fn words() {
        let t: Vec<String> = word_tokens("사과나무를 심었다. 회의 결과와 Hello 123").into_iter().map(|x| x.2).collect();
        assert_eq!(t, vec!["사과나무", "심었다", "회의", "결과", "hello"]);
    }
}
