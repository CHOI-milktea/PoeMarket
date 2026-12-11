//! 게임 옵션 문구 틀(stat_descriptions.csd 등)의 한글 문장으로 옵션 줄을 거래소 사전 문구에 잇는다.
//!
//! 문구 틀 한 항목 = 스탯 하나(또는 여럿)를 보여 주는 문장들. 값 범위마다 문장이 따로 있다:
//!   1|#    "[Physical|물리] 피해 {0}% 증가" canonical_line
//!   -99|-1 "[Physical|물리] 피해 {0}% 감소" negate 1      ← 값이 음수면 뒤집어 '감소'로
//!   100    "항상 …"                                     ← 값이 100이면 숫자 없는 문장
//! 거래소 사전에는 보통 그중 한 문장만 있다. 그래서 게임 줄이 어느 문장인지 찾은 뒤, 같은 항목의
//! 다른 문장(대표 문장 먼저)으로도 사전을 찾는다. negate가 서로 다르면 거래소 값은 부호가 반대다.
//!
//! 전에는 이걸 낱말 뒤집기(증가↔감소, 증폭↔감폭)와 '#%의 확률로' 지우기로 흉내 냈다 —
//! 그 방법은 문구 틀로 못 찾을 때의 대비책으로만 남는다 (search.rs lookup_stat).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use crate::watcher::Game;

/// 문장 하나: 거래소 사전 모양('#', '+#')과 negate 표시(값을 뒤집어 보여 주는지 — '감소'로).
/// 값 범위 조건('#|-1')만으로는 뒤집지 않는다: negate가 없으면 게임은 음수를 '-7%'처럼 부호째 보여 준다
/// ('{0:-d}' 형식 등). 그런 문장끼리 오가면 값을 그대로 쓴다.
///
/// 셋째 값: 숫자 없는 문장('항상 점화 유발', '지능 요구사항 없음')이 뜻하는 스탯 값 — 값 범위 조건에서
/// ('100|#' → 100, '-100' → -100). 스탯이 하나뿐인 항목에서만 둔다 (여럿이면 어느 스탯의 조건인지 모른다:
/// '공격으로 출혈 유발 불가'는 셋째 스탯의 조건으로 고르는 문장이다).
/// 넷째 값: 이 문장이 숫자 없는 문장의 넘어갈 곳이 될 수 있으면 그 값 범위 조건 (최소, 최대) —
/// 숫자가 있고 값 변환 규칙(divide_by_one_hundred, milliseconds_to_seconds …)이 없는 문장만.
/// 변환이 있으면 조건의 값(내부 값)과 거래소 값(표시 값)이 달라 정해진 값을 쓸 수 없다.
/// 다섯째 값: 값 범위 조건 원문(스탯마다 하나, 공백으로 이음) — 한글 문장과 영어 문장의 짝을 맞출 때 쓴다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line(
    pub String,
    pub bool,
    #[serde(default)] pub Option<f64>,
    #[serde(default)] pub Option<(f64, f64)>,
    #[serde(default)] pub String,
);

/// 항목 하나: 한글 문장들·대표 문장 번호, 영어 문장들·대표 문장 번호, 로컬 스탯인지(첫 스탯 이름이 local_),
/// 스탯 수, 거래소 번호(스탯 이름들로 계산, `trade_number`. 0이면 없음), 지도 스탯인지(첫 스탯 이름이 map_).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Desc(
    pub Vec<Line>,
    pub usize,
    #[serde(default)] pub Vec<Line>,
    #[serde(default)] pub usize,
    #[serde(default)] pub bool,
    #[serde(default)] pub usize,
    #[serde(default)] pub u32,
    #[serde(default)] pub bool,
);

/// MurmurHash2 (32비트)
pub fn murmur2(data: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1e995;
    let mut h = seed ^ data.len() as u32;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        k = k.wrapping_mul(M);
        k ^= k >> 24;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        if rest.len() == 3 {
            h ^= (rest[2] as u32) << 16;
        }
        if rest.len() >= 2 {
            h ^= (rest[1] as u32) << 8;
        }
        h ^= rest[0] as u32;
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    h
}

/// 문구 틀 항목의 스탯 이름들 → 거래소 번호 ('explicit.stat_N'의 N). 게임이 Shift+Alt+클릭 검색에서 만드는 번호와 같다:
/// 스탯마다 murmur2(이름, 0xc58f1a7b) (= Stats 표의 Hash32 칸), 그것들을 u32 LE로 이어 murmur2(…, 0x02312233).
/// 2026-12-01 영어 문구로 짝지은 정답과 맞대어 POE1 5685/5779·POE2 1662/1724 일치 — 안 맞은 것은 영어 짝이 틀린 것
/// (로컬 '(Local)' 번호, 서판 경험치 등)이거나 거래소에 없는 스탯이었다.
pub fn trade_number(stats: &[&str]) -> u32 {
    let mut b = Vec::with_capacity(stats.len() * 4);
    for s in stats {
        b.extend_from_slice(&murmur2(s.as_bytes(), 0xc58f1a7b).to_le_bytes());
    }
    murmur2(&b, 0x02312233)
}

pub struct StatDesc {
    descs: Vec<Desc>,
    /// 지도 스탯(map_…)의 거래소 번호 — 지도가 아닌 아이템에서 계산 번호 후보를 거를 때
    map_numbers: std::collections::HashSet<u32>,
    /// 뼈대(숫자·부호를 지운 꼴) → (항목, 문장)
    index: HashMap<String, Vec<(u32, u16)>>,
}

impl StatDesc {
    pub fn new(descs: Vec<Desc>) -> StatDesc {
        let mut index: HashMap<String, Vec<(u32, u16)>> = HashMap::new();
        for (d, desc) in descs.iter().enumerate() {
            for (v, line) in desc.0.iter().enumerate() {
                let e = index.entry(skeleton(&line.0)).or_default();
                if !e.iter().any(|&(dd, _)| descs[dd as usize] == *desc) {
                    e.push((d as u32, v as u16)); // 같은 항목이 여러 파일에 있으면 한 번만
                }
            }
        }
        let map_numbers = descs.iter().filter(|d| d.7 && d.6 != 0).map(|d| d.6).collect();
        StatDesc { descs, index, map_numbers }
    }

    /// 거래소 번호가 지도 스탯의 것인가
    pub fn is_map_number(&self, n: u32) -> bool {
        self.map_numbers.contains(&n)
    }

    pub fn len(&self) -> usize {
        self.descs.len()
    }

    /// 게임 줄(롤 범위를 뗀 것) → 거래소 사전에서 찾아볼 문구들 [(문구, 부호 반대, 정해진 거래소 값)].
    /// 정해진 값은 숫자 없는 문장에서 숫자 있는 문장으로 넘어갔을 때만 있다 ('항상 점화 유발' → 100).
    /// 뼈대로 후보 문장을 찾고, 고정 숫자('힘 10당', '3배')와 부호 자리('+#')까지 맞는 문장만 남긴다.
    /// 순서: 그 줄과 같은 문장 → 같은 항목의 다른 문장(대표 문장 먼저). 다른 문장으로는
    /// 부호가 뒤집힌 문장이거나, 숫자 없는 문장('항상 점화 유발') → 숫자 있는 문장('#%의 확률로 점화 유발')일
    /// 때만 넘어간다 — 같은 항목이라도 값마다 뜻이 다른 문장('지역에 아인하르/알바 등장', '행운/불운 적용')이 있다.
    pub fn candidates(&self, line: &str) -> Vec<(String, bool, Option<f64>)> {
        let hits = self.matches(line);
        let mut out: Vec<(String, bool, Option<f64>)> = Vec::new();
        let mut push = |t: &str, neg: bool, val: Option<f64>| {
            if !out.iter().any(|(o, n, _)| o == t && *n == neg) {
                out.push((t.to_string(), neg, val));
            }
        };
        for &(d, v) in &hits {
            let l = &self.descs[d as usize].0[v as usize];
            push(&l.0, false, None);
        }
        for &(d, v) in &hits {
            let desc = &self.descs[d as usize];
            let me = &desc.0[v as usize];
            let me_has = me.0.contains('#');
            let order = std::iter::once(desc.1).chain((0..desc.0.len()).filter(|&i| i != desc.1));
            for i in order {
                let Some(o) = desc.0.get(i) else { continue };
                if i == v as usize || !o.0.contains('#') {
                    continue;
                }
                // 부호가 뒤집힌 문장으로 (값은 줄의 숫자), 또는 숫자 없는 문장 → 숫자 있는 문장으로
                // (값은 그 문장의 조건이 정한 값 — 넘어갈 문장이 값을 뒤집어 보여 주면 거래소 값도 뒤집힌다)
                if me_has && o.1 != me.1 {
                    push(&o.0, true, None);
                } else if let (false, Some(v), Some((lo, hi))) = (me_has, me.2, o.3) {
                    // 부호 영역만 맞춘다: 양수 전용 문장('1|99')엔 양수만, 음수 전용엔 음수만.
                    // 범위 안까지는 보지 않는다 — '항상'(100)은 '#%의 확률로'(1~99) 범위 밖이지만 같은 스탯 값이다
                    let same_side = !(lo >= 1.0 && v <= 0.0) && !(hi <= -1.0 && v >= 0.0);
                    if same_side {
                        push(&o.0, false, Some(if o.1 { -v } else { v }));
                    }
                }
            }
        }
        out
    }

    /// 게임 줄(롤 범위를 뗀 것)과 글자 그대로 맞는 한글 문장들 (항목 번호, 문장 번호)
    pub fn matches(&self, line: &str) -> Vec<(u32, u16)> {
        let Some(hits) = self.index.get(&skeleton(line)) else { return Vec::new() };
        hits.iter().copied().filter(|&(d, v)| fits(&self.descs[d as usize].0[v as usize].0, line)).collect()
    }

    pub fn desc(&self, d: u32) -> &Desc {
        &self.descs[d as usize]
    }

    /// 모든 문장 (비교 시험용)
    #[allow(dead_code)]
    pub fn all(&self) -> &[Desc] {
        &self.descs
    }
}

/// 숫자(소수 포함)와 '#'을 '#' 하나로, 그 바로 앞 부호(+/-)는 지운다.
/// 게임 줄 '+37% 냉기 저항'과 사전 모양 '+#% 냉기 저항'이 같은 뼈대 '#% 냉기 저항'이 된다.
/// '1-34'는 '##'(뒤 수의 '-'를 부호로 먹는다) — 문구 틀 '{0}-{1}'도 똑같이 '##'.
pub fn skeleton(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let numlike = |ch: char| ch.is_ascii_digit() || ch == '#';
    while i < c.len() {
        let ch = c[i];
        if (ch == '+' || ch == '-') && c.get(i + 1).is_some_and(|n| numlike(*n)) {
            i += 1;
            continue;
        }
        if ch == '#' {
            out.push('#');
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() {
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < c.len() && c[i] == '.' && c[i + 1].is_ascii_digit() {
                i += 1;
                while i < c.len() && c[i].is_ascii_digit() {
                    i += 1;
                }
            }
            out.push('#');
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// 문장(사전 모양)이 게임 줄과 글자 그대로 맞는지: '#'은 수 하나(앞 '-'·자릿수 쉼표·소수 허용),
/// '+#'은 부호 있는 수, 나머지 글자(고정 숫자 포함)는 똑같아야 한다.
pub fn fits(template: &str, line: &str) -> bool {
    let t: Vec<char> = template.chars().collect();
    let l: Vec<char> = line.chars().collect();
    let (mut i, mut j) = (0, 0);
    while i < t.len() {
        if t[i] == '+' && t.get(i + 1) == Some(&'#') {
            if !matches!(l.get(j), Some('+') | Some('-')) {
                return false;
            }
            j += 1;
            i += 1;
            continue;
        }
        if t[i] == '#' {
            if l.get(j) == Some(&'-') && l.get(j + 1).is_some_and(|c| c.is_ascii_digit()) {
                j += 1;
            }
            if !l.get(j).is_some_and(|c| c.is_ascii_digit()) {
                return false;
            }
            while j < l.len() && (l[j].is_ascii_digit() || (l[j] == ',' && l.get(j + 1).is_some_and(|c| c.is_ascii_digit()))) {
                j += 1;
            }
            if l.get(j) == Some(&'.') && l.get(j + 1).is_some_and(|c| c.is_ascii_digit()) {
                j += 1;
                while j < l.len() && l[j].is_ascii_digit() {
                    j += 1;
                }
            }
            i += 1;
            continue;
        }
        if l.get(j) != Some(&t[i]) {
            return false;
        }
        i += 1;
        j += 1;
    }
    j == l.len()
}


/// 값 범위 조건이 정하는 값: '100' → 100, '100|#' → 100(이상), '#|-1' → -1(이하), '5|5' → 5.
/// '#'(아무 값)·'!0'(0이 아님)·양쪽이 다른 범위는 값을 못 정한다.
fn cond_value(cond: &str) -> Option<f64> {
    match cond.split_once('|') {
        None => cond.parse().ok(),
        Some(("#", hi)) => hi.parse().ok().filter(|v: &f64| *v < 0.0),
        Some((lo, "#")) => lo.parse().ok().filter(|v: &f64| *v > 0.0),
        Some((lo, hi)) if lo == hi => lo.parse().ok(),
        _ => None,
    }
}

/// 값 범위 조건 → (최소, 최대). '#'·'!N'은 아무 값.
fn cond_range(cond: &str) -> (f64, f64) {
    let num = |s: &str, d: f64| if s == "#" { d } else { s.parse().unwrap_or(d) };
    if cond.starts_with('!') {
        return (f64::MIN, f64::MAX);
    }
    match cond.split_once('|') {
        None if cond == "#" => (f64::MIN, f64::MAX),
        None => {
            let v = num(cond, 0.0);
            (v, v)
        }
        Some((lo, hi)) => (num(lo, f64::MIN), num(hi, f64::MAX)),
    }
}

/// '[Physical|물리]' → '물리', '[Physical]' → 'Physical'
pub fn strip_markup(s: &str) -> String {
    let s = strip_tags(s);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find(']') else { break };
        out.push_str(&rest[..open]);
        let inner = &rest[open + 1..open + close];
        out.push_str(inner.rsplit('|').next().unwrap_or(inner));
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// 서식 표시 '<enchanted>{무리 규모 {0}% 감소}' → '무리 규모 {0}% 감소'. 안쪽에 자리표시 '{0}'가 있어 짝 맞는 '}'까지.
/// (POE1 문구 틀에만 2천 개 넘게 있다 — enchanted, craftingdefences, nemesismod … 게임 화면·클립보드엔 안쪽 글자만 나온다)
fn strip_tags(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '<' {
            let mut j = i + 1;
            while j < c.len() && c[j].is_ascii_alphanumeric() {
                j += 1;
            }
            if j > i + 1 && j + 1 < c.len() && c[j] == '>' && c[j + 1] == '{' {
                let (start, mut k, mut depth) = (j + 2, j + 2, 1);
                while k < c.len() {
                    match c[k] {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                if depth == 0 {
                    out.push_str(&strip_tags(&c[start..k].iter().collect::<String>()));
                    i = k + 1;
                    continue;
                }
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// 문구 틀 문장 → 거래소 사전 모양. 자리표시 '{0}'·'{}' → '#', '{0:+d}' → '+#', '{{'·'}}' → 괄호 그대로,
/// '\n' → 줄바꿈 (여러 줄 옵션), 표시 '[A|B]' → B.
pub fn trade_form(template: &str) -> String {
    let s = strip_markup(&template.replace("\\n", "\n"));
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '{' if c.get(i + 1) == Some(&'{') => {
                out.push('{');
                i += 2;
            }
            '}' if c.get(i + 1) == Some(&'}') => {
                out.push('}');
                i += 2;
            }
            '{' => match c[i..].iter().position(|&x| x == '}') {
                Some(end) => {
                    let inner: String = c[i + 1..i + end].iter().collect();
                    let fmt = inner.split_once(':').map(|(_, f)| f).unwrap_or("");
                    out.push_str(if fmt.contains('+') { "+#" } else { "#" });
                    i += end + 1;
                }
                None => {
                    out.push('{');
                    i += 1;
                }
            },
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// .csd 파일 하나(UTF-16을 푼 글)에서 한글 문장들
pub fn parse_csd(text: &str) -> Vec<Desc> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].trim_start().starts_with("description") {
            i += 1;
            continue;
        }
        // 이 항목의 끝 (다음 머리줄까지)
        let mut end = i + 1;
        while end < lines.len() {
            let t = lines[end].trim_start();
            if t.starts_with("description") || t.starts_with("no_description") || t.starts_with("include") {
                break;
            }
            end += 1;
        }
        if let Some(d) = parse_block(&lines[i + 1..end]) {
            out.push(d);
        }
        i = end;
    }
    out
}

/// `parse_csd`와 같되 항목마다 스탯 이름들과 한글 문장마다 값 변환 규칙 원문('negate 1 divide_by_one_hundred 2')도
/// (점검 시험용: 옵션 표의 스탯 이름으로 문장을 찾고, 시험 아이템의 줄을 게임처럼 만들 때)
#[cfg(test)]
pub fn parse_csd_named(text: &str) -> Vec<(Vec<String>, Desc, Vec<String>)> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].trim_start().starts_with("description") {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < lines.len() {
            let t = lines[end].trim_start();
            if t.starts_with("description") || t.starts_with("no_description") || t.starts_with("include") {
                break;
            }
            end += 1;
        }
        let block = &lines[i + 1..end];
        if let Some(d) = parse_block(block) {
            let mut head = block[0].split_whitespace();
            let n: usize = head.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            // 한글 문장 차례 그대로 (parse_lines가 건너뛰는 줄은 똑같이 건너뛴다)
            let k = block.iter().position(|l| l.trim() == "lang \"Korean\"").unwrap_or(0);
            let count: usize = block.get(k + 1).and_then(|l| l.trim().parse().ok()).unwrap_or(0);
            let handlers = block
                .iter()
                .skip(k + 2)
                .take(count)
                .take_while(|raw| !raw.trim_start().starts_with("lang "))
                .filter_map(|raw| {
                    let (a, b) = (raw.find('"')?, raw.rfind('"')?);
                    (b > a && !trade_form(&raw[a + 1..b]).trim().is_empty()).then(|| raw[b + 1..].trim().to_string())
                })
                .collect();
            out.push((head.take(n).map(str::to_string).collect(), d, handlers));
        }
        i = end;
    }
    out
}

/// 항목 하나: 첫 줄 '스탯 수 스탯1 스탯2 …', 그다음 영어 구역(개수 줄 + 문장 줄), 'lang "Korean"' 구역
fn parse_block(block: &[&str]) -> Option<Desc> {
    let mut head = block.first()?.split_whitespace();
    let n_stats: usize = head.next()?.parse().ok()?;
    let names: Vec<&str> = head.take(n_stats).collect();
    let local = names.first().is_some_and(|s| s.starts_with("local_"));
    let map = names.first().is_some_and(|s| s.starts_with("map_"));
    let number = if names.len() == n_stats && n_stats > 0 { trade_number(&names) } else { 0 };
    let k = block.iter().position(|l| l.trim() == "lang \"Korean\"")?;
    let (ko, ko_canon) = parse_lines(&block[k + 1..], n_stats)?;
    let (en, en_canon) = parse_lines(&block[1..], n_stats).unwrap_or_default();
    Some(Desc(ko, ko_canon, en, en_canon, local, n_stats, number, map))
}

/// 개수 줄 다음 그만큼의 문장 줄 → (문장들, 대표 문장 번호)
fn parse_lines(block: &[&str], n_stats: usize) -> Option<(Vec<Line>, usize)> {
    let count: usize = block.first()?.trim().parse().ok()?;
    let mut lines = Vec::with_capacity(count);
    let mut canonical = None;
    for raw in block.iter().skip(1).take(count) {
        if raw.trim_start().starts_with("lang ") {
            break;
        }
        let (Some(a), Some(b)) = (raw.find('"'), raw.rfind('"')) else { continue };
        if b <= a {
            continue;
        }
        let text = trade_form(&raw[a + 1..b]);
        let handlers: Vec<&str> = raw[b + 1..].split_whitespace().collect();
        let negated = handlers.iter().any(|h| *h == "negate" || *h == "negate_and_double");
        let cond = raw[..a].split_whitespace().next().unwrap_or("#");
        let fixed = (n_stats == 1 && !text.contains('#')).then(|| cond_value(cond)).flatten();
        // 값 변환 규칙: negate·canonical_line·reminderstring(과 그 이름)·markup이 아닌 낱말
        let transforms = handlers.iter().any(|h| {
            h.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && !matches!(*h, "negate" | "canonical_line" | "reminderstring" | "markup")
                && !h.starts_with("ReminderText")
        });
        let target = (n_stats == 1 && text.contains('#') && !transforms).then(|| cond_range(cond));
        if handlers.contains(&"canonical_line") && canonical.is_none() {
            canonical = Some(lines.len());
        }
        if !text.trim().is_empty() {
            let conds = raw[..a].split_whitespace().collect::<Vec<_>>().join(" ");
            lines.push(Line(text, negated, fixed, target, conds));
        }
    }
    if lines.is_empty() {
        return None;
    }
    // 대표 문장 표시가 없으면 뒤집지 않는 첫 문장
    let canonical = canonical.filter(|&c| c < lines.len()).or_else(|| lines.iter().position(|l| !l.1)).unwrap_or(0);
    Some((lines, canonical))
}

/// 문구 틀 파일들 (게임별 경로 앞부분은 client.rs가 붙인다). 아이템 옵션이 나오는 것만 — 스킬·몬스터용은 뺀다.
pub const FILES: [&str; 21] = [
    "stat_descriptions",
    "map_stat_descriptions",
    "endgame_map_stat_descriptions",
    "atlas_stat_descriptions",
    "heist_equipment_stat_descriptions",
    "sanctum_relic_stat_descriptions",
    "expedition_relic_stat_descriptions",
    "expedition_relic_special_stat_descriptions",
    "tincture_stat_descriptions",
    "sentinel_stat_descriptions",
    "graft_stat_descriptions",
    "necropolis_stat_descriptions",
    "village_stat_descriptions",
    "deepwater_explicit_stat_descriptions",
    "deepwater_implicit_stat_descriptions",
    "deepwater_stat_descriptions",
    "deepwater_applied_adjacent_stat_descriptions",
    "atlas_relic_stat_descriptions",
    "legion_stat_descriptions",
    "passive_skill_stat_descriptions",
    "tablet_stat_descriptions", // POE2 서판 (POE1엔 없다 — 없는 파일은 건너뛴다)
];

// ---------------- 실행 중인 것 ----------------

fn slot() -> &'static RwLock<HashMap<Game, Arc<StatDesc>>> {
    static S: OnceLock<RwLock<HashMap<Game, Arc<StatDesc>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// 게임 데이터에서 읽은 문구 틀을 건다 (작업 스레드)
pub fn install(game: Game, sd: StatDesc) {
    if let Ok(mut m) = slot().write() {
        m.insert(game, Arc::new(sd));
    }
}

/// 게임을 끄거나 바꿀 때 그 게임의 문구 틀을 내린다 (POE1 약 19MB). 다시 켜면 디스크 캐시에서 다시 건다
pub fn remove(game: Game) {
    if let Ok(mut m) = slot().write() {
        m.remove(&game);
    }
}

/// 지금 쓸 문구 틀 (게임 데이터를 아직 못 읽었으면 None → 기존 대조만)
pub fn get(game: Game) -> Option<Arc<StatDesc>> {
    slot().read().ok()?.get(&game).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_and_forms() {
        assert_eq!(skeleton("+37% 냉기 저항"), "#% 냉기 저항");
        assert_eq!(skeleton("+#% 냉기 저항"), "#% 냉기 저항");
        assert_eq!(skeleton("1-34 추가 물리 피해"), skeleton("#-# 추가 물리 피해"));
        assert_eq!(skeleton("1~34 추가"), "#~# 추가");
        assert_eq!(skeleton("초당 생명력 0.5% 재생"), "초당 생명력 #% 재생");
        assert_eq!(trade_form("[Physical|물리] 피해 {0}% 증가"), "물리 피해 #% 증가");
        assert_eq!(trade_form("생명력 최대치 {0:+d}"), "생명력 최대치 +#");
        assert_eq!(trade_form("{}~{} 추가 [Fire|화염] 피해"), "#~# 추가 화염 피해");
        assert_eq!(trade_form("{{룬 몬스터가 {0}"), "{룬 몬스터가 #");
        assert_eq!(trade_form("첫 줄\\n둘째 줄 {0}"), "첫 줄\n둘째 줄 #");
    }

    const SAMPLE: &str = "description\n\t2 local_physical_damage_+% local_weapon_no_physical_damage\n\t2\n\t\t1|# 0 \"{0}% increased [Physical] Damage\" canonical_line\n\t\t-99|-1 0 \"{0}% reduced [Physical] Damage\" negate 1\nlang \"Korean\"\n\t3\n\t\t# 1|# \"[Physical|물리] 피해 없음\"\n\t\t1|# 0 \"[Physical|물리] 피해 {0}% 증가\" canonical_line\n\t\t-99|-1 0 \"[Physical|물리] 피해 {0}% 감소\" negate 1\nlang \"Japanese\"\n\t1\n\t\t# \"x\"\ndescription\n\t1 base_maximum_life\n\t1\n\t\t# \"{0:+d} to maximum Life\"\nlang \"Korean\"\n\t1\n\t\t# \"생명력 최대치 {0:+d}\"\n";

    #[test]
    fn parse_and_candidates() {
        let d = parse_csd(SAMPLE);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].1, 1); // canonical_line
        assert_eq!((d[0].0[2].0.as_str(), d[0].0[2].1, d[0].0[2].2), ("물리 피해 #% 감소", true, None));
        // 스탯이 둘인 항목의 숫자 없는 문장은 값을 정하지 않는다
        assert_eq!((d[0].0[0].0.as_str(), d[0].0[0].2), ("물리 피해 없음", None));
        // 영어 문장·짝 맞출 조건·로컬 스탯
        assert_eq!(d[0].2[0].0, "#% increased Physical Damage");
        assert_eq!(d[0].0[2].4, "-99|-1 0");
        assert_eq!(d[0].2[1].4, "-99|-1 0");
        assert!(d[0].4 && !d[1].4);
        let sd = StatDesc::new(d);
        // 감소 문장 → 자기 문장(그대로) 먼저, 그다음 대표 문장(부호 반대)
        let c = sd.candidates("물리 피해 24% 감소");
        assert_eq!(c[0], ("물리 피해 #% 감소".to_string(), false, None));
        assert_eq!(c[1], ("물리 피해 #% 증가".to_string(), true, None));
        assert_eq!(sd.candidates("생명력 최대치 +80")[0].0, "생명력 최대치 +#");
        assert!(sd.candidates("없는 문장 5").is_empty());
        // 고정 숫자·부호 자리가 다르면 그 문장이 아니다
        assert!(fits("힘 10당 주문 피해 #% 증가", "힘 10당 주문 피해 7% 증가"));
        assert!(!fits("힘 16당 주문 피해 #% 증가", "힘 10당 주문 피해 7% 증가"));
        assert!(fits("화염 저항 +#%", "화염 저항 +7%"));
        assert!(!fits("화염 저항 #%", "화염 저항 +7%"));
        assert!(fits("#-# 추가 물리 피해", "1-34 추가 물리 피해"));
        assert!(fits("생명력 # 재생", "생명력 1,200 재생"));
        assert!(fits("#, #", "7, 13"));
        // negate 없이 범위 조건으로만 '감소'를 고르는 항목은 뒤집힌 문장으로 보지 않는다 (게임은 '-7%'로 보여 준다)
        let d = parse_csd("description\n\t1 x\n\t2\n\t\t1|# \"a\"\n\t\t# \"b\"\nlang \"Korean\"\n\t2\n\t\t1|# \"속도 {0}% 증가\"\n\t\t# \"속도 {0}% 감소\"\n");
        assert_eq!(d[0].0[1].1, false);
        // 그래서 그 '감소' 줄은 문구 틀로 '증가' 문장에 잇지 않는다 → 기존 낱말 뒤집기가 맡는다
        let sd = StatDesc::new(d);
        assert_eq!(sd.candidates("속도 7% 감소"), vec![("속도 #% 감소".to_string(), false, None)]);
        // 숫자 없는 문장 → 그 조건의 값으로 숫자 있는 문장에
        let d = parse_csd("description\n\t1 x\n\t2\n\t\t100|# \"a\"\n\t\t# \"b\"\nlang \"Korean\"\n\t2\n\t\t100|# \"항상 점화 유발\"\n\t\t# \"{0}%의 확률로 점화 유발\"\n");
        let sd = StatDesc::new(d);
        assert_eq!(sd.candidates("항상 점화 유발")[1], ("#%의 확률로 점화 유발".to_string(), false, Some(100.0)));
        assert_eq!(cond_value("-100"), Some(-100.0));
        assert_eq!(cond_value("#|-1"), Some(-1.0));
        assert_eq!(cond_value("!0"), None);
        // 넘어갈 문장과 부호 영역이 다르면 넘어가지 않는다 (확률 1~99 문장에 -1은 안 된다)
        let d = parse_csd("description\n\t1 x\n\t2\n\t\t-1 \"a\"\n\t\t1|99 \"b\"\nlang \"Korean\"\n\t2\n\t\t-1 \"가치 증가\"\n\t\t1|99 \"{0}%의 확률로 가치 증가\"\n");
        assert_eq!(StatDesc::new(d).candidates("가치 증가").len(), 1);
        // 값 변환 규칙이 있는 문장으로는 넘어가지 않는다 (내부 값 1000 = 1초)
        let d = parse_csd("description\n\t1 x\n\t2\n\t\t1000 \"a\"\n\t\t# \"b\"\nlang \"Korean\"\n\t2\n\t\t1000 \"1초마다 충전\"\n\t\t# \"{0}초마다 충전\" milliseconds_to_seconds 1\n");
        assert_eq!(StatDesc::new(d).candidates("1초마다 충전").len(), 1);
    }
}

/// 거래소 번호 계산식: 거래소 사전·게임이 만든 쿼리에서 확인한 값
#[cfg(test)]
mod trade_number_tests {
    use super::*;

    #[test]
    fn known_numbers() {
        assert_eq!(murmur2(b"base_maximum_life", 0xc58f1a7b), 0xe764f985); // Stats 표 Hash32
        assert_eq!(trade_number(&["base_maximum_life"]), 3299347043); // '+# to maximum Life'
        assert_eq!(trade_number(&["spell_damage_+%"]), 2974417149);
        // 게임의 Shift+Alt+클릭 쿼리(고유 석궁)에 들어 있던 번호 — 스탯 둘짜리 로컬 냉기 피해
        assert_eq!(trade_number(&["local_minimum_added_cold_damage", "local_maximum_added_cold_damage"]), 1037193709);
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;

    #[test]
    fn strips_angle_tags() {
        assert_eq!(strip_markup("<enchanted>{무리 규모 {0}% 감소}"), "무리 규모 {0}% 감소");
        assert_eq!(strip_markup("<craftingdefences>{[Armour|방어도]} {0}% 증가"), "방어도 {0}% 증가");
        assert_eq!(trade_form("<enchanted>{무리 규모 {0}% 감소}"), "무리 규모 #% 감소");
        assert_eq!(strip_markup("a < b {0}"), "a < b {0}");
    }
}
