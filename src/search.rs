//! 거래소 장비 검색: 검색 옵션·범위·쿼리 만들기, 매물 조회, 인게임 시세로 다시 정렬.
//!
//! 순서: 아이템 → 고를 수 있는 옵션(범위·DPS·옵션 줄) → 고른 것으로 쿼리 → 검색 → 매물 조회
//! → 인게임 교환소 시세로 다시 정렬. 화면(4단계)이 생기기 전까지는 옵션 창의 기본 선택으로 검색한다.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::{json, Map, Value};

use crate::defs::{game_key, loose_nums, norm_nums, strip_counts, Defs, StatTables};
use crate::exchange::{unit_ko, Prices};
use crate::item::{dps_info, ParsedItem};
use crate::net::{now, quote, Http, NetError, BASE};
use crate::statdesc::StatDesc;
use crate::watcher::Game;

// ---------------- 옵션 문구 도우미 ----------------

/// 옵션 문구에 붙는 롤 범위를 제거: '+37(36-45)%' → '+37%'.
/// 괄호 안이 숫자·기호뿐일 때만 지우므로 설명용 괄호는 그대로 둔다.
/// 양 끝에 부호가 붙은 범위도: '화염 저항 -28(-40-+40)%' → '화염 저항 -28%' (벤토의 도박, 2026-12-21 사용자 제보)
/// `re.sub(r"\s*\(\s*[\d.,+\-–~ ]+\s*\)", "", text)`
pub fn strip_ranges(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '(' {
            if let Some(close) = chars[i + 1..].iter().position(|&c| c == ')') {
                let inner = &chars[i + 1..i + 1 + close];
                let ok = !inner.is_empty()
                    && inner.iter().all(|&c| c.is_ascii_digit() || ".,+-–~ ".contains(c) || c.is_whitespace())
                    && inner.iter().any(|&c| c.is_ascii_digit() || ".,-–~".contains(c)); // '(...)'(줄인 값)도 지운다
                if ok {
                    while out.last().is_some_and(|c| c.is_whitespace()) {
                        out.pop(); // 괄호 앞 공백도 같이
                    }
                    i += close + 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.into_iter().collect()
}

// 방패의 '막기 확률 #% 증가'도 '(특정)' — 방패 속성 줄 '막기 확률'로 가린다 (2026-12-12 시험 아이템 점검에서 발견:
// 전역 번호로 걸려 방패 막기 옵션이 엉뚱한 스탯으로 검색됐다)
const DEFENCE_WORDS: [&str; 4] = ["방어도", "회피", "에너지 보호막", "막기 확률"];
const WEAPON_PROP: &str = "초당 공격 횟수"; // 무기에만 나타나는 속성

/// 이 옵션의 '(특정)' 변형이 이 아이템에 적용되는지.
/// 방어 수치 옵션은 그 수치를 가진 경우만, 나머지는 무기일 때만 (방패의 '공격 속도'는 전역).
fn local_applies(text: &str, props: &BTreeSet<String>) -> bool {
    if props.is_empty() {
        return false;
    }
    let defence: Vec<&str> = DEFENCE_WORDS.iter().copied().filter(|w| text.contains(w)).collect();
    if !defence.is_empty() {
        return defence.iter().any(|w| props.contains(*w));
    }
    props.contains(WEAPON_PROP)
}

/// 옵션 문구 → (스탯 id, 로컬 변형 여부, 부호 뒤집힘). 사전에 그대로 없으면 방향 낱말을 반대로
/// (증가↔감소, 증폭↔감폭) 바꿔 한 번 더 찾는다 — 게임은 스탯 값이 음수면 반대 낱말로 보여 주는데
/// 사전에는 한쪽 문구만 있는 옵션이 있다 ('플레이어에게 적용되는 중독 지속시간 24% 감소' ↔ 사전 '#% 증가',
/// 반대로 사전엔 '감소'·'감폭'뿐인데 게임이 '증가'·'증폭'으로 보여 주는 것도). 이렇게 찾으면
/// 거래소 값은 음수라 조건 방향도 뒤집어야 한다 (mod_filter).
///
/// 게임 데이터의 문구 틀(sd)이 있으면 그것부터: 그 줄이 어느 문장인지 찾고, 같은 항목의 문장들
/// (그 문장 → 대표 문장 → 나머지)로 사전을 찾는다. 부호는 문구 틀의 negate가 정한다.
/// 문구 틀로 못 찾으면 아래 기존 방법(원문·낱말 뒤집기·수량 빼기)으로.
/// 문구로 스탯을 찾는다. 사전에 같은 문구가 번호 둘 이상이면(부여된 젬 '1레벨 무기력 보조 효과 적용'이
/// 두 보조 젬) 문구만으로는 어느 것인지 모르니 나머지를 대안으로 붙인다 → 검색은 '그중 하나' (count 묶음).
/// 하나를 골라 걸면 맞는 매물이 통째로 빠지거나 다른 물건이 잡힌다 (잘못된 연결).
fn lookup_stat(
    t: &StatTables,
    text: &str,
    use_local: bool,
    props: Option<&BTreeSet<String>>,
    sd: Option<&StatDesc>,
) -> Option<Hit> {
    let mut h = lookup_stat_one(t, text, use_local, props, sd)?;
    add_dup_alts(t, &mut h);
    Some(h)
}

/// 찾은 스탯의 문구가 사전에서 번호 둘 이상이면 나머지 번호를 대안으로 (어느 길로 찾았든)
fn add_dup_alts(t: &StatTables, h: &mut Hit) {
    let Some(tx) = t.text_of.get(&h.sid).filter(|tx| t.dup.contains(*tx)) else { return };
    let mut others: Vec<&String> = t.text_of.iter().filter(|(id, x)| *x == tx && **id != h.sid).map(|(id, _)| id).collect();
    others.sort();
    for id in others {
        if !h.alts.iter().any(|a| &a.0 == id) {
            h.alts.push((id.clone(), h.negated, h.value));
        }
    }
}

fn lookup_stat_one(
    t: &StatTables,
    text: &str,
    use_local: bool,
    props: Option<&BTreeSet<String>>,
    sd: Option<&StatDesc>,
) -> Option<Hit> {
    let hit = |sid: String, local: bool, negated: bool, value: Option<f64>| Some(Hit { sid, local, negated, value, alts: Vec::new() });
    if let Some(sd) = sd {
        // ① 줄 그대로 사전에 있으면 그것 (기존 대조의 첫 단계와 같다 — '공격의 비전 완력 150%'처럼 값마다 따로 있는 옵션)
        if let Some((sid, local)) = lookup_exact(t, text, use_local, props) {
            return hit(sid, local, false, None);
        }
        // ② 문구 틀 후보: 사전에 글자 그대로 → 숫자를 느슨하게 (고정 숫자가 같을 때만)
        let cands = sd.candidates(&strip_ranges(text));
        for (cand, negated, value) in &cands {
            if let Some((sid, local)) = lookup_exact(t, cand, use_local, props) {
                return hit(sid, local, *negated, *value);
            }
        }
        for (cand, negated, value) in &cands {
            if let Some((sid, local)) = lookup_table(t, cand, use_local, props) {
                if t.text_of.get(&sid).is_some_and(|tx| same_fixed_numbers(tx, cand)) {
                    return hit(sid, local, *negated, *value);
                }
            }
        }
    }
    // ③ 기존 대조 (문구 틀이 없거나 문구 틀로 못 찾았을 때)
    if let Some((sid, local)) = lookup_direct(t, text, use_local, props) {
        return hit(sid, local, false, None);
    }
    let flipped = flip_direction(text);
    if flipped != text {
        if let Some((sid, local)) = lookup_direct(t, &flipped, use_local, props) {
            return hit(sid, local, true, None);
        }
    }
    None
}

/// 옵션 한 줄을 사전에서 찾은 결과
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub sid: String,
    /// 무기·방어구 전용 '(특정)' 변형
    pub local: bool,
    /// 거래소 값이 줄의 숫자와 부호가 반대 (줄은 '감소', 사전은 '증가')
    pub negated: bool,
    /// 줄에 숫자가 없어 문구 틀의 조건이 정한 거래소 값 ('항상 점화 유발' → 100, '요구사항 없음' → -100)
    pub value: Option<f64>,
    /// 같은 게임 문장을 가진 다른 스탯들 (번호, 부호 반대, 정해진 값) — 문장만으로는 못 가른다.
    /// 있으면 '이 중 하나라도'(거래소 count 묶음)로 건다. 아이템 카테고리가 같이 걸리므로 지도면 지도 스탯이,
    /// 장비면 장비 스탯이 저절로 맞는다
    pub alts: Vec<(String, bool, Option<f64>)>,
}

/// 방향 낱말을 모두 반대로: 증가↔감소, 증폭↔감폭 (한 문구에 섞여 있어도 한 번에)
fn flip_direction(text: &str) -> String {
    const PAIRS: [(&str, &str); 4] = [("증가", "감소"), ("감소", "증가"), ("증폭", "감폭"), ("감폭", "증폭")];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        for (from, to) in PAIRS {
            if let Some(r) = rest.strip_prefix(from) {
                out.push_str(to);
                rest = r;
                continue 'outer;
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// 문구의 마지막 방향 낱말 (조건 설명에 아이템에 적힌 그대로 쓰려고)
fn direction_word(text: &str) -> &'static str {
    ["증가", "감소", "증폭", "감폭"]
        .into_iter()
        .filter_map(|w| text.rfind(w).map(|i| (i, w)))
        .max_by_key(|(i, _)| *i)
        .map(|(_, w)| w)
        .unwrap_or("감소")
}

/// 계산한 거래소 번호: 게임 줄 → 한글 문장이 맞는 문구 틀 항목 → 그 항목 스탯 이름들로 계산한 번호
/// (statdesc::trade_number — 게임이 Shift+Alt+클릭 검색에서 쓰는 번호). 문구 대조가 필요 없다: 번역 차이·겹치는
/// 문구·로컬/전역·거래소 사전의 별칭이 같은 방식으로 풀린다. 그 구역 거래소 사전에 있는 번호만 쓴다.
/// 여러 항목에 맞으면: 이 아이템에 로컬이 맞는 항목만 남기고(로컬/전역은 아이템 속성으로 가른다), 나머지는 고르지
/// 않고 모두 alts로 함께 낸다 ('이동 방해 면역', 지도용/장비용 '플라스크 충전량'처럼 게임 문장이 같은 다른 스탯 —
/// 쿼리는 그중 하나라도). 대표는 뒤집지 않은 문장인 항목 (조건 설명에 쓰인다).
/// 못 찾으면 None (게임이 조립하는 문장 '결속됨: …'·'스킬 부여: …' 등은 문구 틀 항목이 없다 → 부르는 쪽이 문구 대조로).
/// `intl`: 같은 구역의 국제 거래소 사전 — 카카오 사전이 패치 뒤 늦게 채워질 때 국제 사전에 있는 번호도 쓴다
/// (번호는 두 거래소가 같다. 그런 조건은 QueryInfo.intl_only로 알려 카카오 페이지 열기만 막는다 — 2026-12-12)
pub(crate) fn lookup_calc(
    t: &StatTables,
    text: &str,
    use_local: bool,
    props: Option<&BTreeSet<String>>,
    sd: &StatDesc,
    intl: Option<&StatTables>,
) -> Option<Hit> {
    if t.section.is_empty() {
        return None;
    }
    let line = strip_ranges(text);
    let local_ok = use_local && props.is_none_or(|p| local_applies(&line, p));
    // ((로컬 안 맞음, 뒤집힌 문장), 번호, 로컬, 부호 반대, 정해진 값)
    let mut cands: Vec<((bool, bool), String, bool, bool, Option<f64>)> = Vec::new();
    for (d, v) in sd.matches(&line) {
        let desc = sd.desc(d);
        if desc.6 == 0 {
            continue;
        }
        let sid = format!("{}.stat_{}", t.section, desc.6);
        if !t.text_of.contains_key(&sid) && !intl.is_some_and(|e| e.text_of.contains_key(&sid)) {
            continue; // 거래소에서 찾을 수 없는 스탯 (지난 콘텐츠 등)
        }
        let me = &desc.0[v as usize];
        // 거래소 값은 거래소 문구의 문장 기준 — 그 번호의 한국 사전 문구와 같은 문장을 항목에서 찾는다
        // (대표 문장 표시와 다를 수 있다: '장착된 젬의 점유 효율 #% 증가'는 negate 문장이 거래소 문구)
        let trade_text = t.text_of.get(&sid).map(|s| loose_nums(s));
        let Some(canon) = desc.0.iter().find(|l| trade_text.as_deref() == Some(loose_nums(&l.0).as_str())).or_else(|| desc.0.get(desc.1))
        else {
            continue;
        };
        let (negated, value) = if me.0.contains('#') {
            // negate가 다르면 부호 반대. 같은데 다른 문장이면 값 범위의 부호로 ('정지 상태일 때 마나 재생 속도 #% 감소'는
            // negate 없이 앞 문장('1|#')이 양수를 다 가져가 음수만 남는 문장)
            let flipped = if me.1 != canon.1 {
                true
            } else if std::ptr::eq(me, canon) {
                false
            } else {
                matches!((range_sign(&me.4, &desc.0), range_sign(&canon.4, &desc.0)), (Some(a), Some(b)) if a != b)
            };
            (flipped, None)
        } else if canon.0.contains('#') {
            // 숫자 없는 문장: 조건이 정한 값 — 변환 없는 스탯만 (canon.3이 있는 것). '1초마다 공허 충전'(밀리초)은 안 된다
            match (me.2, canon.3) {
                (Some(x), Some((lo, hi))) if !(lo >= 1.0 && x <= 0.0) && !(hi <= -1.0 && x >= 0.0) => (false, Some(if canon.1 { -x } else { x })),
                (Some(_), Some(_)) => continue,
                _ => (false, None),
            }
        } else {
            (false, None)
        };
        cands.push(((desc.4 != local_ok, me.1 != canon.1), sid, desc.4, negated, value));
    }
    let best = cands.iter().map(|c| c.0 .0).min()?;
    let mut top: Vec<_> = cands.into_iter().filter(|c| c.0 .0 == best).collect();
    top.sort_by_key(|c| c.0 .1); // 뒤집지 않은 문장이 대표
    let mut top = top.into_iter();
    let (_, sid, local, negated, value) = top.next()?;
    let mut alts: Vec<(String, bool, Option<f64>)> = Vec::new();
    for c in top {
        if c.1 != sid && !alts.iter().any(|a| a.0 == c.1) {
            alts.push((c.1, c.3, c.4));
        }
    }
    Some(Hit { sid, local, negated, value, alts })
}

/// 문장 조건(첫 스탯)의 값 부호: '1|#' → +, '#|-1' → -, '#'(전부)는 같은 항목의 다른 문장이 한쪽을 다 가져가면 반대쪽.
/// 모르면 None
fn range_sign(conds: &str, lines: &[crate::statdesc::Line]) -> Option<i8> {
    let first = |c: &str| c.split_whitespace().next().unwrap_or("").to_string();
    let sign = |c: &str| -> Option<i8> {
        let (lo, hi) = c.split_once('|').unwrap_or((c, c));
        let num = |s: &str| s.parse::<f64>().ok();
        match (num(lo), num(hi)) {
            (Some(l), _) if l >= 1.0 => Some(1),
            (_, Some(h)) if h <= -1.0 => Some(-1),
            _ => None,
        }
    };
    let c = first(conds);
    if let Some(s) = sign(&c) {
        return Some(s);
    }
    if c == "#" {
        // 다른 문장 중 '1|#'(양수 전부)나 '#|-1'(음수 전부)가 있으면 그 반대쪽
        for l in lines {
            match first(&l.4).as_str() {
                "1|#" => return Some(-1),
                "#|-1" => return Some(1),
                _ => {}
            }
        }
    }
    None
}

/// 영어 대응표: 게임 줄 → 한글 문장(문구 틀 항목) → 그 항목의 영어 문장 → 글로벌(영어) 거래소 사전 → 번호.
/// 번호는 한국·글로벌 거래소가 같다. 영어 문구는 번역 차이가 없어 한글끼리 맞추는 것보다 고르게 맞는다.
/// 로컬 여부는 항목의 스탯 이름(local_)으로 정한다 (한글 문장은 로컬·전역이 같아 문장으로는 못 가른다).
/// 영어 문장 순서: 짝(같은 값 조건) → 스탯이 하나인 항목만 대표 문장·나머지. 스탯이 여럿이면 짝만 —
/// '공격으로 출혈 유발 불가'의 영어 대표 문장은 다른 스탯('#% chance to cause Bleeding')이다.
/// 못 찾으면 None (부르는 쪽이 한글 문구 틀 → 기존 대조로).
pub(crate) fn lookup_en(
    t: &StatTables,
    en: &StatTables,
    text: &str,
    use_local: bool,
    props: Option<&BTreeSet<String>>,
    sd: &StatDesc,
) -> Option<Hit> {
    if let Some((sid, local)) = lookup_exact(t, text, use_local, props) {
        return Some(Hit { sid, local, negated: false, value: None, alts: Vec::new() });
    }
    let line = strip_ranges(text);
    let local_ok = use_local && props.is_none_or(|p| local_applies(&line, p));
    let mut hits = sd.matches(&line);
    // 같은 문장이 로컬·전역 항목 둘 다에 있다 → 이 아이템에 로컬이 맞으면 로컬 항목부터.
    // 여러 항목에 맞으면 뒤집지 않은 문장인 항목부터 ('저주 효과 7% 증가'는 '증가' 스탯의 문장이자
    // '감소' 스탯의 뒤집힌 문장이다 — 앞의 것이 자연스럽다)
    hits.sort_by_key(|&(d, v)| (sd.desc(d).4 != local_ok, sd.desc(d).0[v as usize].1));
    // 그 줄의 한글 문장이 한국 사전에 글자 그대로 있고 한 스탯에만 붙은 문구면 그것 — 영어 문구는 같은데
    // 한국 문구로는 갈리는 스탯도 있다 ('적중 시 …'/'명중 시 … 적 위협'이 영어로는 같은 문구)
    // (숫자 없는 문장이 숫자 있는 문장으로 넘어간 것도 — '적중 시 4초 동안 적 위협' → '적중 시 #%의 확률로 …')
    for (cand, negated, value) in sd.candidates(&line) {
        if cand.contains('#') && !t.dup.contains(&cand) {
            if let Some((sid, local)) = lookup_exact(t, &cand, use_local, props) {
                return Some(Hit { sid, local, negated, value, alts: Vec::new() });
            }
        }
    }
    for (d, v) in hits {
        let desc = sd.desc(d);
        let me = &desc.0[v as usize];
        let me_has = me.0.contains('#');
        let mut order: Vec<usize> = (0..desc.2.len()).filter(|&i| desc.2[i].4 == me.4).collect();
        if desc.5 == 1 {
            order.push(desc.3);
            order.extend(0..desc.2.len());
        }
        let mut tried: HashSet<usize> = HashSet::new();
        for i in order {
            if !tried.insert(i) {
                continue;
            }
            let Some(e) = desc.2.get(i) else { continue };
            let (aligned, e_has) = (e.4 == me.4, e.0.contains('#'));
            // (부호 반대, 정해진 값) — 넘어갈 수 없는 문장은 건너뛴다
            let (negated, value) = match (aligned, me_has, e_has) {
                (true, true, true) | (true, false, false) => (me.1 != e.1, None),
                // 짝이 아닌 숫자 있는 문장으로는 부호가 뒤집힐 때만 (한글 문구 틀과 같은 규칙 — negate 없이
                // 범위로만 '감소'를 고르는 항목은 기존 낱말 뒤집기에 맡긴다)
                (false, true, true) if me.1 != e.1 => (true, None),
                (_, false, true) => match (me.2, e.3) {
                    (Some(v), Some((lo, hi))) if !(lo >= 1.0 && v <= 0.0) && !(hi <= -1.0 && v >= 0.0) => {
                        (false, Some(if e.1 { -v } else { v }))
                    }
                    _ => continue,
                },
                _ => continue, // 숫자 있는 줄 → 숫자 없는 문장 / 짝 아닌 숫자 없는 문장끼리
            };
            let cand = &e.0;
            // 글자 없는 문장('#' 하나)은 잇지 않는다 — 거래소 영어 사전에 문구가 '#'뿐인 항목이 있다(로아 깃털 루어)
            if !cand.chars().any(char::is_alphabetic) {
                continue;
            }
            // 스탯 이름이 local_이어도 거래소에 '(Local)' 판이 없으면 전역 번호뿐이다 (POE2 주얼 '반경 내 소형
            // 패시브 스킬이 …'의 일부가 local_ 스탯) — 그때는 전역으로 찾는다
            let local = desc.4
                .then(|| en.local.get(cand).or_else(|| en.local.get(&norm_nums(cand))).or_else(|| en.local.get(&loose_nums(cand))))
                .flatten();
            if local.is_some() && !local_ok {
                continue;
            }
            let found = local
                .or_else(|| en.raw.get(cand))
                .or_else(|| en.norm.get(&norm_nums(cand)))
                .or_else(|| en.norm.get(&loose_nums(cand)));
            let Some(sid) = found else { continue };
            // 고정 숫자가 다르면 다른 옵션 ('per 10 Strength' ≠ 'per 16 Strength'), 한국 사전에 없는 번호는 못 쓴다
            if !en.text_of.get(sid).is_some_and(|tx| same_fixed_numbers(tx, cand)) || !t.text_of.contains_key(sid) {
                continue;
            }
            return Some(Hit { sid: sid.clone(), local: local.is_some(), negated, value, alts: Vec::new() });
        }
    }
    None
}

/// 글자 그대로만 (원문, 롤 범위 뗀 꼴)
fn lookup_exact(t: &StatTables, text: &str, use_local: bool, props: Option<&BTreeSet<String>>) -> Option<(String, bool)> {
    for cand in [text.to_string(), strip_ranges(text)] {
        if use_local && !t.local.is_empty() && props.is_none_or(|p| local_applies(&cand, p)) {
            if let Some(s) = t.local.get(&cand) {
                return Some((s.clone(), true));
            }
        }
        if let Some(s) = t.raw.get(&cand) {
            return Some((s.clone(), false));
        }
    }
    None
}

/// 사전 문구와 후보 문구의 고정 숫자가 같은가: 사전의 '#'은 무엇과도 맞고, 사전의 고정 숫자는 후보에도
/// 같은 숫자로 있어야 한다 ('힘 16당' ≠ '힘 10당'). 부호(+/-)는 보지 않는다.
fn same_fixed_numbers(trade: &str, cand: &str) -> bool {
    #[derive(PartialEq)]
    enum T {
        Hash,
        Num(String),
        Ch(char),
    }
    fn toks(s: &str) -> Vec<T> {
        let c: Vec<char> = s.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < c.len() {
            let numlike = |k: usize| c.get(k).is_some_and(|x| x.is_ascii_digit() || *x == '#');
            if (c[i] == '+' || c[i] == '-') && numlike(i + 1) {
                i += 1;
                continue;
            }
            if c[i] == '#' {
                out.push(T::Hash);
                i += 1;
            } else if c[i].is_ascii_digit() {
                let st = i;
                while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.' || c[i] == ',') {
                    if (c[i] == '.' || c[i] == ',') && !c.get(i + 1).is_some_and(|x| x.is_ascii_digit()) {
                        break;
                    }
                    i += 1;
                }
                out.push(T::Num(c[st..i].iter().collect()));
            } else {
                out.push(T::Ch(c[i]));
                i += 1;
            }
        }
        out
    }
    let (a, b) = (toks(trade), toks(cand));
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| match (x, y) {
            (T::Hash, T::Hash | T::Num(_)) => true,
            (T::Num(p), T::Num(q)) => p == q,
            (T::Ch(p), T::Ch(q)) => p == q,
            _ => false,
        })
}

/// 사전 모양 문구(문구 틀에서 온 것) → (스탯 id, 로컬 변형 여부). 원문 → 숫자 정규화 → 부호 뗀 꼴.
fn lookup_table(t: &StatTables, cand: &str, use_local: bool, props: Option<&BTreeSet<String>>) -> Option<(String, bool)> {
    if use_local && !t.local.is_empty() && props.is_none_or(|p| local_applies(cand, p)) {
        let sid = t.local.get(cand).or_else(|| t.local.get(&norm_nums(cand))).or_else(|| t.local.get(&loose_nums(cand)));
        if let Some(s) = sid {
            return Some((s.clone(), true));
        }
    }
    t.raw.get(cand).or_else(|| t.norm.get(&norm_nums(cand))).or_else(|| t.norm.get(&loose_nums(cand))).map(|s| (s.clone(), false))
}

/// 옵션 문구 → (스탯 id, 로컬 변형 여부). 원문 → 롤 범위 제거 → 숫자 정규화 순으로 대조한다.
/// props=None이면 속성 검사 없이 로컬 우선.
fn lookup_direct(t: &StatTables, text: &str, use_local: bool, props: Option<&BTreeSet<String>>) -> Option<(String, bool)> {
    for cand in [text.to_string(), strip_ranges(text)] {
        if use_local && !t.local.is_empty() && props.is_none_or(|p| local_applies(&cand, p)) {
            let sid = t.local.get(&cand).or_else(|| t.local.get(&norm_nums(&cand))).or_else(|| t.local.get(&loose_nums(&cand)));
            if let Some(s) = sid {
                return Some((s.clone(), true));
            }
        }
        let sid = t.raw.get(&cand).or_else(|| t.norm.get(&norm_nums(&cand))).or_else(|| t.norm.get(&loose_nums(&cand)));
        if let Some(s) = sid {
            return Some((s.clone(), false));
        }
    }
    // 마지막으로 수량 표현을 빼고 ('지역에 추가 금고 25개 존재' ↔ 사전의 '지역에 추가 금고 존재')
    t.nocount.get(&strip_counts(&strip_ranges(text))).map(|s| (s.clone(), false))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Variant {
    Auto,
    Local,
    Global,
}

/// 계산한 번호와 문구 대조 결과 합치기. 고르지 않는다:
/// - 같은 번호면 그 번호. 부호·값은 문구 대조 쪽 (실검색으로 맞춰 온 규칙 — 감소 낱말 뒤집기, '항상' 100 등)
/// - 다르면 둘 다 후보로 ('이 중 하나라도'). 계산한 번호가 거래소 사전에 있어도 실제로는 안 쓰이는 경우가 있고
///   (POE2 '무작위 성소 버프', POE1 장착 젬 보조 효과는 거래소가 indexable_support 번호로 색인 — 실매물 0 대 141),
///   문구 대조가 틀린 경우도 있다(반지 '물리 피해 증가'가 무기 로컬 번호로 — 실매물 0 대 1715). 같이 걸리는
///   아이템 카테고리가 실제로 쓰이는 번호를 남긴다. 2026-12-01 실검색.
pub(crate) fn combine_hits(calc: Option<Hit>, text: Option<Hit>) -> Option<Hit> {
    match (calc, text) {
        (Some(c), Some(h)) if h.sid == c.sid => {
            Some(Hit { sid: c.sid, local: c.local, negated: h.negated, value: h.value, alts: c.alts })
        }
        (Some(mut c), Some(h)) => {
            if let Some(a) = c.alts.iter_mut().find(|a| a.0 == h.sid) {
                (a.1, a.2) = (h.negated, h.value);
            } else {
                c.alts.push((h.sid, h.negated, h.value));
            }
            Some(c)
        }
        (Some(c), None) => Some(c),
        (None, h) => h,
    }
}

type Matched = (String, String, bool, bool, Option<f64>, Vec<(String, bool, Option<f64>)>);

/// 지도 아이템이 아니면 지도 스탯 후보를 뺀다. 지도 옵션도 게임에서는 같은 문장으로 보여 계산 번호가 둘을
/// 같이 내놓는다 ('발견하는 아이템 희귀도 #% 증가' ↔ 거래소 '지도에서 발견하는 아이템 희귀도 #% 증가',
/// '모든 저항 최대치 +#%' ↔ 거래소 '플레이어 저항 최대치 #%' = map_additional_player_maximum_resistances_%).
/// 남겨 두면 '둘 중 하나'로 걸려 엉뚱한 매물이 섞이고 합계도 못 낸다 (2026-12-12).
/// 지도 스탯 = 문구 틀의 첫 스탯 이름이 map_ (캐시가 예전 것이면 거래소 문구가 '지도에서 '로 시작하는 것만).
/// 후보가 하나는 남게 하고, 지도·경로석·서판은 그대로 둔다. 그 전에 종류 전용 스탯을 고른다 (pick_class_stat)
fn drop_map_alts(defs: &Defs, item: &ParsedItem, section: &str, sd: Option<&StatDesc>, matched: &mut [Matched]) {
    pick_class_stat(defs, item, matched);
    let Some(t) = defs.stats.get(section) else { return };
    if item.map_tier.is_some() || item_category(defs, item).is_some_and(|c| c.0.starts_with("map")) {
        return;
    }
    let map_only = |sid: &str| {
        t.text_of.get(sid).is_some_and(|x| x.starts_with("지도에서 "))
            || sd.is_some_and(|sd| sid.rsplit_once(".stat_").and_then(|(_, n)| n.parse().ok()).is_some_and(|n| sd.is_map_number(n)))
    };
    for m in matched.iter_mut().filter(|m| !m.5.is_empty()) {
        let mut all: Vec<(String, bool, Option<f64>)> = std::iter::once((m.0.clone(), m.3, m.4)).chain(m.5.drain(..)).collect();
        if all.iter().any(|a| !map_only(&a.0)) {
            all.retain(|a| !map_only(&a.0));
        }
        let first = all.remove(0);
        (m.0, m.3, m.4) = first;
        m.5 = all;
    }
}

/// 같은 문장을 내는 아이템 종류 전용 스탯 (거래소 카테고리, 스탯 번호). '주문 피해 #% 증폭'은 마법봉·지팡이·집중구마다
/// 스탯이 따로 있다 (wand_/staff_/foci_mod_all_spell_damage_+%_final, 거래소 번호는 스탯 이름으로 계산해 확인).
/// 게임 옵션 표 전체(mods_dump)에서 문장이 겹치는 종류 전용 스탯은 이 셋뿐이다 (2026-12-13)
const CLASS_STATS: [(&str, &str); 3] =
    [("weapon.wand", "stat_586295982"), ("weapon.staff", "stat_2886964002"), ("armour.focus", "stat_3217704906")];

/// 후보가 모두 CLASS_STATS면 아이템 종류의 것 하나로 — '이 중 하나라도'로 두면 같은 스탯 두 줄(순수·혼합 옵션)을
/// 합치지 못하고 합계 줄도 못 만든다
fn pick_class_stat(defs: &Defs, item: &ParsedItem, matched: &mut [Matched]) {
    let Some((cat, _)) = item_category(defs, item) else { return };
    let Some(&(_, want)) = CLASS_STATS.iter().find(|c| c.0 == cat) else { return };
    let class_stat = |sid: &str| CLASS_STATS.iter().any(|c| stat_part(sid) == c.1);
    for m in matched.iter_mut().filter(|m| !m.5.is_empty()) {
        if !class_stat(&m.0) || !m.5.iter().all(|a| class_stat(&a.0)) {
            continue;
        }
        if stat_part(&m.0) != want {
            let Some(k) = m.5.iter().position(|a| stat_part(&a.0) == want) else { continue };
            let a = m.5.remove(k);
            (m.0, m.3, m.4) = a;
        }
        m.5.clear();
    }
}

/// 옵션 줄들 → ([(스탯 id, 표시 텍스트, 로컬 여부, 부호 뒤집힘, 정해진 값)], 사전에 없는 줄들).
/// 스탯 한 개가 여러 줄인 경우(시타델 고정 속성 등)가 있어 길게부터 묶어 대조한다.
#[allow(clippy::type_complexity)]
fn match_mods(
    defs: &Defs,
    section: &str,
    lines: &[String],
    props: &BTreeSet<String>,
    variant: Variant,
    sd: Option<&StatDesc>,
    en: Option<&HashMap<String, StatTables>>,
) -> (Vec<(String, String, bool, bool, Option<f64>, Vec<(String, bool, Option<f64>)>)>, Vec<String>) {
    let Some(t) = defs.stats.get(section) else { return (Vec::new(), lines.to_vec()) };
    let en = en.and_then(|m| m.get(section));
    let mut missed: Vec<String> = Vec::new();
    let use_local = variant != Variant::Global;
    let props = if variant == Variant::Local { None } else { Some(props) };
    let mut out: Vec<(String, String, bool, bool, Option<f64>, Vec<(String, bool, Option<f64>)>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut i = 0;
    while i < lines.len() {
        let mut matched = false;
        // 카카오 사전으로 먼저 줄 전체를 대조하고, 어느 길이로도 못 이었을 때만 국제 사전 번호로 한 번 더 (계산만) —
        // 카카오로 이어지는 줄에 국제 사전에만 있는 후보가 끼어들어 되던 검색이 깨지지 않게 (2026-12-13)
        let passes: &[Option<&StatTables>] = if en.is_some() { &[None, en] } else { &[None] };
        for (pass, &intl) in passes.iter().enumerate() {
            if matched {
                break;
            }
            for len in (1..=3.min(lines.len() - i)).rev() {
                let cand = lines[i..i + len].join("\n");
                // 번호는 계산한 것이 먼저 (문구 틀 항목이 없으면 영어 대응표 → 한글 문구 틀·기존 대조)
                let calc = sd.and_then(|sd| lookup_calc(t, &cand, use_local, props, sd, intl));
                let text = if pass > 0 {
                    None // 문구 대조는 카카오 사전 번호만 내므로 첫 번째에서 이미 해 봤다
                } else {
                    match (sd, en) {
                        (Some(sd), Some(en)) => lookup_en(t, en, &cand, use_local, props, sd),
                        _ => None,
                    }
                    .or_else(|| lookup_stat(t, &cand, use_local, props, sd))
                };
                let mut found = combine_hits(calc, text);
                if let Some(h) = found.as_mut() {
                    add_dup_alts(t, h);
                    // 값 자리 없는 문장의 숫자는 문구의 일부 → 값 0(= 스탯만, fixed_filter)
                    for (sid, value) in std::iter::once((&h.sid, &mut h.value)).chain(h.alts.iter_mut().map(|a| (&a.0, &mut a.2))) {
                        if value.is_none() {
                            *value = if fixed_wording(t, sd, &cand, sid) { Some(0.0) } else { sentence_value(t, sd, &cand, sid) };
                        }
                    }
                }
                if let Some(h) = found {
                    if !seen.contains(&h.sid) {
                        seen.insert(h.sid.clone());
                        // 여러 줄 옵션의 값은 거래소 문장에서 '#'이 든 줄에서 — 첫 줄이 정해진 수일 수 있다
                        // ('최근 4초 이내 명중을 튕겨내지 않은 경우 / … 방지하는 피해 +5%'는 5)
                        let at = if len > 1 {
                            t.text_of.get(&h.sid).and_then(|s| s.split('\n').position(|l| l.contains('#'))).filter(|&k| k < len).unwrap_or(0)
                        } else {
                            0
                        };
                        out.push((h.sid, lines[i + at].clone(), h.local, h.negated, h.value, h.alts));
                    }
                    // 이미 건 스탯과 같은 줄도 대조는 된 것 — 못 찾은 줄로 치지 않는다
                    i += len;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            missed.push(lines[i].clone());
            i += 1;
        }
    }
    (out, missed)
}

// ---------------- 카테고리 ----------------

/// 아이템 종류 → (카테고리 옵션 id, 표시 이름).
fn category_of(defs: &Defs, item_class: &str) -> Option<(String, String)> {
    if item_class.is_empty() {
        return None;
    }
    let flat = item_class.replace(' ', "");
    // 종류 이름이 그대로 카테고리인 경우 (앞 수식어를 떼며 다시: 특수 플라스크 → 플라스크)
    let tokens: Vec<&str> = item_class.split_whitespace().collect();
    let mut exact = None;
    for k in 0..tokens.len() {
        if let Some(c) = defs.category_by_flat(&tokens[k..].concat()) {
            exact = Some((c.0.to_string(), c.1.to_string()));
            break;
        }
    }
    // 묶음 카테고리('임의의 X' / '모든 X') 중 X가 종류 이름의 끝과 맞는 가장 긴 것
    let mut umbrella: Option<(usize, (String, String))> = None;
    for (name, id, text) in &defs.categories {
        for prefix in ["임의의", "모든"] {
            if let Some(family) = name.strip_prefix(prefix) {
                let n = family.chars().count();
                if !family.is_empty() && flat.ends_with(family) && umbrella.as_ref().is_none_or(|u| n > u.0) {
                    umbrella = Some((n, (id.clone(), text.clone())));
                }
            }
        }
    }
    let umbrella = umbrella.map(|u| u.1);
    // 무기는 하위 종류를 묶음으로 올린다 (전쟁지팡이 → 임의의 지팡이)
    if exact.as_ref().is_some_and(|e| e.0.starts_with("weapon.")) && umbrella.is_some() {
        return umbrella;
    }
    exact.or(umbrella)
}

/// 아이템 → 거래소 카테고리. POE2는 종류와 카테고리 이름이 다를 때가 있어('쇠뇌'인데 '석궁')
/// 종류로 못 찾으면 베이스 이름으로 한 번 더.
/// 게임 데이터의 아이템 종류 id(영어)로 거래소 카테고리를 찾는다 — 한글 이름이 번역 차이로 안 맞을 때
/// ('쇠뇌'(Crossbow) ↔ 거래소 '석궁' weapon.crossbow). 카테고리 id의 끝 마디와: 같다 → 종류 id가 그걸로
/// 끝난다('SmallRelic' → sanctum.relic) → 그걸로 시작한다('UltimatumKey' → map.ultimatum). 4글자 이상, 긴 것 먼저.
/// 부분 일치는 하위 카테고리(id에 '.')만, 여러 종류에 두루 붙는 낱말(base·fragment)은 빼고 —
/// 'UniqueShardBase'가 jewel.base로, 'UniqueFragment'(고유 조각)가 map.fragment로 가던 것.
pub fn category_by_class_id(defs: &Defs, class_id: &str) -> Option<(String, String)> {
    const GENERIC: [&str; 2] = ["base", "fragment"];
    let k = class_id.to_ascii_lowercase().replace([' ', '_'], "");
    let seg = |id: &str| id.rsplit('.').next().unwrap_or(id).to_string();
    if let Some(c) = defs.categories.iter().find(|c| seg(&c.1) == k) {
        return Some((c.1.clone(), c.2.clone()));
    }
    defs.categories
        .iter()
        .filter(|c| c.1.contains('.'))
        .map(|c| (seg(&c.1), c))
        .filter(|(s, _)| !GENERIC.iter().any(|g| s.contains(g)))
        .filter(|(s, _)| s.len() >= 4 && (k.ends_with(s.as_str()) || k.starts_with(s.as_str())))
        .max_by_key(|(s, _)| s.len())
        .map(|(_, c)| (c.1.clone(), c.2.clone()))
}

pub fn item_category(defs: &Defs, item: &ParsedItem) -> Option<(String, String)> {
    let by_class = category_of(defs, &item.item_class).or_else(|| {
        let id = crate::labels::get(item.game).item_classes.get(&item.item_class).cloned()?;
        category_by_class_id(defs, &id)
    });
    // 마법 아이템은 베이스 줄이 없고 이름에 섞여 있다('OO의 중형 스킬 군 주얼') → 이름에서 뽑은 베이스
    let base = base_of(defs, item);
    // 스킬 군 주얼은 아이템 종류가 그냥 '주얼'이라 종류로 찾으면 '모든 주얼'이 된다 (일반·심연·
    // 대중소 군 주얼이 다 섞인다). 종류가 최상위 묶음일 때 베이스로 더 좁은 카테고리가 나오면 그것.
    if let Some((id, _)) = &by_class {
        if !id.contains('.') {
            if let Some(narrow) = category_of(defs, &base).filter(|c| c.0.starts_with(&format!("{id}."))) {
                return Some(narrow);
            }
        }
    }
    by_class.or_else(|| category_of(defs, &base)).or_else(|| group_of_base(defs, &base))
}

/// 종류에 맞는 거래소 카테고리가 없으면 거래소 아이템 목록에서 그 베이스가 든 묶음(armour 등)이 카테고리면 그것.
/// 타지: 거래소에 '타지' 카테고리가 없고 방패·버클러 어디에도 안 들어간다 — '견목 타지' 매물 2493개가 카테고리
/// 없음·'모든 방어구'에선 그대로, 방패·버클러에선 0 (2026-12-13 카카오 실검색). 카테고리 없이 검색하면 옵션이 같은
/// 다른 종류(투구 등)까지 섞인다.
fn group_of_base(defs: &Defs, base: &str) -> Option<(String, String)> {
    if base.is_empty() {
        return None;
    }
    let group = defs.items.iter().find(|c| c.entries.iter().any(|e| e.type_ == base))?;
    defs.categories.iter().find(|c| c.1 == group.id).map(|c| (c.1.clone(), c.2.clone()))
}

/// 카테고리 → 한 단계 위 묶음. 무기는 한손/양손, 나머지는 상위 그룹(모든 방어구 등).
fn group_category(defs: &Defs, cat_id: &str) -> Option<(String, String)> {
    if cat_id.starts_with("weapon") {
        return hand_category(defs, cat_id);
    }
    let parent = cat_id.split('.').next().unwrap_or(cat_id);
    if parent == cat_id {
        return None; // 이미 최상위 (플라스크, 지도 …)
    }
    defs.categories.iter().find(|c| c.1 == parent).map(|c| (c.1.clone(), c.2.clone()))
}

/// 무기 카테고리 → 한 단계 위 묶음. 게임마다 거래소 묶음이 다르다:
/// POE1 '한손 무기'(weapon.one)·'양손 근접 무기', POE2 '임의의 한손/양손 근접 무기'·'임의의 원거리 무기'·
/// '임의의 시전자 무기'. 거래소에 그 묶음이 없으면 None (POE1 활·낚싯대 등).
fn hand_category(defs: &Defs, weapon_cat_id: &str) -> Option<(String, String)> {
    let tail = weapon_cat_id.rsplit('.').next().unwrap_or("");
    let has = |id: &str| defs.categories.iter().any(|c| c.1 == id);
    let find = |id: &str| defs.categories.iter().find(|c| c.1 == id).map(|c| (c.1.clone(), c.2.clone()));
    match tail {
        "rod" => None,
        // POE2 덫은 양손 무기지만 근접인지 원거리인지 아직 모른다 (거래소에 묶음이 생기면 다시 본다)
        t if t.contains("trap") => None,
        "bow" | "crossbow" => find("weapon.ranged"), // POE2만 있다
        // POE2 지팡이·마법봉·셉터는 시전자 무기 (POE1 지팡이는 양손 근접 — 아래로)
        "wand" | "sceptre" | "staff" if has("weapon.caster") => find("weapon.caster"),
        t if t.starts_with("two") || t.contains("staff") || t == "talisman" => {
            // 거래소엔 '양손 무기'가 따로 없고 '양손 근접 무기'뿐인데, 여기 오는 무기는 모두 근접이다
            find("weapon.twomelee").map(|c| (c.0, "양손 무기".to_string()))
        }
        _ => find("weapon.one").or_else(|| find("weapon.onemelee")),
    }
}

/// 마법 아이템처럼 이름에 접두/접미어가 섞인 경우 베이스만 (이름에 들어 있는 가장 긴 베이스)
fn resolve_base(defs: &Defs, name: &str) -> Option<String> {
    defs.types_by_len.iter().find(|b| name.contains(b.as_str())).cloned()
}

/// 젬 표시 이름 → (검색용 type, discriminator). 변성 젬은 {type: 기본 젬, text: 변성 이름, disc}.
fn resolve_gem(defs: &Defs, name: &str) -> Option<(String, Option<String>)> {
    let gems: Vec<_> = defs.items.iter().filter(|c| c.id == "gem").collect();
    let cats: Vec<_> = if gems.is_empty() { defs.items.iter().collect() } else { gems };
    for c in cats {
        for e in &c.entries {
            if e.text.as_deref() == Some(name) || (e.type_ == name && e.text.is_none()) {
                let t = if e.type_.is_empty() { name.to_string() } else { e.type_.clone() };
                return Some((t, e.disc.clone()));
            }
        }
    }
    None
}

/// 용병 소환장의 빌드 → (type, discriminator, 표시 이름). 거래소는 빌드마다 따로 색인한다
/// ({type: 'MiscScionWandAttacks', text: '용병 소환장 (역학술사)', disc: 'mercenary_warrant'}).
/// '악명 높은' 용병은 'X Noble' 항목 — 빌드 줄에 없으면 이름·용병 이름 줄에서 찾는다.
fn warrant_type(defs: &Defs, item: &ParsedItem) -> Option<(String, String, String)> {
    if item.merc_build.is_empty() {
        return None;
    }
    const NOBLE: &str = "악명 높은";
    let head = item.sections.iter().take(2).flatten().any(|l| l.contains(NOBLE));
    let mut wanted = vec![format!("용병 소환장 ({})", item.merc_build)];
    if head && !item.merc_build.contains(NOBLE) {
        wanted.insert(0, format!("용병 소환장 ({NOBLE} {})", item.merc_build));
    }
    for w in &wanted {
        for c in &defs.items {
            for e in &c.entries {
                if e.text.as_deref() == Some(w.as_str()) {
                    if let Some(d) = &e.disc {
                        return Some((e.type_.clone(), d.clone(), w.clone()));
                    }
                }
            }
        }
    }
    None
}

/// 용병 보조 줄 → 거래소 문구: '상위 효과 범위 증가 (등급: 3)' → '상위 효과 범위 증가 (3등급)'
fn merc_stat_text(line: &str) -> String {
    if let Some(head) = line.strip_suffix(')') {
        if let Some((name, grade)) = head.rsplit_once("(등급:") {
            let grade = grade.trim();
            if !grade.is_empty() && grade.chars().all(|c| c.is_ascii_digit()) {
                return format!("{} ({grade}등급)", name.trim_end());
            }
        }
    }
    line.to_string()
}

fn is_merc_support(line: &str) -> bool {
    merc_stat_text(line) != line
}

/// 검색에 쓸 베이스 이름. 마법 아이템과 희귀도 없는 신규 아이템은 이름에서 베이스를 뽑는다.
pub fn base_of(defs: &Defs, item: &ParsedItem) -> String {
    if !item.base_type.is_empty() {
        return item.base_type.clone();
    }
    if item.rarity == "마법" || item.rarity.is_empty() {
        return resolve_base(defs, &item.name).unwrap_or_else(|| item.name.clone());
    }
    item.name.clone()
}

// ---------------- 고를 수 있는 옵션 ----------------

/// (키, 표시 이름, 기본 선택)
pub type Opt = (String, String, bool);

/// 「희귀도: …」 칸을 두는 희귀도: (거래소 희귀도 선택지 id, 표시 이름). 희귀는 '고유 제외'로 충분해 두지 않는다
fn rarity_option(item: &ParsedItem) -> Option<(&'static str, &'static str)> {
    match item.rarity.as_str() {
        "마법" => Some(("magic", "마법")),
        "일반" => Some(("normal", "일반")),
        _ => None,
    }
}

pub fn available_options(item: &ParsedItem) -> Vec<Opt> {
    let mut opts = Vec::new();
    if item.rarity == "고유" {
        return opts; // 이름으로 특정되므로 위쪽 옵션이 없다
    }
    if item.rarity == "젬" {
        opts.push(("base".into(), "젬 이름".into(), true));
        if let Some(l) = item.gem_level {
            opts.push(("gem_level".into(), format!("젬 레벨 {l}+"), true));
        }
        if let Some(q) = item.gem_quality {
            opts.push(("gem_quality".into(), format!("퀄리티 {q}%+"), true));
        }
        return opts;
    }
    let base_label = if matches!(item.rarity.as_str(), "마법" | "희귀" | "일반" | "") || !item.base_type.is_empty() {
        "베이스"
    } else {
        "이름"
    };
    opts.push(("base".into(), base_label.into(), true));
    if let Some(l) = item.item_level {
        let what = if item.merc_build.is_empty() { "아이템 레벨" } else { "용병 레벨" };
        opts.push(("ilvl".into(), format!("{what} {l}+"), false));
    }
    // 마법·일반 아이템은 희귀 매물과 값이 따로 논다 → 기본으로 같은 희귀도만 (2026-12-15 사용자 요청). 옵션 창은 아이템 레벨 옆에
    if let Some((_, text)) = rarity_option(item) {
        opts.push(("rarity".into(), format!("희귀도: {text}"), true));
    }
    if item.max_links >= 5 {
        opts.push(("links".into(), format!("연결된 홈 {}+", item.max_links), false)); // 4링크 이하는 가격과 무관
    }
    opts
}

/// 미확인 고유 창에서 고른 고유를 찾을 아이템과 조건: 이름만 정하고 나머지는 옵션 창의 기본 체크 그대로 (미확인·타락 제외 …)
pub fn unidentified_pick(defs: &Defs, item: &ParsedItem, name: &str) -> (ParsedItem, BTreeSet<String>) {
    let item = ParsedItem { name: name.to_string(), ..item.clone() };
    let mut on: BTreeSet<String> = available_options(&item).into_iter().filter(|o| o.2).map(|o| o.0).collect();
    on.extend(mod_options(defs, &item).into_iter().filter(|m| m.2).map(|m| m.0));
    (item, on)
}

/// 검색 범위 (하나만): 베이스 / 같은 카테고리 / 상위 묶음. 기본은 '들어가는 칸' 기준 —
/// 장비는 같은 부위, 일반 주얼은 카테고리가 곧 '모든 주얼', 심연·스킬 군 주얼은 자기 종류.
/// 플라스크·팅크·호신부는 베이스가 곧 효과라 베이스, 장비가 아닌 것(지도 등)도 베이스.
pub fn scope_options(defs: &Defs, item: &ParsedItem) -> Vec<Opt> {
    if item.rarity == "고유" || item.rarity == "젬" {
        return Vec::new();
    }
    if !item.merc_build.is_empty() {
        // 용병 소환장: 같은 빌드 / 빌드 무관 (카테고리 '지도 조각'은 쓸모가 없다)
        let base = base_of(defs, item);
        return vec![
            ("base".into(), format!("빌드: {}", item.merc_build), true),
            ("cat".into(), format!("모든 {base}"), false),
        ];
    }
    let Some(cat) = item_category(defs, item) else { return Vec::new() };
    let group = group_category(defs, &cat.0);
    let top = cat.0.split('.').next().unwrap_or("");
    let slot_gear = matches!(top, "weapon" | "armour" | "accessory" | "jewel" | "heistequipment");
    // 스킬 군 주얼은 크기(대형/중형/소형)가 곧 물건이라 베이스로 찾는다 — 카테고리면 크기가 섞인다.
    // 일반(흰색) 아이템은 옵션이 없어 베이스가 곧 값이다 → 베이스 (2026-12-21 사용자 요청)
    let default = if slot_gear && cat.0 != "jewel.cluster" && item.rarity != "일반" { "cat" } else { "base" };
    let mut out = vec![("base".to_string(), "베이스".to_string(), default == "base"), ("cat".to_string(), cat.1, default == "cat")];
    if let Some(g) = group {
        out.push(("hand".into(), g.1, default == "hand"));
    }
    out
}

/// 소수 첫째 자리로 반올림 — 실제 이진 값 기준, 딱 절반이면 짝수 쪽.
/// (x*10을 반올림하면 곱하는 순간 오차가 사라져 401.05 → 401.0이 된다. 이진 값 기준으로는 401.1)
fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

/// 무기의 DPS 검색 기준값 → (필터 키, 긴 이름, 짧은 이름, 값). 20퀄 환산값을 쓰고,
/// 합계가 물리와 같으면(원소·카오스 없음) 물리만.
pub fn dps_targets(item: &ParsedItem) -> Vec<(&'static str, &'static str, &'static str, f64)> {
    let Some(d) = dps_info(item) else { return Vec::new() };
    let dps = d.q20_dps.unwrap_or(d.dps);
    let pdps = d.q20_pdps.unwrap_or(d.pdps);
    let r1 = round1;
    let mut out = Vec::new();
    if dps != 0.0 && r1(dps) != r1(pdps) {
        out.push(("dps", "DPS", "DPS", dps));
    }
    if pdps != 0.0 {
        out.push(("pdps", "물리 DPS", "물리", pdps));
    }
    if d.edps != 0.0 {
        out.push(("edps", "원소 DPS", "원소", d.edps));
    }
    // 타격당 피해는 옵션 창 위쪽 참고 줄(dps_lines)에 보여 주기만 한다 — 검색 조건으로는 쓰지 않는다
    // (사용자 요청, 2026-11-29)
    out
}

/// 방어 수치 검색 기준값 → (필터 키, 이름, 값, 20퀄 환산했나).
/// 거래소는 방어 수치를 20퀄 기준으로 갖고 있고, 환산은 단순 곱셈이다: 지금 값 × 1.20 / (1 + 퀄/100)
/// (게임에선 퀄리티가 로컬 % 증가와 더해지지만 거래소는 그걸 따지지 않는다).
/// 2026-11-30 실검색(퀄 5 이하 희귀 갑옷, 방어도 범위): 단순 곱셈이 POE1 20/20·POE2 10/10 맞고, 로컬 증가를
/// 더해 계산하면 3개가 범위 밖('방어도 및 에너지 보호막 40% 증가' 808 → 891, 거래소는 923으로 걸었다).
/// 타락: POE1은 타락도 환산(10/10), POE2는 환산하지 않는다(적힌 값 448·460·437·414가 그대로 400~460에 걸림).
/// 지금 값이 이미 내림된 수라 환산값도 내림한다 (이 아이템 자신이 조건에서 빠지지 않게).
///
/// 정신력(POE2 셉터 등)도 같은 묶음(equipment_filters.spirit)이고 속성 줄의 최종값으로 걸린다 — 베이스 정신력에
/// '정신력 +#'·'#% 증가' 옵션이 다 반영된 값이라 옵션 구성이 달라도 최종 정신력이 같으면 잡힌다.
/// 퀄리티와 무관해 환산하지 않는다 (2026-12-09 실검색: 정신력 160+ 셉터 5개 모두 속성 줄 160 이상, 퀄 21도 162 = 100 × 1.62).
pub fn defence_targets(item: &ParsedItem) -> Vec<(&'static str, &'static str, f64, bool)> {
    let vals = [
        ("ar", "방어도", item.armour, true),
        ("ev", "회피", item.evasion, true),
        ("es", "에너지 보호막", item.energy_shield, true),
        ("spirit", "정신력", item.spirit, false),
    ];
    let scale = item.quality < 20 && !(item.game == Game::Poe2 && item.corrupted);
    let q = item.quality as f64;
    vals.iter()
        .filter_map(|&(key, label, v, by_quality)| {
            let v = v.filter(|x| *x > 0.0)?;
            let scale = scale && by_quality;
            let v = if scale { (v * 120.0 / (100.0 + q) + 1e-9).floor() } else { v };
            Some((key, label, v, scale))
        })
        .collect()
}

/// 20퀄을 넘는 장비(타락 등): 퀄리티 N% 이상 (기본은 끔). 20 이하는 누구나 맞출 수 있어 값과 무관하다
pub fn quality_options(item: &ParsedItem) -> Vec<Opt> {
    if item.quality > 20 && item.gem_quality.is_none() {
        vec![("quality".into(), format!("퀄리티 {}%+", item.quality), false)]
    } else {
        Vec::new()
    }
}

pub fn defence_options(item: &ParsedItem) -> Vec<Opt> {
    defence_targets(item)
        .into_iter()
        .map(|(k, label, v, q20)| (k.to_string(), format!("{label} {}+{}", comma0(v), if q20 { " (20퀄)" } else { "" }), false))
        .collect()
}

/// 경로석 보상 합계 속성 줄('무리 규모: +9% (augmented)') → 엔드게임 필터 (id, 줄 이름, 값, 단위 '%' 또는 '').
/// 필터 이름과 줄 이름이 같거나, 필터 이름에서 앞의 '경로석 '을 뗀 것과 같거나('경로석 무리 규모' ↔ '무리 규모',
/// '경로석 부활' ↔ '부활 횟수'의 앞부분), 도움말과 같으면('경로석 IIR' 도움말 '아이템 희귀도 증가') 잇는다.
/// 2026-12-12 1.0 경로석 복사 글: 부활 횟수 · 무리 규모 · 몬스터 희귀도 · 몬스터 효율 · 경로석 출현 확률
pub fn map_reward_targets(defs: &Defs, item: &ParsedItem) -> Vec<(String, String, f64, &'static str)> {
    if item.map_tier.is_none() {
        return Vec::new();
    }
    let flat = |s: &str| s.replace(' ', "");
    item.other_props
        .iter()
        .filter_map(|(label, v, unit)| {
            let l = flat(label);
            let (fid, ..) = defs.map_filters.iter().find(|(_, text, tip)| {
                let t = flat(text);
                let short = flat(text.strip_prefix("경로석 ").unwrap_or(text));
                // 설명이 줄 이름으로 시작해도: '아이템 희귀도: +28%' ↔ 필터 '경로석 IIR'(설명 '아이템 희귀도 증가'), 2026-12-13 실제 복사 글
                let tip_hit = !tip.is_empty() && (flat(tip) == l || (l.chars().count() >= 4 && flat(tip).starts_with(&l)));
                t == l || short == l || tip_hit || (short.chars().count() >= 2 && l.starts_with(&short))
            })?;
            Some((fid.clone(), label.clone(), *v, *unit))
        })
        .collect()
}

pub fn map_reward_options(defs: &Defs, item: &ParsedItem) -> Vec<Opt> {
    map_reward_targets(defs, item)
        .into_iter()
        .map(|(fid, label, v, unit)| (format!("mapf:{fid}"), format!("{label} {}{unit}+", comma0(v)), false))
        .collect()
}

pub fn dps_options(item: &ParsedItem) -> Vec<Opt> {
    dps_targets(item).into_iter().map(|(k, _, short, v)| (k.to_string(), format!("{short} {}", comma1(v)), false)).collect()
}

/// 옵션 문구 (자르지 않는다 — 긴 문구는 화면이 줄바꿈한다)
fn mod_label(group: &[String]) -> String {
    group.iter().map(|t| strip_ranges(t)).collect::<Vec<_>>().join("\n")
}

/// 옵션 묶음에서 표식 줄('작열의 총주교 아이템' 등)을 걸러낸다 → (옵션 묶음들, [(필터, 문구)])
/// 파서가 어디에도 담지 못한 줄과 거래소에 없는 꼬리표가 붙은 줄을 가린 것
#[derive(Default)]
pub struct Loose {
    /// '스킬 부여: 14레벨 충격장' (뒤 '(최대 레벨 18)'을 뗀 것) — 거래소 skill 구역
    pub skill: Vec<String>,
    /// 머리말 없는 복사의 일반 옵션 (문구 틀이 아는 옵션 문장)
    pub explicit: Vec<String>,
    /// 머리말이 있는 복사인데 머리말·꼬리표 없이 남은 옵션 문장 — 어느 구역인지 모른다. 검색에 쓰지 않고
    /// 보여만 준다 (새 표시가 나오면 바로 드러나게)
    pub unknown: Vec<String>,
}

/// 줄 끝 괄호 하나를 뗀다: '스킬 부여: 14레벨 충격장 (최대 레벨 18)' → '스킬 부여: 14레벨 충격장'
fn strip_paren_tail(s: &str) -> &str {
    match s.strip_suffix(')').and_then(|b| b.rfind(" (")) {
        Some(i) => s[..i].trim_end(),
        None => s,
    }
}

pub fn classify_loose(defs: &Defs, item: &ParsedItem, sd: Option<&StatDesc>) -> Loose {
    let mut out = Loose::default();
    if item.rarity == "젬" {
        return out; // 젬 설명 줄은 스킬 수치다 (옵션이 아니다)
    }
    let lines = item
        .loose_lines
        .iter()
        .cloned()
        .chain(item.tagged_mods.iter().filter(|(tag, _)| !defs.stats.contains_key(tag)).map(|(_, l)| l.clone()));
    for line in lines {
        if defs.flags.contains_key(line.trim()) {
            continue;
        }
        if let Some(t) = defs.stats.get("skill") {
            let bare = strip_paren_tail(&line);
            if let Some(c) = [line.as_str(), bare].into_iter().find(|c| lookup_stat(t, c, false, None, None).is_some()) {
                out.skill.push(c.to_string());
                continue;
            }
        }
        // '몬스터 레벨: 83' 같은 속성 줄은 문구 틀에 비슷한 문장이 있어도 옵션이 아니다
        if crate::item::is_prop_line(&line) {
            continue;
        }
        let known = match sd {
            Some(sd) => !sd.matches(&strip_ranges(&line)).is_empty(),
            None => defs.stats.get("explicit").is_some_and(|t| lookup_exact(t, &line, false, None).is_some()),
        };
        if known {
            if item.has_headers {
                out.unknown.push(line);
            } else {
                out.explicit.push(line);
            }
        }
    }
    out
}

/// 꼬리표 → 오버레이 구역 종류 / 조건 설명 이름
fn tag_kind(tag: &str) -> (&'static str, &'static str) {
    match tag {
        "rune" => ("rune", "룬"),
        "crafted" => ("crafted", "제작 옵션"),
        "imbued" => ("imbued", "부여된 보조"),
        _ => ("tagged", "기타 옵션"),
    }
}

fn split_flags(defs: &Defs, item: &ParsedItem, sd: Option<&StatDesc>) -> (Vec<Vec<String>>, Vec<(String, String)>) {
    let mut flags: Vec<(String, String)> = Vec::new();
    let mut note = |line: &str| -> bool {
        let Some((kind, id)) = defs.flags.get(line.trim()) else { return false };
        let entry = (format!("{kind}:{id}"), line.trim().to_string());
        if !flags.contains(&entry) {
            flags.push(entry);
        }
        true
    };
    let mut groups = Vec::new();
    // 머리말 없는 복사는 일반 옵션이 머리말 없이 온다 → 문구 틀이 아는 줄을 한 줄씩
    let plain: Vec<Vec<String>> = if item.has_headers {
        Vec::new()
    } else {
        classify_loose(defs, item, sd).explicit.into_iter().map(|l| vec![l]).collect()
    };
    for g in item.explicit_groups.iter().chain(&plain) {
        let kept: Vec<String> = g.iter().filter(|l| !note(l)).cloned().collect();
        if !kept.is_empty() {
            groups.push(kept);
        }
    }
    for line in item.raw.lines() {
        note(line); // 표식만 따로 적힌 구획도 있다
    }
    (groups, flags)
}

/// 인챈트 줄을 실제 옵션 단위로 묶는다. 군 주얼 인챈트처럼 한 옵션이 두 줄인 경우가 있어
/// 사전에 있는 조합을 길게부터 맞춘다 (한 줄짜리는 사전에 없어도 남긴다).
fn enchant_groups(defs: &Defs, item: &ParsedItem, sd: Option<&StatDesc>) -> Vec<String> {
    let lines = &item.enchant_mods;
    let empty = StatTables::default();
    let t = defs.stats.get("enchant").unwrap_or(&empty);
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        for len in (1..=3.min(lines.len() - i)).rev() {
            let cand = lines[i..i + len].join("\n");
            if len == 1 || lookup_stat(t, &cand, false, None, sd).is_some() {
                out.push(cand);
                i += len;
                break;
            }
        }
    }
    out
}

/// 아이템이 실제로 가진 옵션 → (키, 표시 문구, 기본 선택, 종류)
/// 옵션 창에서 고를 수 없게(비활성 체크 상자) 할 줄: 거래소 옵션과 어떤 변형으로도 잇지 못하는 것 —
/// 고르면 검색이 '대조하지 못한 옵션'으로 막힌다 (일품 룬·알두르의 유산 같은 기능 룬처럼 거래소가 검색을 지원하지
/// 않는 옵션, 2026-12-13 전수 점검). checked_query와 같은 기준 (로컬/전역 변형까지 다 해 본다)
pub fn unsearchable_keys(defs: &Defs, item: &ParsedItem, mods: &[(String, String, bool, &'static str)]) -> HashSet<String> {
    mods.iter()
        .filter(|m| m.3 != "unknown")
        .filter(|m| {
            let sel: BTreeSet<String> = [m.0.clone()].into_iter().collect();
            [Variant::Auto, Variant::Local, Variant::Global]
                .into_iter()
                .all(|v| !build_query(defs, item, &sel, "securable", v).1.unmatched.is_empty())
        })
        .map(|m| m.0.clone())
        .collect()
}

pub fn mod_options(defs: &Defs, item: &ParsedItem) -> Vec<(String, String, bool, &'static str)> {
    let mut out = mod_options_with(defs, item, crate::statdesc::get(item.game).as_deref());
    // 유사 옵션 (합계): 아이템 옵션 다음, 표식·용병·분류 못 한 옵션 앞에
    let at = out.iter().position(|o| matches!(o.3, "flag" | "merc_skill" | "merc_support" | "unknown")).unwrap_or(out.len());
    let sums = sum_rows(defs, item, crate::statdesc::get(item.game).as_deref()).into_iter().map(|(n, label)| (format!("sum:{n}"), label, false, "sum"));
    let pseudo = pseudo_totals(defs, item).into_iter().map(|(i, t)| (format!("pseudo:{i}"), format!("(유사) {}", crate::pseudo::RULES[i].label(t)), false, "pseudo"));
    out.splice(at..at, sums.chain(pseudo).collect::<Vec<_>>());
    out
}

/// 합쳐지는 옵션 (2026-12-12 사용자 요청): 서로 다른 접사(혼합 옵션 '주문 피해 증가 + 마나'와 단일 옵션, 접두·접미
/// 희귀도)에 나뉘어 붙어 게임이 한 줄로 합쳐 보여 주는 스탯. 거래소도 합친 값 하나로 갖고 있다.
/// 접사 줄은 그대로 두고 합계 줄을 하나 더 보여 준다 — 사용자가 어느 쪽을 원할지 모른다.
/// 옵션 표(mods_dump)에서 같이 붙을 수 있는 것으로 뽑은 것 중 사용자가 고른 스탯만
/// (방어 %·마나·생명력은 속성 줄·유사 옵션이 맡는다). 두 게임이 같은 번호를 쓴다
const SUM_STATS: [&str; 7] = [
    "stat_2974417149", // 주문 피해 #% 증가
    "stat_586295982",  // 주문 피해 #% 증폭 (마법봉)
    "stat_2886964002", // 주문 피해 #% 증폭 (지팡이)
    "stat_3217704906", // 주문 피해 #% 증폭 (집중구)
    "stat_803737631",  // 정확도 +#
    "stat_691932474",  // 정확도 +# (무기 자체)
    "stat_3917489142", // 발견하는 아이템 희귀도 #% 증가
];

/// 거래소 조건 id('explicit.stat_123')의 스탯 부분 ('stat_123')
fn stat_part(id: &str) -> &str {
    id.split_once('.').map_or(id, |x| x.1)
}

/// (스탯 번호, 옵션 창 문구): 이 아이템에서 두 접사 이상에 걸친 SUM_STATS.
/// 문구는 지금 수치를 더한 한 줄 ('주문 피해 24% 증가' + '주문 피해 50% 증가' → '주문 피해 74% 증가').
/// 고유 아이템은 만들지 않는다 (옵션이 정해져 있어 접사 줄로 충분)
fn sum_rows(defs: &Defs, item: &ParsedItem, sd: Option<&StatDesc>) -> Vec<(String, String)> {
    if item.rarity == "고유" {
        return Vec::new();
    }
    let en = (!defs.en_stats.is_empty()).then_some(&defs.en_stats);
    let (groups, _) = split_flags(defs, item, sd);
    let mut found: Vec<(&str, Vec<String>)> = Vec::new(); // (스탯, 접사마다 그 줄)
    for g in &groups {
        let (mut matched, _) = match_mods(defs, "explicit", g, &item.prop_labels, Variant::Auto, sd, en);
        drop_map_alts(defs, item, "explicit", sd, &mut matched);
        for (sid, text, _, _, _, alts) in matched {
            let Some(stat) = SUM_STATS.iter().find(|s| stat_part(&sid) == **s) else { continue };
            if !alts.is_empty() {
                continue;
            }
            match found.iter_mut().find(|f| f.0 == *stat) {
                Some(f) => f.1.push(strip_ranges(&text)),
                None => found.push((stat, vec![strip_ranges(&text)])),
            }
        }
    }
    let first = |s: &str| numbers(s).first().and_then(|&(a, b)| s[a..b].parse::<f64>().ok());
    found
        .into_iter()
        .filter(|f| f.1.len() >= 2)
        .filter_map(|(stat, lines)| {
            let total: f64 = lines.iter().map(|l| first(l)).sum::<Option<f64>>()?;
            let (a, b) = *numbers(&lines[0]).first()?;
            Some((stat.trim_start_matches("stat_").to_string(), format!("{}{}{}", &lines[0][..a], short_g(total), &lines[0][b..])))
        })
        .collect()
}

/// 유사 옵션 합계 (규칙 번호, 합계) — 아이템에 그 합계에 들어가는 옵션이 하나라도 있는 것만.
/// 옵션 줄마다 지금 수치로 검색 조건을 만들어 본 값을 스탯 번호별로 모아 규칙표(pseudo.rs)대로 더한다.
/// 옵션 구역(명시·고정·분열·인챈트·룬·제작 …)은 가리지 않는다 — 거래소도 다 더한다
/// 합쳐질 때만 만든다 (2026-12-09 사용자 요청): 들어가는 옵션 줄이 2개 이상이어야 한다 — 옵션 한 줄뿐이면
/// 그 줄을 체크하면 되니 유사 줄은 군더더기다. 단 원소 저항은 한 줄이어도 만든다 (pseudo::SINGLE_LINE_OK). 로컬 옵션(pseudo::LOCAL — 방어구 '에너지 보호막 최대치 +#'는
/// 속성 줄 '에너지 보호막 N+'로 검색된다)은 줄 수에 안 센다. 고유 아이템은 만들지 않는다 (옵션별 지금 수치로 검색).
pub fn pseudo_totals(defs: &Defs, item: &ParsedItem) -> Vec<(usize, f64)> {
    if item.rarity == "고유" {
        return Vec::new();
    }
    let poe1 = item.game == Game::Poe1;
    let mut vals: HashMap<String, f64> = HashMap::new();
    let mut lines: Vec<HashMap<String, f64>> = Vec::new(); // 옵션 줄마다 (스탯 → 값)
    for (key, _, _, kind) in mod_options_with(defs, item, crate::statdesc::get(item.game).as_deref()) {
        if !["mod:", "imod:", "emod:", "fmod:", "tmod:"].iter().any(|p| key.starts_with(p)) {
            continue;
        }
        // POE2 룬 줄은 합치지 않는다 — 룬 옵션(rune.)으로 따로 검색하고, 룬은 갈아 끼울 수 있다 (2026-12-10)
        if kind == "rune" {
            continue;
        }
        let sel: BTreeSet<String> = [key.clone(), base_key(&key, true), dir_key(&key, Dir::Up)].into_iter().collect();
        let (q, _) = build_query(defs, item, &sel, "securable", Variant::Auto);
        // 'count' 묶음(같은 문장의 스탯 후보들)은 어느 스탯인지 몰라 뺀다
        let mut line: HashMap<String, f64> = HashMap::new();
        for g in q["query"]["stats"].as_array().into_iter().flatten().filter(|g| g["type"] == "and") {
            for f in g["filters"].as_array().into_iter().flatten() {
                let (Some(id), Some(v)) = (f["id"].as_str(), f["value"]["min"].as_f64().or_else(|| f["value"]["max"].as_f64())) else { continue };
                let bare = id.rsplit('.').next().unwrap_or(id).to_string();
                *vals.entry(bare.clone()).or_default() += v;
                *line.entry(bare).or_default() += v;
            }
        }
        lines.push(line);
    }
    crate::pseudo::RULES
        .iter()
        .enumerate()
        .filter(|(_, r)| r.poe2 || poe1)
        .filter(|(_, r)| {
            let joined = |l: &HashMap<String, f64>| crate::pseudo::total(r, poe1, |s| l.get(s).copied().filter(|_| !crate::pseudo::LOCAL.contains(&s))).is_some();
            let need = if crate::pseudo::SINGLE_LINE_OK.contains(&r.id) { 1 } else { 2 };
            lines.iter().filter(|l| joined(l)).count() >= need
        })
        .filter_map(|(i, r)| crate::pseudo::total(r, poe1, |s| vals.get(s).copied()).filter(|t| *t != 0.0).map(|t| (i, t)))
        .collect()
}

/// 꼬리표 옵션 줄(룬 …)을 옵션 하나씩으로 묶는다 → [(첫 줄 번호, 줄 수)] (거래소에 있는 꼬리표만).
/// 한 옵션이 여러 줄인 룬(지콰니의 명제·아마나무의 응시·발현된 가능성·조각된 교활함)은 줄마다 '(rune)'이 붙어
/// 한 줄씩은 거래소 옵션과 못 잇는다 (거래소 사전엔 줄바꿈 든 한 문장). 그래서 혼자서 못 잇는 줄만, 같은 꼬리표의
/// 아래 줄과 합쳐(2~3줄) 거래소 옵션 하나로 이어질 때 묶는다 — 혼자 이어지는 줄은 그대로라 되던 검색은 안 바뀐다 (2026-12-13)
fn tagged_groups(defs: &Defs, item: &ParsedItem, sd: Option<&StatDesc>) -> Vec<(usize, usize)> {
    let en = (!defs.en_stats.is_empty()).then_some(&defs.en_stats);
    let tm = &item.tagged_mods;
    // 이 줄들이 거래소 옵션 하나로 (남는 줄 없이) 이어지나
    let one = |tag: &str, lines: &[String]| {
        let (m, missed) = match_mods(defs, tag, lines, &item.prop_labels, Variant::Auto, sd, en);
        missed.is_empty() && m.len() == 1
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < tm.len() {
        let tag = tm[i].0.as_str();
        if !defs.stats.contains_key(tag) {
            i += 1;
            continue;
        }
        let mut len = 1;
        if !one(tag, std::slice::from_ref(&tm[i].1)) {
            for n in 2..=3.min(tm.len() - i) {
                if tm[i..i + n].iter().any(|t| t.0 != tag) {
                    break;
                }
                let lines: Vec<String> = tm[i..i + n].iter().map(|t| t.1.clone()).collect();
                if one(tag, &lines) {
                    len = n;
                    break;
                }
            }
        }
        out.push((i, len));
        i += len;
    }
    out
}

pub fn mod_options_with(defs: &Defs, item: &ParsedItem, sd: Option<&StatDesc>) -> Vec<(String, String, bool, &'static str)> {
    let mut out = Vec::new();
    // 삿된/바알 고유 속성은 기본 체크 (그 아이템의 값을 정하는 옵션)
    let marked = |text: &str| item.marked.iter().any(|m| m == text);
    for (i, line) in enchant_groups(defs, item, sd).iter().enumerate() {
        let on = line.lines().any(marked);
        out.push((format!("emod:{i}"), mod_label(std::slice::from_ref(line)), on, "enchant"));
    }
    for (i, line) in item.implicit_mods.iter().enumerate() {
        out.push((format!("imod:{i}"), mod_label(std::slice::from_ref(line)), marked(line), "implicit"));
    }
    let loose = classify_loose(defs, item, sd);
    for (i, line) in loose.skill.iter().enumerate() {
        out.push((format!("skill:{i}"), line.clone(), false, "skill"));
    }
    // 꼬리표 옵션(룬 …)은 게임 화면처럼 고정 속성과 일반 옵션 사이에. 거래소에 없는 꼬리표는 위 loose로 갔다
    // 여러 줄 룬은 한 칸으로 (키는 첫 줄 번호)
    for (i, n) in tagged_groups(defs, item, sd) {
        let tag = &item.tagged_mods[i].0;
        let lines: Vec<String> = item.tagged_mods[i..i + n].iter().map(|t| t.1.clone()).collect();
        out.push((format!("tmod:{i}"), mod_label(&lines), lines.iter().any(|l| marked(l)), tag_kind(tag).0));
    }
    let (groups, flags) = split_flags(defs, item, sd);
    for (i, g) in groups.iter().enumerate() {
        out.push((format!("mod:{i}"), mod_label(g), g.iter().any(|l| marked(l)), "explicit"));
    }
    for (i, line) in item.fractured_mods.iter().enumerate() {
        out.push((format!("fmod:{i}"), mod_label(std::slice::from_ref(line)), false, "fractured"));
    }
    for (fid, text) in flags {
        // 타락·두 번 타락 표시도 기본 체크 (타락한 아이템은 더 바꿀 수 없어 값이 다르다)
        let on = matches!(fid.as_str(), "misc:corrupted" | "misc:twice_corrupted");
        out.push((format!("flag:{fid}"), text, on, "flag"));
    }
    // 타락하지 않은 아이템: 「타락 제외」 (기본 체크, 2026-12-10 사용자 요청) — 타락 매물은 더 바꿀 수 없어 보통 싸게 나와
    // 시세를 끌어내린다. 타락한 아이템의 「타락」 표식과 짝이라 같은 '아이템 표식' 칸 맨 밑에 둔다
    if !item.corrupted && matches!(item.rarity.as_str(), "일반" | "마법" | "희귀" | "고유" | "젬") {
        out.push(("not_corrupted".into(), "타락 제외".into(), true, "flag"));
    }
    if let Some((lo, hi, on)) = unique_mod_count(&groups, item) {
        out.push(("mod_count".into(), format!("속성 부여 {}", count_text(lo, hi)), on, "flag"));
    }
    if item.unidentified {
        out.push(("unidentified".into(), "미확인".into(), true, "flag"));
    }
    // 마법 아이템: 빈 접두어·접미어 자리도 값이라 비어 있는 쪽은 '빈 자리 1개'로 찾는 칸
    // (머리말로 셀 수 있는 복사일 때만, 2026-12-15 사용자 요청). '희귀도: 마법' 칸은 위쪽 옵션(available_options)
    if item.rarity == "마법" {
        if item.has_headers {
            for (key, n, text) in [("empty_prefix", item.prefixes, "빈 접두어 1개"), ("empty_suffix", item.suffixes, "빈 접미어 1개")] {
                if n == 0 {
                    out.push((key.into(), text.into(), false, "flag"));
                }
            }
        }
    }
    for (i, (_, line)) in item.merc_mods.iter().enumerate() {
        let (label, kind) = if is_merc_support(line) { (format!("└ {line}"), "merc_support") } else { (line.clone(), "merc_skill") };
        out.push((format!("merc:{i}"), label, false, kind));
    }
    // 분류 못 한 옵션: 고를 수 없게 보여만 준다
    for (i, line) in loose.unknown.iter().enumerate() {
        out.push((format!("unknown:{i}"), strip_ranges(line), false, "unknown"));
    }
    out
}

/// 피해 유형 (DPS 보기에서 고르는 차례): 긴 이름, 짧은 이름
pub const DMG_TYPES: [(&str, &str); 5] = [("물리", "물"), ("화염", "화"), ("냉기", "냉"), ("번개", "번"), ("카오스", "카")];
/// 다 고른 것 (물리·화염·냉기·번개·카오스)
pub const DMG_ALL: u8 = 0b1_1111;

/// 옵션 창 맨 윗줄에 보여 줄 무기 DPS — 보기 전용 (검색 조건은 `dps_targets`).
/// 고른 피해 유형(비트 i = DMG_TYPES[i])만 더해 보여 준다. 물리는 20퀄 미만이고 타락이 아니면 20퀄 환산값
#[derive(Clone, Debug, PartialEq)]
pub struct DpsView {
    pub q20: bool,
    /// 유형별 DPS (DMG_TYPES 차례)
    pub dps: [f64; 5],
    pub aps: f64,
}

impl DpsView {
    /// 고른 유형의 (DPS 합, 타격당 피해 합)
    pub fn picked(&self, pick: u8) -> (f64, f64) {
        let dps: f64 = (0..5).filter(|i| pick & (1 << i) != 0).map(|i| self.dps[i]).sum();
        (dps, if self.aps > 0.0 { dps / self.aps } else { 0.0 })
    }
}

pub fn dps_view(item: &ParsedItem) -> Option<DpsView> {
    let d = dps_info(item)?;
    let q20 = d.q20_pdps.is_some();
    let [f, c, l] = d.ele_each;
    Some(DpsView { q20, dps: [d.q20_pdps.unwrap_or(d.pdps), f, c, l, d.cdps], aps: d.aps })
}

/// 고른 유형 이름표 조각 (글, 유형 번호 — 색을 칠할 것): 다 고르면 '모든', 원소 셋을 다 고르면 '원소'로 묶는다.
/// 물+화+냉+번 → 물+원소, 물+카 → 물+카
pub fn dps_pick_label(pick: u8) -> Vec<(&'static str, Option<usize>)> {
    if pick & DMG_ALL == DMG_ALL {
        return vec![("모든", None)];
    }
    if pick == 1 {
        return vec![("물리", Some(0))]; // 물리 하나만이면 줄이지 않고
    }
    let has = |i: usize| pick & (1 << i) != 0;
    let mut parts: Vec<(&'static str, Option<usize>)> = Vec::new();
    let mut push = |p: (&'static str, Option<usize>)| {
        if !parts.is_empty() {
            parts.push(("+", None));
        }
        parts.push(p);
    };
    if has(0) {
        push(("물", Some(0)));
    }
    if has(1) && has(2) && has(3) {
        push(("원소", None));
    } else {
        for i in 1..4 {
            if has(i) {
                push((DMG_TYPES[i].1, Some(i)));
            }
        }
    }
    if has(4) {
        push(("카", Some(4)));
    }
    parts
}

/// 옵션 창 제목: 고유·젬은 아이템 이름, 그 외는 베이스 이름
pub fn options_title(defs: &Defs, item: &ParsedItem) -> String {
    let base = base_of(defs, item);
    if matches!(item.rarity.as_str(), "고유" | "젬") || base == item.search_label() {
        item.search_label().to_string()
    } else {
        base
    }
}

/// 옵션 창의 기본 선택
#[allow(dead_code)] // 비교 시험에서 쓴다
pub fn default_selection(defs: &Defs, item: &ParsedItem) -> BTreeSet<String> {
    let scope = scope_options(defs, item);
    let mut opts = available_options(item);
    if !scope.is_empty() {
        opts.retain(|o| o.0 != "base"); // 범위 줄에 '베이스'가 들어간다
    }
    opts.into_iter().chain(scope).filter(|o| o.2).map(|o| o.0).collect()
}

// ---------------- 쿼리 ----------------

/// 무엇으로 검색했는지 사람이 읽는 설명
#[derive(Debug, Clone, Default)]
pub struct QueryInfo {
    pub title: String,
    pub criteria: Vec<String>,
    pub note: String,
    pub used_local: bool,
    /// 고른 옵션 중 거래소 옵션과 대조하지 못한 것 (표시 문구). 있으면 검색하지 않는다.
    pub unmatched: Vec<String>,
    /// 카카오 사전엔 아직 없고 국제 사전에만 있는 번호로 건 옵션 (표시 문구) — 검색은 하되 카카오 페이지 열기는 막는다
    pub intl_only: Vec<String>,
}

/// 숫자 찾기 (`-?\d+(?:\.\d+)?`): (시작, 끝)
fn numbers(s: &str) -> Vec<(usize, usize)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let neg = b[i] == b'-' && i + 1 < b.len() && b[i + 1].is_ascii_digit();
        if neg || b[i].is_ascii_digit() {
            i += if neg { 1 } else { 0 };
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            out.push((start, i));
        } else {
            i += 1;
        }
    }
    out
}

/// '24(25-20)'처럼 현재값 뒤에 붙는 계층 범위 → [(앞 수, 뒤 수)] (부호 없이)
fn tier_ranges(text: &str) -> Vec<(f64, f64)> {
    let b = text.as_bytes();
    let num = |i: &mut usize| -> Option<f64> {
        let start = *i;
        while *i < b.len() && (b[*i].is_ascii_digit() || b[*i] == b'.') {
            *i += 1;
        }
        text[start..*i].parse().ok()
    };
    let skip_ws = |i: &mut usize| {
        while *i < b.len() && b[*i] == b' ' {
            *i += 1;
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = text[i..].find('(') {
        let mut j = i + p + 1;
        skip_ws(&mut j);
        let before_ok = i + p > 0 && b[..i + p].last().is_some_and(|c| c.is_ascii_digit() || *c == b' ');
        if let (true, Some(a)) = (before_ok, num(&mut j)) {
            skip_ws(&mut j);
            let sep = text[j..].chars().next();
            if matches!(sep, Some('-' | '–' | '~')) {
                j += sep.unwrap().len_utf8();
                skip_ws(&mut j);
                if let Some(c) = num(&mut j) {
                    out.push((a, c));
                }
            }
        }
        i = i + p + 1;
    }
    out
}

/// '+123(115-129)'처럼 현재값 뒤에 붙는 계층 범위 → [(현재값, 범위 앞 수, 범위 뒤 수)]
/// (`(-?\d+(?:\.\d+)?)\s*\(\s*(-?\d+(?:\.\d+)?)\s*[-–~]\s*(-?\d+(?:\.\d+)?)`)
fn tier_rolls(text: &str) -> Vec<(f64, f64, f64)> {
    let nums = numbers(text);
    let num = |(a, b): (usize, usize)| text[a..b].parse::<f64>().unwrap_or(0.0);
    let mut out = Vec::new();
    let mut k = 0;
    while k < nums.len() {
        let (_, end) = nums[k];
        let rest = &text[end..];
        let after = rest.trim_start();
        if let Some(inner) = after.strip_prefix('(') {
            let inner_t = inner.trim_start();
            let off = text.len() - inner_t.len();
            if let Some(&(s2, e2)) = nums.iter().find(|n| n.0 == off) {
                let tail = text[e2..].trim_start();
                if tail.starts_with('-') || tail.starts_with('–') || tail.starts_with('~') {
                    // 뒤 수: '115-129'는 숫자 찾기가 '-129'로 읽는다 → 이음표 '-'에 바로 붙은 '-'는 떼고 읽는다
                    let hi = nums.iter().find(|n| n.0 >= e2).map(|&(s3, e3)| {
                        if text[e2..s3].trim().is_empty() && text[s3..].starts_with('-') { num((s3 + 1, e3)) } else { num((s3, e3)) }
                    });
                    out.push((num(nums[k]), num((s2, e2)), hi.unwrap_or(f64::NAN)));
                    // 다음 찾기는 이 범위 뒤에서 (겹치지 않게)
                    k = nums.iter().position(|n| n.0 > e2).unwrap_or(nums.len());
                    continue;
                }
            }
        }
        k += 1;
    }
    out
}

/// 계층 범위가 좁고 값이 작아 1 차이가 큰 롤인가: 정수 범위, 폭 2 이하, 범위 값 10 이하.
/// '+6(5-6) 모든 주문 스킬 레벨'을 계층 최소값(5 이상)으로 걸면 한 단계 낮은 5짜리가 다 섞인다 —
/// 이런 줄은 현재 수치로 건다. 중요한 옵션을 놓치지 않는 쪽으로 넉넉히 잡았다 (사용자 요청, 2026-12-09.
/// RePoE 옵션 표로 세어 보면 POE2 장비·주얼 옵션 중 최대 저항·스킬 레벨·공격 및 시전 속도 등이 걸린다).
fn exact_tier(lo: f64, hi: f64) -> bool {
    lo.fract() == 0.0 && hi.fract() == 0.0 && (hi - lo).abs() <= 2.0 && lo.abs().max(hi.abs()) <= 10.0
}

/// 계층 범위 하나를 현재값으로 걸지: 사용자가 정했으면(옵션 창에서 수를 눌러) 그대로, 아니면 `exact_tier`
fn use_now(current: Option<bool>, lo: f64, hi: f64) -> bool {
    current.unwrap_or_else(|| exact_tier(lo, hi))
}

/// 줄의 계층 범위마다 걸 하한: 보통은 계층 최소값(같은 계층 이상), 1 차이가 큰 롤(`exact_tier`)은 현재값
fn tier_floors(text: &str, current: Option<bool>) -> Vec<f64> {
    tier_rolls(text).into_iter().map(|(cur, lo, hi)| if use_now(current, lo, hi) { cur } else { lo }).collect()
}

/// 계층 범위의 최소값들 (시험용)
#[cfg(test)]
fn tier_mins(text: &str) -> Vec<f64> {
    tier_rolls(text).into_iter().map(|r| r.1).collect()
}

/// 수치가 하나뿐인 옵션은 하한을 건다. 같은 계층을 찾는 것이라 현재 값이 아니라 그 계층의
/// 최소값을 쓴다 ('+123(115-129)' → 115). 범위 표기가 없으면 현재 값.
/// 같은 스탯 두 조건의 값을 하나로: min+min, max+max(부호 뒤집힌 것끼리). 값이 없거나 선택지형이라
/// 똑같으면 그대로(Null = 값 없음 그대로). 방향이 서로 다르면(min과 max) 합칠 수 없어 None — 따로 건다.
fn sum_values(a: &Value, b: &Value) -> Option<Value> {
    match ((a["min"].as_f64(), a["max"].as_f64()), (b["min"].as_f64(), b["max"].as_f64())) {
        ((Some(x), None), (Some(y), None)) => Some(json!({"min": round2(x + y)})),
        ((None, Some(x)), (None, Some(y))) => Some(json!({"max": round2(x + y)})),
        ((None, None), (None, None)) if a == b => Some(a.clone()),
        _ => None,
    }
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// 범위를 뗀 문구에 숫자가 딱 둘이고 '~'(또는 '-')로 이어져 있으면 그 둘 ('1~34 추가' → (1, 34))
fn pair_numbers(stripped: &str) -> Option<(f64, f64)> {
    let nums = numbers(stripped);
    if nums.len() != 2 {
        return None;
    }
    let between = stripped[nums[0].1..nums[1].0].trim();
    let second = &stripped[nums[1].0..nums[1].1];
    // '1-34'는 숫자 찾기가 '-34'로 읽는다 → 사이가 비고 둘째가 '-'로 시작하면 그 '-'가 이음표
    let joined = between == "~" || between == "-" || (between.is_empty() && second.starts_with('-'));
    if !joined {
        return None;
    }
    let a: f64 = stripped[nums[0].0..nums[0].1].parse().ok()?;
    let b: f64 = second.trim_start_matches('-').parse().ok()?;
    Some((a, b))
}

/// 숫자 둘로 된 피해 옵션의 기준값: 양쪽 범위 끝(top이면 최대값, 아니면 최소값)의 평균. 1 차이가 큰 쪽·범위가 안 적힌 쪽은 현재값 —
/// '번개 피해 1~32(28-32)'처럼 한쪽만 적힌 줄을 그 범위의 최소값 28로 걸어 자기 자신도 빠졌다 (2026-12-22)
fn pair_bound(text: &str, current: Option<bool>, top: bool) -> Option<f64> {
    let (a, b) = pair_numbers(&strip_ranges(text))?;
    let ends: Vec<f64> = tier_rolls(text)
        .into_iter()
        .map(|(cur, lo, hi)| match (use_now(current, lo, hi), top) {
            (true, _) => cur,
            (_, true) => lo.max(hi),
            _ => lo,
        })
        .collect();
    let first_ranged = numbers(text).first().is_some_and(|n| text[n.1..].trim_start().starts_with('('));
    let (a, b) = match ends[..] {
        [x, y, ..] => (x, y),
        [x] if first_ranged => (x, b),
        [y] => (a, y),
        [] => (a, b),
    };
    Some(round2((a + b) / 2.0))
}

/// 옵션 한 줄 → 거래소 조건. 보통은 '같은 계층 이상'(롤 범위의 최소값)으로 건다.
/// 1 차이가 큰 롤(`exact_tier`: '+6(5-6) 주문 스킬 레벨')은 현재값으로.
/// current: None = 위 규칙대로, Some(true) = 현재값, Some(false) = 계층 최소값 (옵션 창에서 수를 눌러 고른 것).
/// 고유 아이템은 늘 Some(true) — 고유는 계층이 하나뿐이라 범위 최소값으로 걸면
/// 같은 고유가 전부 걸려 아무 의미가 없다 (사용자 요청, 2026-11-29).
#[cfg(test)]
fn mod_filter(text: &str, sid: &str, negated: bool, current: Option<bool>) -> Value {
    mod_filter_as(text, sid, negated, current, sid.contains('|'))
}

/// 'id|번호'를 나눠 보내는 선택지형인가.
/// POE2는 늘 아니다 — 거래소 사전에 선택지 목록 없이 'id|번호' 항목만 있고, 나눠 보내면 검색은 0개,
/// 브라우저는 '사용할 수 없는 옵션'으로 띄운다 ('모든 급습 스킬 레벨 +#' 2026-12-18,
/// 'Lesser Aegis Affinity 부여' 2026-12-21 사용자 확인. 통째로: 급습 78개·군단 주얼 644개).
/// POE1은 사전 문구에 값(#)이 없을 때만 ('할당 OOO', 군 주얼 인챈트 '효과 10% 증가' — 나눠서 실검색 21개).
/// 값이 있으면('투구에 장착된 스킬에 #레벨 …') 통째로 (실검색 45개)
fn is_choice_id(defs: &Defs, game: Game, section: &str, sid: &str) -> bool {
    if !sid.contains('|') || game == Game::Poe2 {
        return false;
    }
    let text = [&defs.stats, &defs.en_stats].into_iter().find_map(|t| t.get(section).and_then(|t| t.text_of.get(sid)));
    !text.is_some_and(|t| t.contains('#'))
}

/// 고유 아이템의 일반 옵션 수 (최소, 최대, 기본 체크) — 붙는 옵션 수가 다른 고유가 있어 값이 다르다
/// (창백한 군주의 요구 2줄·3줄, 2026-12-27 사용자 요청). 거래소 유사 옵션 '# 속성 부여'가 고유의 일반 옵션을 센다:
/// 고정 속성·인챈트는 빼고, 중복 줄은 따로 (2026-12-27 POE2 실검색: 창백한 군주의 요구 2·3, 마법사의 피 5 — 받은 30개 모두 일치).
/// 한 옵션이 여러 줄이면 거래소가 옵션으로 세는지 줄로 세는지 몰라 둘 다 들어가게 범위로.
/// 바알 고유 속성·분열·훼손(접두·접미 머리말)이 붙은 고유는 세는 법을 확인하지 못해 기본 체크는 끈다.
fn unique_mod_count(groups: &[Vec<String>], item: &ParsedItem) -> Option<(usize, usize, bool)> {
    if item.game != Game::Poe2 || item.rarity != "고유" || item.unidentified || !item.has_headers || groups.is_empty() {
        return None;
    }
    let sure = !item.mutated && item.fractured_mods.is_empty() && item.prefixes + item.suffixes == 0;
    let extra = item.fractured_mods.len();
    Some((groups.len() + extra, groups.iter().map(Vec::len).sum::<usize>() + extra, sure))
}

fn count_text(lo: usize, hi: usize) -> String {
    if lo == hi { format!("{lo}개") } else { format!("{lo}~{hi}개") }
}

/// 같은 옵션을 여러 줄 골랐고 거래소가 그 줄 수를 값으로 갖는 조건인가 (POE2의 값 없는 'id|번호')
fn repeat_counts(game: Game, f: &Value, lines: usize) -> bool {
    lines > 1 && game == Game::Poe2 && f["value"].is_null() && f["id"].as_str().is_some_and(|id| id.contains('|'))
}

/// 값이 크기가 아니라 번호인 스탯 — 같은 값만 같은 물건이라 최소·최대를 같게 건다.
/// 군단 주얼(영웅적인 비극·죽지 않는 증오)의 '공적 #개 추모'·'영혼 #개를 더럽힌 것을 찬미함': # 가 시드 번호
/// (2026-12-18 사용자 요청, 실검색 stat_3418580811|21 644개)
const EXACT_STATS: &[&str] = &["explicit.stat_3418580811"];

fn is_exact_stat(sid: &str) -> bool {
    EXACT_STATS.contains(&sid.split('|').next().unwrap_or(sid))
}

/// 번호 스탯이면 최소값을 최대값에도 ('공적 4521개' → 4521 이상 4521 이하)
fn exact_value(mut f: Value) -> Value {
    if let Some(v) = f["value"]["min"].as_f64() {
        f["value"]["max"] = json!(v);
    }
    f
}

/// choice: sid가 'id|선택지' 꼴의 선택지형 옵션 (is_choice_id)
fn mod_filter_as(text: &str, sid: &str, negated: bool, current: Option<bool>, choice: bool) -> Value {
    let stripped = strip_ranges(text);
    // '#~# 추가'처럼 숫자 둘로 된 피해 옵션: 거래소는 두 수의 평균으로 갖고 있다 → 평균으로 건다
    let pair = pair_numbers(&stripped);
    if current == Some(true) && !choice {
        if let Some((a, b)) = pair {
            return json!({"id": sid, "value": {"min": round2((a + b) / 2.0)}});
        }
        let nums = numbers(&stripped);
        if nums.len() == 1 {
            let v: f64 = stripped[nums[0].0..nums[0].1].parse().unwrap_or(0.0);
            return if negated {
                json!({"id": sid, "value": {"max": -v.abs()}})
            } else {
                json!({"id": sid, "value": {"min": v}})
            };
        }
        // 숫자가 여럿('1~34 추가')이면 현재값 하나로 못 정한다 → 아래 보통 규칙대로
    }
    // 선택지형 옵션: 사전에 '스탯 id|선택지 번호'로 들어 있다 (군 주얼 인챈트·특출 패시브,
    // '할당 OOO', 투구 인챈트 …). 쿼리에는 id와 선택지를 나눠 보내야 하고, 문구 속 숫자('10% 증가')는
    // 선택지의 일부라 최소값으로 걸면 안 된다.
    // 단, 'pseudo_…|번호'(부여된 젬 보조 효과·이식 젬)는 번호까지가 id다 — 나눠 보내면 '알 수 없는 스탯'
    // (2026-12-03 실검색: imbued.pseudo_built_in_support|3435483009 967개, 나누면 오류)
    if let Some((id, opt)) = sid.split_once('|').filter(|_| choice) {
        if id.split_once('.').is_some_and(|(_, stat)| stat.starts_with("pseudo_")) {
            return json!({"id": sid});
        }
        let opt = opt.parse::<i64>().map(Value::from).unwrap_or_else(|_| Value::from(opt));
        return json!({"id": id, "value": {"option": opt}});
    }
    if negated {
        // '24(25-20)% 감소' = 거래소 값 -24, 같은 계층 이상 = '최소 20% 감소' = 값이 -20 이하.
        // 범위가 큰 쪽부터 적혀 있어도(25-20) 가장 약한 쪽(작은 수)을 쓴다.
        let ranges = tier_ranges(text);
        if ranges.len() == 1 {
            // 1 차이가 큰 롤은 현재 수치로 ('2(3-1)% 감소' → 최소 2% 감소)
            if let [(cur, lo, hi)] = tier_rolls(text)[..] {
                if use_now(current, lo, hi) {
                    return json!({"id": sid, "value": {"max": -cur.abs()}});
                }
            }
            let weakest = ranges[0].0.min(ranges[0].1);
            return json!({"id": sid, "value": {"max": -weakest}});
        }
        let stripped = strip_ranges(text);
        let nums = numbers(&stripped);
        if nums.len() == 1 && ranges.is_empty() {
            let v: f64 = stripped[nums[0].0..nums[0].1].parse::<f64>().unwrap_or(0.0).abs();
            return json!({"id": sid, "value": {"max": -v}});
        }
        return json!({"id": sid});
    }
    let tiers = tier_floors(text, current);
    if let Some(v) = pair_bound(text, current, false) {
        return json!({"id": sid, "value": {"min": v}});
    }
    if tiers.len() == 1 {
        return json!({"id": sid, "value": {"min": tiers[0]}});
    }
    let nums = numbers(&stripped);
    if nums.len() == 1 && tiers.is_empty() {
        let v: f64 = stripped[nums[0].0..nums[0].1].parse().unwrap_or(0.0);
        return json!({"id": sid, "value": {"min": v}});
    }
    json!({"id": sid})
}

/// 게임 문장에 값 자리('#')가 없는 줄인가 — 그 줄의 숫자는 문구의 일부다 ('… 헌정품 무작위 변경 가능 횟수 2배'는
/// 스탯 값 1인데 최소 2로 걸려 0개, 2026-12-22. 룬 '… 마나 총 2000 소모 후 시작 / 2초에 한 번씩만 발동'도 최소 2000).
/// 거래소 문구에도 '#'이 없고, 그 스탯 번호의 문구 틀 항목에서 '#' 없는 문장에만 맞을 때 true.
/// 거래소 문구에 '#'이 있으면 건드리지 않는다 (값 변환이 있는 문장 '1초마다 …'는 조건 값과 거래소 값이 달라
/// lookup_calc가 따로 다룬다)
fn fixed_wording(t: &StatTables, sd: Option<&StatDesc>, text: &str, sid: &str) -> bool {
    let line = strip_ranges(text);
    let trade_has_value = t.text_of.get(sid).is_none_or(|x| x.contains('#'));
    let (Some(sd), Some(n), false) = (sd, stat_number(sid), trade_has_value || numbers(&line).is_empty()) else { return false };
    let mine: Vec<bool> = sd.matches(&line).into_iter().filter(|&(d, _)| sd.desc(d).6 == n).map(|(d, v)| sd.desc(d).0[v as usize].0.contains('#')).collect();
    !mine.is_empty() && mine.iter().all(|has| !has)
}

/// 거래소 번호 'explicit.stat_123|4' → 123
fn stat_number(sid: &str) -> Option<u32> {
    stat_part(sid).strip_prefix("stat_")?.split('|').next()?.parse().ok()
}

/// 숫자가 적혀 있어도 그 숫자가 값이 아닌 문장의 거래소 값 — 문구 틀의 조건에서 ('적용 가능 저주 1개 감소'는 스탯 값 -1인데
/// 줄의 1을 읽어 최소 1로 걸렸다, 2026-12-22). 거래소 문구엔 '#'이 있고 값 변환이 없는 스탯만, 후보 문장들의 값이 하나로 모일 때만
fn sentence_value(t: &StatTables, sd: Option<&StatDesc>, text: &str, sid: &str) -> Option<f64> {
    let line = strip_ranges(text);
    let trade = loose_nums(t.text_of.get(sid).filter(|x| x.contains('#'))?);
    let (sd, n) = (sd?, stat_number(sid)?);
    if numbers(&line).is_empty() {
        return None;
    }
    let mut vals = sd.matches(&line).into_iter().filter(|&(d, _)| sd.desc(d).6 == n).map(|(d, v)| {
        let desc = sd.desc(d);
        let me = &desc.0[v as usize];
        // '추가 저주 1개 적용 가능'(값 자리 없음)도 느슨하게는 거래소 문구와 같다 → '#' 있는 문장만
        let canon = desc.0.iter().find(|l| l.0.contains('#') && loose_nums(&l.0) == trade).or_else(|| desc.0.get(desc.1))?;
        canon.3?;
        me.2.filter(|_| !me.0.contains('#')).map(|x| if canon.1 { -x } else { x })
    });
    let first = vals.next()??;
    vals.all(|v| v == Some(first)).then_some(first)
}

/// 숫자가 여럿인 줄에서 거래소 값에 해당하는 수만 (계층 범위까지): '50(40-60)% 확률로 … 1개 추가 획득' → '50(40-60)',
/// '…의 6(6-8)%~10(10-12)%와 동일한 …' → '6(6-8)~10(10-12)'. 거래소 문구를, 안 맞으면(번역 차이) 게임 문장 틀을 줄에
/// 겹쳐 '#' 자리의 수를 찾는다. 숫자가 하나거나 'A~B'뿐인 줄(지금 규칙으로 되는 것)과 못 겹치는 줄은 None
/// (전에는 이런 줄을 값 없이 걸었다 — 전수 점검 143종, 2026-12-22)
fn value_slot(t: Option<&StatTables>, sd: Option<&StatDesc>, text: &str, sid: &str) -> Option<String> {
    let line = strip_ranges(text);
    // 거래소 문구의 '-#'('… 부활 타이머 -#초')는 '-'가 문구라 값은 양수 — 숫자가 하나여도 겹쳐 본다
    let minus_text = t.and_then(|t| t.text_of.get(sid)).is_some_and(|x| x.contains("-#") && !x.contains("#-#"));
    if numbers(&line).len() < 2 && !minus_text || pair_numbers(&line).is_some() {
        return None;
    }
    if let Some(s) = t.and_then(|t| t.text_of.get(sid)).and_then(|x| x.split('\n').find_map(|x| slot_in(x, text))) {
        return Some(s);
    }
    let (sd, n) = (sd?, stat_number(sid)?);
    sd.matches(&line).into_iter().filter(|&(d, _)| sd.desc(d).6 == n).find_map(|(d, v)| slot_in(&sd.desc(d).0[v as usize].0, text))
}

/// 문구 틀 하나를 줄에 겹쳐 '#' 자리의 수를 뽑는다. 빈칸·부호·방향 낱말(증가↔감소)은 달라도 되고, 틀에 적힌 수는 같아야 한다
fn slot_in(template: &str, text: &str) -> Option<String> {
    const HOLE: char = '\u{1}';
    // 글자만 남긴 꼴과 숫자 자리들 ('#'은 None)
    let shape = |s: &str| -> (String, Vec<Option<(usize, usize)>>) {
        let nums = numbers(s);
        let (mut out, mut holes, mut i) = (String::new(), Vec::new(), 0);
        while let Some(ch) = s[i..].chars().next() {
            if let Some(&n) = nums.iter().find(|n| n.0 == i) {
                out.push(HOLE);
                holes.push(Some(n));
                i = n.1;
                continue;
            }
            if ch == '#' {
                out.push(HOLE);
                holes.push(None);
            } else if !(ch.is_whitespace() || ch == '+' || ch == '-' && s[i + 1..].starts_with('#')) {
                out.push(ch);
            }
            i += ch.len_utf8();
        }
        (out.replace("감소", "증가").replace("감폭", "증폭"), holes)
    };
    let minus: Vec<bool> = {
        // 틀의 수 자리마다 바로 앞이 '-'인가
        let nums = numbers(template);
        let mut at: Vec<(usize, bool)> = nums.iter().map(|n| (n.0, false)).collect();
        at.extend(template.match_indices('#').map(|(i, _)| (i, template[..i].ends_with('-'))));
        at.sort_unstable();
        at.into_iter().map(|x| x.1).collect()
    };
    let line = strip_ranges(text);
    let ((ts, th), (ls, lh)) = (shape(template), shape(&line));
    if ts != ls || th.len() != lh.len() {
        return None;
    }
    let num = |s: &str, (a, b): (usize, usize)| s[a..b].parse::<f64>().map(f64::abs).ok();
    if th.iter().zip(&lh).any(|(t, l)| t.is_some_and(|t| l.is_none_or(|l| num(template, t) != num(&line, l)))) {
        return None;
    }
    // 줄의 수마다 뒤에 붙은 계층 범위: 범위를 뗀 줄과 원문을 나란히 읽어 원문에서의 끝을 찾는다
    let with_range = |k: usize| -> Option<String> {
        let (a, b) = lh[k]?;
        let (mut o, mut s) = (0, 0);
        while s < b {
            let (co, cs) = (text[o..].chars().next()?, line[s..].chars().next()?);
            if co == cs {
                o += co.len_utf8();
                s += cs.len_utf8();
            } else {
                o += text[o..].find(')')? + 1;
            }
        }
        let rest = &text[o..];
        let range = rest.starts_with('(').then(|| &rest[..rest.find(')').map_or(0, |e| e + 1)]).filter(|r| strip_ranges(&format!("1{r}")) == "1").unwrap_or("");
        // 틀이 '-#'이면 '-'는 문구다 ('0%-#% 중 무작위', '타이머 -#초')
        let n = &line[a..b];
        Some(format!("{}{range}", if minus[k] { n.trim_start_matches('-') } else { n }))
    };
    let slots: Vec<usize> = (0..th.len()).filter(|&k| th[k].is_none()).collect();
    match slots[..] {
        [k] => with_range(k),
        [a, b] if ["#~#", "#%~#"].iter().any(|p| template.contains(p)) => Some(format!("{}~{}", with_range(a)?, with_range(b)?)),
        _ => None,
    }
}

/// 정해진 값으로 거는 조건: 양수면 그 이상, 음수면 그 이하 ('요구사항 없음' = -100 이하)
fn fixed_filter(sid: &str, v: f64) -> Value {
    if v > 0.0 {
        json!({"id": sid, "value": {"min": v}})
    } else if v < 0.0 {
        json!({"id": sid, "value": {"max": v}})
    } else {
        json!({"id": sid})
    }
}

/// ※ 임시 땜빵 — 거래소에 타지 카테고리가 생기면 지울 것 (2026-12-13).
///
/// 거래소(카카오·국제 모두)에 '타지' 카테고리가 없고 방패·버클러 어디에도 안 들어간다 ('견목 타지' 2493개:
/// 카테고리 없음·모든 방어구 = 2493, 방패·버클러 = 0, 카카오 실검색). 그래서 item_category가 '모든 방어구'로
/// 잡는데(group_of_base), 그것만으론 옵션이 같은 투구·갑옷이 섞인다. 거래소엔 슬롯 필터도 없어서 대신:
/// - 막기 1 이상 — 막기는 방패·버클러·타지에만 있다 (방패 슬롯)
/// - 이 아이템에 방어도·회피가 둘 다 있으면 방어도·회피 1 이상도 — 게임 데이터(ArmourTypes)상 방어도+회피인
///   방패류는 타지뿐 (버클러는 회피만, 문장 방패는 방어도+에너지 보호막, 탑 방패는 방어도만·일부 회피만)
///   → 타지만 남는다. 룬숙련 덕망 있는 방어자 변형(방어 한 가지)은 막기만.
/// 옵션 창에서 방어도·회피를 고르면 그 값(더 큰 최소값)이 아래 defence_targets에서 덮어쓴다.
/// 거래소가 타지 카테고리를 만들면 category_of가 그걸 찾아 id가 'armour'가 아니게 되므로 여기는 저절로 안 탄다.
fn targe_stopgap(item: &ParsedItem, category_id: &str, filters: &mut Map<String, Value>, info: &mut QueryInfo) {
    if item.game != Game::Poe2 || category_id != "armour" {
        return;
    }
    let is_targe = crate::labels::get(item.game).item_classes.get(&item.item_class).is_some_and(|id| id == "Targe");
    if !is_targe {
        return;
    }
    set_filter(filters, "equipment_filters", "block", json!({"min": 1}));
    if item.armour.is_some_and(|v| v > 0.0) && item.evasion.is_some_and(|v| v > 0.0) {
        set_filter(filters, "equipment_filters", "ar", json!({"min": 1}));
        set_filter(filters, "equipment_filters", "ev", json!({"min": 1}));
        info.criteria.push("타지만: 막기·방어도·회피 있는 방어구 (거래소에 타지 종류가 없어 임시로)".into());
    } else {
        info.criteria.push("방패류만: 막기 있는 방어구 (거래소에 타지 종류가 없어 임시로)".into());
    }
}

/// 방어 수치 필터 묶음: POE1 armour_filters, POE2 equipment_filters
fn defence_group(game: Game) -> &'static str {
    if game == Game::Poe1 { "armour_filters" } else { "equipment_filters" }
}

fn equip_group(game: Game) -> &'static str {
    // POE1은 weapon_filters / armour_filters, POE2는 equipment_filters 하나. 엉뚱한 묶음이면 무시된다.
    if game == Game::Poe1 { "weapon_filters" } else { "equipment_filters" }
}

fn set_filter(filters: &mut Map<String, Value>, group: &str, key: &str, value: Value) {
    let g = filters.entry(group.to_string()).or_insert_with(|| json!({"filters": {}}));
    if g.get("filters").is_none() {
        g["filters"] = json!({});
    }
    g["filters"][key] = value;
}

/// 고른 옵션으로 검색 쿼리를 만든다.
pub fn build_query(defs: &Defs, item: &ParsedItem, selected: &BTreeSet<String>, status: &str, variant: Variant) -> (Value, QueryInfo) {
    let en = (!defs.en_stats.is_empty()).then_some(&defs.en_stats);
    build_query_with(defs, item, selected, status, variant, crate::statdesc::get(item.game).as_deref(), en)
}

/// 문구 틀을 정해서 (비교 시험: None = 기존 대조만)
pub fn build_query_with(
    defs: &Defs,
    item: &ParsedItem,
    selected: &BTreeSet<String>,
    status: &str,
    variant: Variant,
    sd: Option<&StatDesc>,
    en: Option<&HashMap<String, StatTables>>,
) -> (Value, QueryInfo) {
    let mut inner = Map::new();
    inner.insert("status".into(), json!({"option": status}));
    let mut filters = Map::new();
    let mut stats: Vec<Value> = Vec::new();
    let mut info = QueryInfo { title: item.search_label().to_string(), ..Default::default() };
    let sel = |k: &str| selected.contains(k);

    if item.rarity == "고유" && item.name.is_empty() {
        // 미확인 고유: 이름을 모른다 → 베이스의 고유 전부 (2026-12-21 사용자 요청)
        inner.insert("type".into(), json!(item.base_type));
        set_filter(&mut filters, "type_filters", "rarity", json!({"option": "unique"}));
        info.criteria = vec![format!("베이스: {}", item.base_type), "희귀도: 고유".into()];
    } else if item.rarity == "고유" {
        inner.insert("name".into(), json!(item.name));
        if !item.base_type.is_empty() {
            inner.insert("type".into(), json!(item.base_type));
        }
        info.criteria = vec![format!("이름: {}", item.name)];
        if !item.base_type.is_empty() {
            info.criteria.push(format!("베이스: {}", item.base_type));
        }
        // 삿된(POE1)·바알 고유(POE2) 버전은 옵션이 달라 값이 다르다 → 이 아이템 그대로만 (거래소에 그 필터가 있을 때)
        if let Some(text) = defs.misc_text("mutated") {
            set_filter(&mut filters, "misc_filters", "mutated", json!({"option": if item.mutated { "true" } else { "false" }}));
            info.criteria.push(format!("{text}: {}", if item.mutated { "예" } else { "아니요" }));
        }
    } else if item.rarity == "젬" {
        let (gem_type, disc) = resolve_gem(defs, item.search_label()).unwrap_or((item.name.clone(), None));
        inner.insert(
            "type".into(),
            match &disc {
                Some(d) => json!({"option": gem_type, "discriminator": d}),
                None => json!(gem_type),
            },
        );
        info.title = item.name.clone();
        info.criteria = vec![format!("젬: {gem_type}")];
        if disc.is_some() {
            info.criteria.push(format!("변성: {}", item.name));
        }
        if let (true, Some(l)) = (sel("gem_level"), item.gem_level) {
            set_filter(&mut filters, "misc_filters", "gem_level", json!({"min": l}));
            info.criteria.push(format!("레벨 {l} 이상"));
        }
        if let (true, Some(q)) = (sel("gem_quality"), item.gem_quality) {
            set_filter(&mut filters, "misc_filters", "quality", json!({"min": q}));
            info.criteria.push(format!("퀄리티 {q}% 이상"));
        }
        // 부여된 젬은 보조 효과가 붙어 값이 다르다 → 이 젬 그대로만 (거래소에 그 필터가 있을 때)
        if let Some(text) = defs.misc_text("gem_imbued") {
            set_filter(&mut filters, "misc_filters", "gem_imbued", json!({"option": if item.imbued { "true" } else { "false" }}));
            info.criteria.push(format!("{text}: {}", if item.imbued { "예" } else { "아니요" }));
        }
    } else if !item.merc_build.is_empty() && (sel("cat") || sel("base") || selected.is_empty()) {
        // 용병 소환장: 빌드마다 따로 색인된 type, 빌드 무관이면 그냥 '용병 소환장'
        let base = base_of(defs, item);
        match warrant_type(defs, item).filter(|_| !sel("cat")) {
            Some((t, disc, text)) => {
                inner.insert("type".into(), json!({"option": t, "discriminator": disc}));
                info.title = text.clone();
                info.criteria = vec![format!("베이스: {text}")];
            }
            None => {
                inner.insert("type".into(), json!(base));
                info.title = base.clone();
                info.criteria = vec![if sel("cat") { format!("종류: 모든 {base}") } else { format!("베이스: {base}") }];
            }
        }
    } else if sel("cat") || sel("hand") {
        let cat = item_category(defs, item);
        let chosen = cat.and_then(|c| if sel("hand") { group_category(defs, &c.0) } else { Some(c) });
        if let Some((id, text)) = chosen {
            set_filter(&mut filters, "type_filters", "category", json!({"option": id}));
            info.title = text.clone();
            info.criteria = vec![format!("종류: {text}")];
            targe_stopgap(item, &id, &mut filters, &mut info);
        }
    } else if sel("base") || selected.is_empty() {
        let base = base_of(defs, item);
        inner.insert("type".into(), json!(base));
        info.title = base.clone();
        let kind = if !item.base_type.is_empty() || matches!(item.rarity.as_str(), "마법" | "희귀" | "일반" | "") {
            "베이스"
        } else {
            "이름"
        };
        info.criteria = vec![format!("{kind}: {base}")];
        if item.rarity.is_empty() && !item.name.is_empty() && item.name != base {
            // 희귀도 없는 아이템은 등급 접두어('하위'/'상위' 사이렌의 촉수)마다 따로 색인된다.
            // type은 정의 목록에 있는 이름만 받으므로 term에 전체 이름을 넣어 그 등급만 건다.
            inner.insert("term".into(), json!(item.name));
            info.title = item.name.clone();
            info.criteria.push(format!("이름: {}", item.name));
        }
    } else {
        // 베이스를 끄면 종류에 상관없이 나머지 조건으로만
        info.title = if item.base_type.is_empty() { item.name.clone() } else { item.base_type.clone() };
        info.criteria = vec!["베이스 무관".into()];
    }

    // 흔적 아이템은 고정 속성이 달라 값이 다르다 → 장비는 흔적 여부를 이 아이템 그대로 (거래소에 그 필터가 있을 때)
    if item.vestigial || defs.is_equipment(&item.base_type) {
        if let Some(text) = defs.misc_text("vestigial") {
            set_filter(&mut filters, "misc_filters", "vestigial", json!({"option": if item.vestigial { "true" } else { "false" }}));
            info.criteria.push(format!("{text}: {}", if item.vestigial { "예" } else { "아니요" }));
        }
    }
    if let (true, Some((id, text))) = (sel("rarity"), rarity_option(item)) {
        set_filter(&mut filters, "type_filters", "rarity", json!({"option": id}));
        info.criteria.push(format!("희귀도: {text}"));
    } else if matches!(item.rarity.as_str(), "희귀" | "마법" | "일반") {
        // 베이스나 카테고리로 찾으면 같은 베이스의 고유가 섞인다 (6연결 고급 로브 → 타불라 라사)
        set_filter(&mut filters, "type_filters", "rarity", json!({"option": "nonunique"}));
        info.criteria.push("고유 제외".into());
    }
    // 미확인: 확인한 매물은 옵션이 정해져 값이 다르다 → 미확인 매물만 (옵션 창 「미확인」, 기본 체크)
    if sel("unidentified") && item.unidentified {
        set_filter(&mut filters, "misc_filters", "identified", json!({"option": "false"}));
        info.criteria.push("식별됨: 아니요".into());
    }
    if sel("not_corrupted") && !item.corrupted {
        set_filter(&mut filters, "misc_filters", "corrupted", json!({"option": "false"}));
        // 옵션 창은 「타락 제외」, 조건 목록은 다른 필터처럼 '이름: 값' (2026-12-10 사용자)
        info.criteria.push("타락: 아니요".into());
    }
    if sel("quality") && item.quality > 20 && item.gem_quality.is_none() {
        set_filter(&mut filters, "misc_filters", "quality", json!({"min": item.quality}));
        info.criteria.push(format!("퀄리티 {}% 이상", item.quality));
    }
    if let (true, Some(l)) = (sel("ilvl"), item.item_level) {
        set_filter(&mut filters, "misc_filters", "ilvl", json!({"min": l}));
        let what = if item.merc_build.is_empty() { "아이템 레벨" } else { "용병 레벨" };
        info.criteria.push(format!("{what} {l} 이상"));
    }
    for (key, label, _short, value) in dps_targets(item) {
        if sel(key) {
            set_filter(&mut filters, equip_group(item.game), key, json!({"min": round1(value)}));
            info.criteria.push(format!("{label} {} 이상", comma1(value)));
        }
    }
    for (key, label, value, q20) in defence_targets(item) {
        if sel(key) {
            set_filter(&mut filters, defence_group(item.game), key, json!({"min": value}));
            info.criteria.push(format!("{label} {} 이상{}", comma0(value), if q20 { " (20퀄 기준)" } else { "" }));
        }
    }
    for (fid, label, value, _) in map_reward_targets(defs, item) {
        if sel(&format!("mapf:{fid}")) {
            set_filter(&mut filters, "map_filters", &fid, json!({"min": value}));
            info.criteria.push(format!("{label} {} 이상", comma0(value)));
        }
    }
    if sel("links") && item.max_links > 0 {
        set_filter(&mut filters, "socket_filters", "links", json!({"min": item.max_links}));
        info.criteria.push(format!("연결된 홈 {}개 이상", item.max_links));
    }

    // 표식 (작열의 총주교 아이템 → misc 필터, 영향력 → pseudo 스탯)
    let (groups, flag_list) = split_flags(defs, item, sd);
    let loose_skill = classify_loose(defs, item, sd).skill;
    let mut flag_stats: Vec<Value> = Vec::new();
    for key in selected.iter().filter(|k| k.starts_with("flag:")) {
        let r = &key["flag:".len()..];
        let Some((kind, fid)) = r.split_once(':') else { continue };
        if kind == "misc" {
            set_filter(&mut filters, "misc_filters", fid, json!({"option": "true"}));
            // 한 번 타락한 아이템: 두 번 타락한 것(고정 속성이 달라 값이 다르다)은 빼고 (거래소에 그 필터가 있을 때)
            if fid == "corrupted" && !item.twice_corrupted {
                if let Some(text) = defs.misc_text("twice_corrupted") {
                    set_filter(&mut filters, "misc_filters", "twice_corrupted", json!({"option": "false"}));
                    info.criteria.push(format!("{text}: 아니요"));
                }
            }
        } else {
            flag_stats.push(json!({"id": fid}));
        }
        let label = flag_list.iter().find(|(f, _)| f == r).map(|(_, t)| t.clone()).unwrap_or_else(|| fid.to_string());
        info.criteria.push(format!("표식: {label}"));
    }
    if !flag_stats.is_empty() {
        stats.push(json!({"type": "and", "filters": flag_stats}));
    }

    // 아이템이 가진 개별 옵션 (고른 것만). 키 앞머리 → (스탯 구역, 아이템의 목록, 이름)
    let enchants = enchant_groups(defs, item, sd);
    let mut picked: Vec<(&str, Vec<String>, &str, &String, Option<String>)> = Vec::new(); // (구역, 줄들, 이름, 옵션 키, 이 스탯만)
    // 고른 합계 줄의 스탯: 접사 줄을 같이 골라도 그 스탯은 합계 줄 하나로만 건다 (두 번 더하지 않게)
    let sum_sel: HashSet<String> = selected.iter().filter_map(|k| k.strip_prefix("sum:")).map(|n| format!("stat_{n}")).collect();
    let dirs = dirs_of(selected);
    let bases = bases_of(selected);
    for key in selected {
        let Some((prefix, idx)) = key.split_once(':') else { continue };
        let Ok(i) = idx.parse::<usize>() else { continue };
        match prefix {
            "mod" => {
                if let Some(g) = groups.get(i) {
                    picked.push(("explicit", g.clone(), "옵션", key, None));
                }
            }
            // 한 '{ 고정 속성 부여 }' 블록은 줄바꿈으로 이어져 온다 → 줄로 나눠 대조
            "emod" => {
                if let Some(l) = enchants.get(i) {
                    picked.push(("enchant", l.split('\n').map(str::to_string).collect(), "인챈트", key, None));
                }
            }
            "imod" => {
                if let Some(l) = item.implicit_mods.get(i) {
                    picked.push(("implicit", l.split('\n').map(str::to_string).collect(), "고정 속성", key, None));
                }
            }
            "fmod" => {
                if let Some(l) = item.fractured_mods.get(i) {
                    picked.push(("fractured", l.split('\n').map(str::to_string).collect(), "분열 속성", key, None));
                }
            }
            "tmod" => {
                // 묶음의 첫 줄 번호만 (여러 줄 룬의 둘째 줄 이하는 첫 줄 묶음에 들어 있다)
                if let Some(&(_, n)) = tagged_groups(defs, item, sd).iter().find(|g| g.0 == i) {
                    let tag = item.tagged_mods[i].0.as_str();
                    picked.push((tag, item.tagged_mods[i..i + n].iter().map(|t| t.1.clone()).collect(), tag_kind(tag).1, key, None));
                }
            }
            // 합계 줄: 모든 접사에서 이 스탯 줄만
            "sum" => {
                for g in &groups {
                    picked.push(("explicit", g.clone(), "옵션", key, Some(format!("stat_{i}"))));
                }
            }
            "skill" => {
                if let Some(l) = loose_skill.get(i) {
                    picked.push(("skill", vec![l.clone()], "옵션", key, None));
                }
            }
            _ => {}
        }
    }
    if !picked.is_empty() {
        // 같은 스탯이 여러 접사에 나뉘어 있으면(접두어와 접미어 둘 다 '최대 생명력') 거래소는 아이템의
        // 그 스탯을 합친 값 하나로 갖고 있다 — 조건을 따로 걸면 큰 쪽 하나만 건 것과 같다.
        // 그래서 같은 스탯 id끼리 하나로 합친다: 최소(min)끼리 더하고, 부호 뒤집힌 것(max)끼리 더한다.
        let mut merged: Vec<(Value, &str, Vec<String>)> = Vec::new(); // (조건, 이름, 문구들)
        // 같은 게임 문장의 스탯이 여럿이라 하나로 못 고른 것: (조건들, 대표 조건, 이름, 문구들) → '이 중 하나라도'
        let mut any_of: Vec<(Vec<Value>, Value, &str, Vec<String>)> = Vec::new();
        for (section, group, label, key, only) in &picked {
            let dir = dirs.get(key.as_str()).copied();
            // 기준값: 고유는 늘 현재값, 그 밖엔 옵션 창에서 고른 것 (없으면 mod_filter의 규칙)
            let current = if item.rarity == "고유" { Some(true) } else { bases.get(key.as_str()).copied() };
            let (mut matched, missed) = match_mods(defs, section, group, &item.prop_labels, variant, sd, en);
            drop_map_alts(defs, item, section, sd, &mut matched);
            if only.is_none() {
                info.unmatched.extend(missed.iter().map(|l| format!("{label}: {}", strip_ranges(l))));
            }
            info.used_local |= matched.iter().any(|m| m.2);
            for (sid, text, _, negated, value, alts) in matched {
                if !defs.stats.get(*section).is_some_and(|t| t.text_of.contains_key(&sid)) {
                    info.intl_only.push(strip_ranges(&text));
                }
                // 숫자 없는 줄('항상 점화 유발')은 문구 틀이 정한 값으로 (그 외는 줄의 숫자로)
                let filter_of = |sid: &str, negated: bool, value: Option<f64>| {
                    let choice = is_choice_id(defs, item.game, section, sid);
                    // 숫자가 여럿인 줄은 거래소 문구의 '#' 자리에 온 수만
                    let slot = value_slot(defs.stats.get(*section), sd, &text, sid).unwrap_or_else(|| text.clone());
                    let f = match value {
                        Some(v) if !choice => fixed_filter(sid, v),
                        _ => mod_filter_as(&slot, sid, negated, current, choice),
                    };
                    let mut f = if is_exact_stat(sid) { exact_value(f) } else { f };
                    // 사용자가 고른 방향 (옵션 창의 ↑↓–)
                    if let Some(d) = dir {
                        apply_dir(&mut f, &slot, d, current);
                    }
                    f
                };
                // 합계 줄은 그 스탯만, 접사 줄은 고른 합계 줄의 스탯을 뺀다
                let covered = alts.is_empty() && *section == "explicit" && sum_sel.contains(stat_part(&sid));
                if only.as_ref().map_or(covered, |o| stat_part(&sid) != o || !alts.is_empty()) {
                    continue;
                }
                let f = filter_of(&sid, negated, value);
                if !alts.is_empty() {
                    let fs: Vec<Value> =
                        std::iter::once(f.clone()).chain(alts.iter().map(|a| filter_of(&a.0, a.1, a.2))).collect();
                    // 후보가 똑같은 줄끼리는 같은 스탯이다 (지팡이의 '주문 피해 #% 증폭' 두 줄은 둘 다 지팡이용 스탯 —
                    // 후보 셋은 마법봉·지팡이·집중구용, 2026-12-13) → 거래소는 합친 값 하나로 가지므로 후보마다 값을 더해 한 줄로
                    let ids = |v: &[Value]| {
                        let mut x: Vec<String> = v.iter().map(|f| f["id"].to_string()).collect();
                        x.sort();
                        x
                    };
                    let summed = any_of.iter().position(|a| ids(&a.0) == ids(&fs)).and_then(|at| {
                        let a = &any_of[at];
                        let add = |old: &Value| -> Option<Value> {
                            let new = fs.iter().find(|n| n["id"] == old["id"])?;
                            let v = sum_values(&old["value"], &new["value"])?;
                            let mut out = old.clone();
                            if v.is_null() {
                                out.as_object_mut()?.remove("value");
                            } else {
                                out["value"] = v;
                            }
                            Some(out)
                        };
                        let filters = a.0.iter().map(add).collect::<Option<Vec<Value>>>()?;
                        Some((at, filters, add(&a.1)?))
                    });
                    match summed {
                        Some((at, filters, rep)) => {
                            any_of[at].0 = filters;
                            any_of[at].1 = rep;
                            any_of[at].3.push(strip_ranges(&text));
                        }
                        None => any_of.push((fs, f, label, vec![strip_ranges(&text)])),
                    }
                    continue;
                }
                let text = strip_ranges(&text);
                if let Some(m) = merged.iter_mut().find(|m| m.0["id"] == f["id"]) {
                    if let Some(v) = sum_values(&m.0["value"], &f["value"]) {
                        if !v.is_null() {
                            m.0["value"] = v;
                        }
                        m.2.push(text);
                        continue;
                    }
                }
                merged.push((f, label, vec![text]));
            }
        }
        let extra_of = |f: &Value, texts: &[String]| -> String {
            let sum = if texts.len() > 1 { "합계 " } else { "" };
            match (f["value"]["min"].as_f64(), f["value"]["max"].as_f64()) {
                // 번호 스탯 (군단 주얼 시드): 같은 번호만
                (Some(a), Some(b)) if a == b => format!(" ({sum}{}만)", short_g(a)),
                (Some(m), _) => format!(" ({sum}{} 이상)", short_g(m)),
                // 부호 뒤집힌 옵션: 아이템에 적힌 낱말 그대로 ('최소 20% 감소' / '최소 10% 증폭')
                (None, Some(m)) => format!(" ({sum}최소 {} {})", short_g(-m), direction_word(&texts[0])),
                _ => String::new(),
            }
        };
        let mut out: Vec<Value> = Vec::new();
        for (mut f, label, texts) in merged {
            // 값 없는 'id|번호' 옵션이 여러 줄(마법사의 피 '루비의 유산' 두 줄): 거래소 값이 그 줄 수다 → 고른 줄 수 이상
            // (2026-12-24 실검색: 유산 14종 중 하나라도 2 이상 → 2167개, 받은 10개 모두 같은 유산이 두 줄 이상)
            if repeat_counts(item.game, &f, texts.len()) {
                f["value"] = json!({"min": texts.len()});
                info.criteria.push(format!("{label}: {} ({}개 이상)", texts[0], texts.len()));
            } else {
                info.criteria.push(format!("{label}: {}{}", texts.join(" + "), extra_of(&f, &texts)));
            }
            out.push(f);
        }
        if !out.is_empty() {
            stats.push(json!({"type": "and", "filters": out}));
        }
        // '이 중 하나라도'인 줄들은 거래소 count 묶음 하나에 모두 넣고 최소 개수를 줄 수로 건다. 로그인 없이는 묶음을
        // 여러 개 받지 않는다 (2026-12-01 실검색: 일반 묶음 + count 3개까지, count 4개면 '쿼리가 너무 복잡합니다' —
        // 조건 수가 아니라 묶음 수 제한, 조건 18개짜리 한 묶음은 된다). 한 줄의 후보들은 같은 문장을 내는 서로 다른
        // 스탯이라 한 아이템에 함께 붙지 않는다 → '최소 줄 수개'가 '줄마다 하나씩'과 같다.
        if !any_of.is_empty() {
            let mut all: Vec<Value> = Vec::new();
            for (filters, f, label, texts) in &any_of {
                let extra = extra_of(f, texts);
                info.criteria.push(format!("{label}: {}{extra} — 같은 문장의 스탯 {}개 중 하나", texts.join(" + "), filters.len()));
                all.extend(filters.iter().cloned());
            }
            stats.push(json!({"type": "count", "value": {"min": any_of.len()}, "filters": all}));
        }
    }

    // 유사 옵션 (합계): ↑ 합계 이상 / ↓ 이하 / – 있기만 하면. 로그인 없이는 묶음 수가 제한돼 일반 묶음에 함께 넣는다
    let mut pseudo_keys: Vec<(usize, &String)> =
        selected.iter().filter_map(|k| Some((k.strip_prefix("pseudo:")?.parse().ok()?, k))).filter(|(i, _)| *i < crate::pseudo::RULES.len()).collect();
    pseudo_keys.sort_unstable(); // 규칙표 차례로 ('pseudo:10'이 'pseudo:2' 앞에 오지 않게)
    if !pseudo_keys.is_empty() {
        let totals = pseudo_totals(defs, item);
        let mut fs = Vec::new();
        let mut weights = Vec::new();
        for (i, key) in pseudo_keys {
            let Some(&(_, t)) = totals.iter().find(|x| x.0 == i) else { continue };
            let rule = &crate::pseudo::RULES[i];
            let (value, extra) = match dirs.get(key.as_str()).copied().unwrap_or(Dir::Up) {
                Dir::Up => (json!({"min": t}), format!(" ({} 이상)", short_g(t))),
                Dir::Down => (json!({"max": t}), format!(" ({} 이하)", short_g(t))),
                Dir::Any => (Value::Null, String::new()),
            };
            info.criteria.push(format!("유사 옵션: {}{extra}", rule.label(t)));
            if rule.weighted {
                // 가중 합계 묶음: 스탯마다 배수. 명시 옵션에 더해 이 아이템에 분열 옵션이 있으면 분열 쪽 번호도
                let mut sections = vec!["explicit"];
                if !item.fractured_mods.is_empty() {
                    sections.push("fractured");
                }
                let filters: Vec<Value> = rule
                    .parts
                    .iter()
                    .flat_map(|(stat, w)| sections.iter().map(move |sec| json!({"id": format!("{sec}.{stat}"), "value": {"weight": w}})))
                    .collect();
                let mut g = json!({"type": "weight", "filters": filters});
                if !value.is_null() {
                    g["value"] = value;
                }
                weights.push(g);
                continue;
            }
            fs.push(if value.is_null() { json!({"id": rule.id}) } else { json!({"id": rule.id, "value": value}) });
        }
        match stats.iter_mut().find(|g| g["type"] == "and") {
            Some(g) => g["filters"].as_array_mut().unwrap().extend(fs),
            None if !fs.is_empty() => stats.push(json!({"type": "and", "filters": fs})),
            None => {}
        }
        stats.extend(weights);
    }

    // 빈 접두어·접미어 자리 (마법 아이템 옵션 칸): 거래소 유사 옵션 '# 빈 접두어 속성 부여' 1 이상 — 일반 묶음에 함께
    let mut counts: Vec<Value> = [("empty_prefix", "pseudo.pseudo_number_of_empty_prefix_mods", "빈 접두어 1개"), ("empty_suffix", "pseudo.pseudo_number_of_empty_suffix_mods", "빈 접미어 1개")]
        .into_iter()
        .filter(|(key, ..)| sel(key))
        .map(|(_, id, text)| {
            info.criteria.push(format!("유사 옵션: {text}"));
            json!({"id": id, "value": {"min": 1}})
        })
        .collect();
    // 고유의 옵션 수: 같은 수만
    if let (true, Some((lo, hi, _))) = (sel("mod_count"), unique_mod_count(&groups, item)) {
        info.criteria.push(format!("속성 부여: {}", count_text(lo, hi)));
        counts.push(json!({"id": "pseudo.pseudo_number_of_affix_mods", "value": {"min": lo, "max": hi}}));
    }
    if !counts.is_empty() {
        match stats.iter_mut().find(|g| g["type"] == "and") {
            Some(g) => g["filters"].as_array_mut().unwrap().extend(counts),
            None => stats.push(json!({"type": "and", "filters": counts})),
        }
    }

    // 용병 스킬·보조 (값 없이 있기만 하면). 스킬 구획 하나 = 거래소 '용병 그룹'({"type":"mercenary"})
    // 하나 — 그룹 안의 스탯은 같은 스킬에 함께 있어야 한다 (칼날 덫+다중 덫: and 532개 → 그룹 191개).
    // 같은 문구가 두 id면('재의 전령') 앞의 것.
    let mut merc_idx: Vec<usize> =
        selected.iter().filter_map(|k| k.strip_prefix("merc:")).filter_map(|i| i.parse().ok()).collect();
    merc_idx.sort_unstable();
    let mut merc_groups: Vec<(usize, Vec<Value>, Vec<String>)> = Vec::new();
    for i in merc_idx {
        let Some((group, line)) = item.merc_mods.get(i) else { continue };
        let text = merc_stat_text(line);
        let Some(id) = defs.merc.get(&text).and_then(|ids| ids.first()) else {
            info.unmatched.push(format!("용병 스킬: {line}"));
            continue;
        };
        if merc_groups.last().is_none_or(|g| g.0 != *group) {
            merc_groups.push((*group, Vec::new(), Vec::new()));
        }
        let g = merc_groups.last_mut().unwrap();
        let f = json!({"id": id});
        if !g.1.contains(&f) {
            g.1.push(f);
            g.2.push(text);
        }
    }
    // 보조 젬을 고른 스킬만 용병 그룹으로. 스킬만 고른 것은 있기만 하면 되니 '및'(and) 묶음 하나에 모은다 —
    // 용병 그룹은 비싸다 (로그인 없이 1개, 로그인해도 5개까지).
    let mut skill_only: Vec<Value> = Vec::new();
    let mut pos = 0;
    for (_, filters, texts) in merc_groups {
        let has_support = texts.iter().any(|t| t.ends_with("등급)"));
        if has_support {
            info.criteria.push(format!("용병 그룹: {}", texts.join(" + ")));
            stats.insert(pos, json!({"type": "mercenary", "filters": filters}));
            pos += 1;
        } else {
            info.criteria.push(format!("용병 스킬: {}", texts.join(" + ")));
            for f in filters {
                if !skill_only.contains(&f) {
                    skill_only.push(f);
                }
            }
        }
    }
    if !skill_only.is_empty() {
        stats.insert(pos, json!({"type": "and", "filters": skill_only}));
    }

    if !filters.is_empty() {
        inner.insert("filters".into(), Value::Object(filters));
    }
    if !stats.is_empty() {
        inner.insert("stats".into(), json!(stats));
    }
    if matches!(item.rarity.as_str(), "희귀" | "일반") && stats.is_empty() && info.note.is_empty() {
        info.note = "옵션 미반영 — 베이스 기준 시세".into();
    }
    (json!({"query": Value::Object(inner), "sort": {"price": "asc"}}), info)
}

// ---------------- 검색·조회 ----------------

/// 매물 하나
#[derive(Debug, Clone)]
pub struct Listing {
    pub amount: f64,
    pub currency: String,
    pub indexed: String, // ISO 시각
    pub type_line: String,
    /// 기준 화폐(POE1 카오스 / POE2 엑잘)로 환산한 값 (다시 정렬할 때 채운다)
    pub pivot_amount: Option<f64>,
    pub pivot_ko: &'static str,
    /// 기준 화폐 id ('chaos' / 'exalted') — 환산 값 옆 그림
    pub pivot_cur: &'static str,
    /// 가격 화폐의 정식 이름 ('카오스 오브') — 거래소 정의에서. 모르면 짧은 이름
    pub currency_name: String,
    /// 마우스를 올리면 보여 줄 아이템 정보 (받아 온 아이템에 보여 줄 게 없으면 None)
    pub detail: Option<std::sync::Arc<ListingDetail>>,
}

/// 매물 정보 창의 줄 종류 (색·글꼴은 오버레이가 정한다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    /// 이름 (희귀·고유면 이름, 아니면 베이스)
    Name,
    /// 희귀·고유의 베이스 이름
    Base,
    Prop,
    Req,
    /// 구역 나눔
    Sep,
    Enchant,
    Rune,
    /// 룬의 '결속됨: …' 줄 (조건부 효과)
    RuneBound,
    Implicit,
    Fractured,
    Explicit,
    Crafted,
    Desecrated,
    /// 타락·미확인·복제
    Flag,
}

/// 매물 하나의 아이템 정보 — 거래소가 매물과 함께 주는 아이템 JSON에서 (따로 요청하지 않는다)
#[derive(Debug, Default)]
pub struct ListingDetail {
    /// 희귀도 ('고유' · '희귀' · '마법' · '일반')
    pub rarity: &'static str,
    pub lines: Vec<(DetailKind, String)>,
}

/// 거래소 글의 표시 '[Evasion|회피]' → '회피', '[Physical]' → 'Physical', POE1 이름 앞 '<<set:MS>>' → 없앰
pub fn strip_markup(s: &str) -> String {
    let mut s = s.to_string();
    while let (Some(a), Some(b)) = (s.find("<<"), s.find(">>")) {
        if b < a {
            break;
        }
        s.replace_range(a..b + 2, "");
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let inner = &after[..close];
        out.push_str(inner.rsplit('|').next().unwrap_or(inner));
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// 속성 한 줄: displayMode 0 '이름: 값', 1 '값 이름', 3 '이름의 {0}에 값' (2는 경험치 막대 → 뺀다)
fn prop_text(p: &Value, req: bool) -> Option<String> {
    let name = strip_markup(p["name"].as_str()?);
    let vals: Vec<String> = p["values"].as_array().into_iter().flatten().filter_map(|v| v[0].as_str().map(strip_markup)).collect();
    Some(match p["displayMode"].as_u64().unwrap_or(0) {
        2 => return None,
        3 => vals.iter().enumerate().fold(name, |t, (i, v)| t.replace(&format!("{{{i}}}"), v)),
        1 => format!("{} {name}", vals.join(", ")),
        _ if vals.is_empty() => name,
        _ if req => format!("{name} {}", vals.join(", ")), // 요구 사항은 '레벨 45'
        _ => format!("{name}: {}", vals.join(", ")),
    })
}

/// 거래소 아이템 JSON → 정보 줄. 인게임 툴팁 순서: 이름 / 속성 / 요구 사항·홈·아이템 레벨 / 인챈트 / 룬 / 고정 / 옵션 / 타락
pub fn listing_detail(item: &Value) -> Option<ListingDetail> {
    let rarity = match item["rarity"].as_str().unwrap_or("") {
        "Unique" => "고유",
        "Rare" => "희귀",
        "Magic" => "마법",
        "" => match item["frameType"].as_u64() {
            Some(3) => "고유",
            Some(2) => "희귀",
            Some(1) => "마법",
            _ => "일반",
        },
        _ => "일반",
    };
    let mut sections: Vec<Vec<(DetailKind, String)>> = Vec::new();
    let mut head = Vec::new();
    let name = strip_markup(item["name"].as_str().unwrap_or(""));
    let type_line = strip_markup(item["typeLine"].as_str().unwrap_or(""));
    if !name.is_empty() {
        head.push((DetailKind::Name, name));
        if !type_line.is_empty() {
            head.push((DetailKind::Base, type_line));
        }
    } else if !type_line.is_empty() {
        head.push((DetailKind::Name, type_line));
    }
    sections.push(head);
    sections.push(item["properties"].as_array().into_iter().flatten().filter_map(|p| prop_text(p, false)).map(|t| (DetailKind::Prop, t)).collect());
    let mut info = Vec::new();
    let reqs: Vec<String> = item["requirements"].as_array().into_iter().flatten().filter_map(|p| prop_text(p, true)).collect();
    if !reqs.is_empty() {
        info.push((DetailKind::Req, format!("요구 사항: {}", reqs.join(", "))));
    }
    if let Some(s) = sockets_text(item) {
        info.push((DetailKind::Req, s));
    }
    if let Some(l) = item["ilvl"].as_u64().filter(|l| *l > 0) {
        info.push((DetailKind::Req, format!("아이템 레벨: {l}")));
    }
    sections.push(info);
    let mods = |key: &str| -> Vec<String> {
        item[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m.as_str().or_else(|| m["description"].as_str()))
            .flat_map(|t| t.lines().map(strip_markup).collect::<Vec<_>>())
            .collect()
    };
    sections.push(mods("enchantMods").into_iter().map(|t| (DetailKind::Enchant, t)).collect());
    sections.push(
        mods("runeMods")
            .into_iter()
            .map(|t| (if t.contains("결속됨:") { DetailKind::RuneBound } else { DetailKind::Rune }, t))
            .collect(),
    );
    let mut implicit: Vec<(DetailKind, String)> =
        item["grantedSkills"].as_array().into_iter().flatten().filter_map(|p| prop_text(p, false)).map(|t| (DetailKind::Implicit, t)).collect();
    implicit.extend(mods("implicitMods").into_iter().map(|t| (DetailKind::Implicit, t)));
    sections.push(implicit);
    let mut explicit = Vec::new();
    for (key, kind) in [
        ("fracturedMods", DetailKind::Fractured),
        ("explicitMods", DetailKind::Explicit),
        ("desecratedMods", DetailKind::Desecrated),
        ("craftedMods", DetailKind::Crafted),
    ] {
        explicit.extend(mods(key).into_iter().map(|t| (kind, t)));
    }
    sections.push(explicit);
    let mut flags = Vec::new();
    if item["identified"].as_bool() == Some(false) {
        flags.push((DetailKind::Flag, "미확인".to_string()));
    }
    if item["duplicated"].as_bool() == Some(true) {
        flags.push((DetailKind::Flag, "복제".to_string()));
    }
    if item["corrupted"].as_bool() == Some(true) {
        flags.push((DetailKind::Flag, "타락".to_string()));
    }
    sections.push(flags);
    let mut lines = Vec::new();
    for s in sections.into_iter().filter(|s| !s.is_empty()) {
        if !lines.is_empty() {
            lines.push((DetailKind::Sep, String::new()));
        }
        lines.extend(s);
    }
    (!lines.is_empty()).then_some(ListingDetail { rarity, lines })
}

/// 홈: POE1은 색 글자와 연결('홈: R-G-B B'), POE2는 개수와 박힌 룬('홈 2개: 정신 룬, 빙하 룬')
fn sockets_text(item: &Value) -> Option<String> {
    let sockets = item["sockets"].as_array().filter(|s| !s.is_empty())?;
    if sockets.iter().any(|s| s["sColour"].is_string()) {
        let mut groups: Vec<(u64, Vec<&str>)> = Vec::new();
        for s in sockets {
            let g = s["group"].as_u64().unwrap_or(0);
            let c = s["sColour"].as_str().unwrap_or("?");
            match groups.last_mut() {
                Some((last, v)) if *last == g => v.push(c),
                _ => groups.push((g, vec![c])),
            }
        }
        return Some(format!("홈: {}", groups.iter().map(|(_, v)| v.join("-")).collect::<Vec<_>>().join(" ")));
    }
    let socketed: Vec<String> =
        item["socketedItems"].as_array().into_iter().flatten().filter_map(|s| s["typeLine"].as_str()).map(strip_markup).collect();
    let empty = sockets.len().saturating_sub(socketed.len());
    let mut parts = socketed;
    if empty > 0 {
        parts.push(format!("빈 홈 {empty}"));
    }
    Some(format!("홈 {}개: {}", sockets.len(), parts.join(", ")))
}

fn currency_ko(c: &str) -> &str {
    match c {
        "chaos" => "카오스",
        "divine" => "신성",
        "exalted" | "exalt" => "엑잘",
        "alch" => "연금",
        "vaal" => "바알",
        "regal" => "리갈",
        "annul" => "무효",
        "chance" => "기회",
        "fusing" => "융합",
        "jewellers" | "jeweller" => "보석세공",
        "chrome" => "채색",
        "mirror" => "미러",
        "regret" => "후회",
        "scour" => "정화",
        "blessed" => "축복",
        "gcp" => "젬 세공",
        "alt" => "변환",
        "aug" => "증강",
        "transmute" => "변화",
        other => other,
    }
}

/// 환산 가격을 짧게. 크면 정수, 작으면 소수 두 자리까지
fn short_num(v: f64) -> String {
    if v >= 100.0 {
        return comma0(v);
    }
    let s = if v >= 10.0 { format!("{v:.1}") } else { format!("{v:.2}") };
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn comma0(v: f64) -> String {
    let digits = format!("{}", v.round().abs() as u64);
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if v < 0.0 { format!("-{out}") } else { out }
}

/// `f"{v:,.1f}"`
pub fn comma1(v: f64) -> String {
    let s = format!("{:.1}", v.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, "0"));
    let int = comma0(int.parse::<f64>().unwrap_or(0.0));
    format!("{}{int}.{frac}", if v < 0.0 { "-" } else { "" })
}

/// `f"{v:g}"` — 정수면 소수점 없이
/// 옵션 값 조건의 방향 — 아이템에 적힌 줄 기준 (거래소 값의 최소/최대가 아니다)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// 이 값 이상 ('30% 감소' 줄이면 30% 이상 감소)
    Up,
    /// 이 값 이하
    Down,
    /// 값 조건 없음 (옵션이 붙어 있기만 하면)
    Any,
}

impl Dir {
    pub fn next(self) -> Dir {
        match self {
            Dir::Up => Dir::Down,
            Dir::Down => Dir::Any,
            Dir::Any => Dir::Up,
        }
    }
    #[allow(dead_code)] // 화면은 선으로 그린다 (시험 출력·로그용)
    pub fn arrow(self) -> &'static str {
        match self {
            Dir::Up => "↑",
            Dir::Down => "↓",
            Dir::Any => "–",
        }
    }
    fn code(self) -> &'static str {
        match self {
            Dir::Up => "up",
            Dir::Down => "down",
            Dir::Any => "any",
        }
    }
    fn parse(s: &str) -> Option<Dir> {
        match s {
            "up" => Some(Dir::Up),
            "down" => Some(Dir::Down),
            "any" => Some(Dir::Any),
            _ => None,
        }
    }
}

/// 고른 옵션 키와 함께 넘기는 방향: 'dir:{옵션 키}={up|down|any}'
pub fn dir_key(key: &str, d: Dir) -> String {
    format!("dir:{key}={}", d.code())
}

/// 고른 옵션 키와 함께 넘기는 기준값: 'base:{옵션 키}={now|tier}' — 현재 수치 / 같은 계층 최소값
pub fn base_key(key: &str, now: bool) -> String {
    format!("base:{key}={}", if now { "now" } else { "tier" })
}

fn bases_of(selected: &BTreeSet<String>) -> HashMap<String, bool> {
    selected
        .iter()
        .filter_map(|k| k.strip_prefix("base:"))
        .filter_map(|r| r.rsplit_once('='))
        .filter_map(|(k, b)| match b {
            "now" => Some((k.to_string(), true)),
            "tier" => Some((k.to_string(), false)),
            _ => None,
        })
        .collect()
}

fn dirs_of(selected: &BTreeSet<String>) -> HashMap<String, Dir> {
    selected
        .iter()
        .filter_map(|k| k.strip_prefix("dir:"))
        .filter_map(|r| r.rsplit_once('='))
        .filter_map(|(k, d)| Some((k.to_string(), Dir::parse(d)?)))
        .collect()
}

/// 줄에 적힌 수(부호 포함)와 거래소 값의 관계: 같은 부호면 1, 반대면 -1 ('30% 감소' 줄 = 거래소 값 -30)
fn line_sign(line: &str, trade: f64) -> f64 {
    let s = strip_ranges(line);
    let d = numbers(&s).first().and_then(|&(a, b)| s[a..b].parse::<f64>().ok()).unwrap_or(trade);
    if d != 0.0 && trade != 0.0 && (d < 0.0) != (trade < 0.0) { -1.0 } else { 1.0 }
}

/// 조건 하나 → (거래소 기준값, 줄 기준 방향). 값 조건이 없으면 None
fn filter_dir(f: &Value, line: &str) -> Option<(f64, Dir)> {
    let (t, trade_up) = match (f["value"]["min"].as_f64(), f["value"]["max"].as_f64()) {
        (Some(m), _) => (m, true),
        (None, Some(m)) => (m, false),
        _ => return None,
    };
    let up = trade_up == (line_sign(line, t) > 0.0);
    Some((t, if up { Dir::Up } else { Dir::Down }))
}

/// 줄에 적힌 등급 범위 (부호 그대로): '스킬의 총 마나 소모 -9(-10--8)' → (-10, -8). 숫자 둘짜리 줄은 None
fn display_range(line: &str) -> Option<(f64, f64)> {
    let open = line.find('(')?;
    let inner = &line[open + 1..open + line[open..].find(')')?];
    let num = |s: &str| -> Option<(f64, usize)> {
        let b = s.as_bytes();
        let mut i = usize::from(b.first() == Some(&b'-'));
        let start = i;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
            i += 1;
        }
        (i > start).then(|| s[..i].parse().ok().map(|v| (v, i))).flatten()
    };
    let (a, i) = num(inner)?;
    let rest = inner[i..].strip_prefix('-')?;
    let (b, j) = num(rest)?;
    (j == rest.len()).then_some((a, b))
}

/// 사용자가 고른 방향으로 조건을 바꾼다. 방향이 기존 조건과 같으면 그대로.
/// 반대로 바뀌면 기준값도 같은 등급 범위의 반대쪽 끝으로 ('-9(-10--8)'은 기존 '최소 -10' → '최대 -8' —
/// 그대로 '최대 -10'이면 이 아이템 자신도 빠진다). 기준값이 지금 값이면(고유 아이템, 수를 눌러 고른 것) 그대로 둔다.
/// current: `mod_filter`에 준 것과 같은 기준값 — 범위가 하나인 줄은 이것으로 정한다. 값만 보고 정하면
/// 롤이 계층 최소값과 같은 줄('+46(46-48)')은 계층 기준이어도 지금 값으로 보여 ↓가 48로 안 옮겨 간다
fn apply_dir(f: &mut Value, line: &str, d: Dir, current: Option<bool>) {
    let Some((t, now)) = filter_dir(f, line) else { return };
    match d {
        Dir::Any => {
            if let Some(o) = f.as_object_mut() {
                o.remove("value");
            }
        }
        Dir::Up | Dir::Down => {
            let sign = line_sign(line, t);
            let trade_up = (d == Dir::Up) == (sign > 0.0);
            let mut t2 = t;
            if let (true, Some(v)) = (d != now, pair_bound(line, current, !trade_up)) {
                t2 = v; // 피해 'A~B'는 양쪽 범위 반대쪽 끝의 평균
            } else if d != now {
                let cur = numbers(&strip_ranges(line)).first().and_then(|&(a, b)| strip_ranges(line)[a..b].parse::<f64>().ok());
                let at_current = match tier_rolls(line).as_slice() {
                    [(_, lo, hi)] => use_now(current, *lo, *hi),
                    _ => cur.is_some_and(|c| (c * sign - t).abs() < 1e-9),
                };
                if let (false, Some((a, b))) = (at_current, display_range(line)) {
                    let (x, y) = (a * sign, b * sign);
                    t2 = if trade_up { x.min(y) } else { x.max(y) };
                }
            }
            f["value"] = if trade_up { json!({"min": t2}) } else { json!({"max": t2}) };
        }
    }
}

/// 옵션 창의 조건 칸 하나
#[derive(Clone, Debug)]
pub struct Cond {
    /// 방향별로 보여 줄 수 (↑, ↓) — 그 방향으로 검색할 때 실제로 거는 거래소 기준값을 줄에 적힌 부호로 바꾼 것.
    /// 방향이 바뀌면 기준값이 등급 범위의 반대쪽 끝으로 옮겨 가므로 둘이 다를 수 있다
    pub nums: (String, String),
    /// 기본 방향 (줄 기준): 사용자가 바꾼 것 → 기본값 표(optdirs) → 기존 규칙
    pub dir: Dir,
    /// 기억 키와 줄 부호 (줄의 수 × 부호 = 거래소 값) — 화살표를 바꾸면 거래소 값 기준으로 바꿔 적는다
    pub mem: (String, f64),
    /// 기준값을 현재 수치로 했을 때 보여 줄 수 (↑, ↓). `nums`는 같은 계층 최소값 기준
    pub nums_now: (String, String),
    /// 기본 기준값이 현재 수치인가: 사용자가 바꾼 것 → 규칙(`exact_tier`, 고유는 늘 현재)
    pub now: bool,
    /// 방향(↑, ↓)마다 수를 눌러 기준값을 바꿀 수 있는가 — 그 방향에서 두 기준의 수가 같으면 바꿔도 그대로라 못 바꾼다.
    /// '+46(46-48)'은 ↑에선 둘 다 46이라 못 누르고, ↓에선 48 / 46이라 누를 수 있다
    pub toggle: (bool, bool),
}

/// 줄 기준 방향 ↔ 거래소 값 기준 (sign: 줄의 수와 거래소 값의 부호 관계)
pub fn to_trade(d: Dir, sign: f64) -> crate::optdirs::TradeDir {
    use crate::optdirs::TradeDir;
    match d {
        Dir::Any => TradeDir::Any,
        Dir::Up if sign > 0.0 => TradeDir::Min,
        Dir::Up => TradeDir::Max,
        Dir::Down if sign > 0.0 => TradeDir::Max,
        Dir::Down => TradeDir::Min,
    }
}

fn from_trade(t: crate::optdirs::TradeDir, sign: f64) -> Dir {
    use crate::optdirs::TradeDir;
    match t {
        TradeDir::Any => Dir::Any,
        TradeDir::Min if sign > 0.0 => Dir::Up,
        TradeDir::Min => Dir::Down,
        TradeDir::Max if sign > 0.0 => Dir::Down,
        TradeDir::Max => Dir::Up,
    }
}

/// 옵션 창의 조건 칸: 옵션 키 → 조건 칸. 값 조건이 하나로 정해지는 옵션만
/// (여러 스탯짜리 옵션·값 조건이 없는 옵션은 조건 칸이 없다 — 바꿔도 걸 값이 없다).
pub fn mod_conditions(defs: &Defs, item: &ParsedItem) -> HashMap<String, Cond> {
    let mut out = HashMap::new();
    // 유사 옵션: 합계 하나라 계층이 없다 — 늘 지금 합계 (기본 ↑ 이상)
    for (i, t) in pseudo_totals(defs, item) {
        let mem_key = crate::optdirs::key_of(item.game, crate::pseudo::RULES[i].id);
        let dir = crate::optdirs::get(&mem_key).map_or(Dir::Up, |d| from_trade(d, 1.0));
        let n = short_g(t);
        let nums = (n.clone(), n);
        out.insert(format!("pseudo:{i}"), Cond { nums: nums.clone(), dir, mem: (mem_key, 1.0), nums_now: nums, now: true, toggle: (false, false) });
    }
    for (key, label, _, kind) in mod_options(defs, item) {
        if matches!(kind, "flag" | "merc_skill" | "merc_support" | "unknown" | "pseudo") {
            continue;
        }
        let sel: BTreeSet<String> = [key.clone()].into_iter().collect();
        let (q, _) = build_query(defs, item, &sel, "securable", Variant::Auto);
        let filters: Vec<&Value> =
            q["query"]["stats"].as_array().into_iter().flatten().flat_map(|g| g["filters"].as_array().into_iter().flatten()).collect();
        let Some(f) = filters.first() else { continue };
        let same_value = filters.iter().all(|g| g["value"] == f["value"]);
        if !same_value || label.contains('\n') && filters.len() > 1 {
            continue;
        }
        let line = label.lines().find(|l| !numbers(&strip_ranges(l)).is_empty()).unwrap_or(&label);
        let Some(id) = f["id"].as_str() else { continue };
        // 숫자가 여럿인 줄은 검색이 거는 그 수로 방향을 정한다 ('레벨 2당 정신력 -1'은 2가 아니라 -1)
        let sd = crate::statdesc::get(item.game);
        let table = id.split_once('.').and_then(|(sec, _)| defs.stats.get(sec));
        let slot = label.lines().find_map(|l| value_slot(table, sd.as_deref(), l, id));
        let line = slot.as_deref().unwrap_or(line);
        let Some((t, rule)) = filter_dir(f, line) else { continue };
        let sign = line_sign(line, t);
        let mem_key = crate::optdirs::key_of(item.game, id);
        let dir = crate::optdirs::get(&mem_key).map_or(rule, |d| from_trade(d, sign));
        // 방향·기준값마다 실제 검색이 걸 값을 그대로 만들어 본다 (방향이 바뀌면 기준값이 등급 범위의 반대쪽 끝으로 옮겨 간다)
        let shown = |d: Dir, now: Option<bool>| {
            let mut sel: BTreeSet<String> = [key.clone(), dir_key(&key, d)].into_iter().collect();
            sel.extend(now.map(|n| base_key(&key, n)));
            let (q, _) = build_query(defs, item, &sel, "securable", Variant::Auto);
            let v = q["query"]["stats"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|g| g["filters"].as_array().into_iter().flatten())
                .find_map(|f| f["value"]["min"].as_f64().or_else(|| f["value"]["max"].as_f64()))
                .unwrap_or(t);
            short_g(v * sign)
        };
        let nums = (shown(Dir::Up, Some(false)), shown(Dir::Down, Some(false)));
        let nums_now = (shown(Dir::Up, Some(true)), shown(Dir::Down, Some(true)));
        let toggle = (nums.0 != nums_now.0, nums.1 != nums_now.1);
        // 기본 기준값: 사용자가 바꾼 것 → 규칙대로 걸었을 때 현재 수치 쪽과 같은가
        let now = match crate::optdirs::get_base(&mem_key) {
            Some(n) if toggle.0 || toggle.1 => n,
            _ => (shown(Dir::Up, None), shown(Dir::Down, None)) == nums_now,
        };
        out.insert(key, Cond { nums, dir, mem: (mem_key, sign), nums_now, now, toggle });
    }
    out
}

fn short_g(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") }
}

/// 매물 가격 화폐의 정식 이름 (거래소 정의의 static 이름, 엑잘은 'exalted'·'exalt' 둘 다). 모르면 짧은 이름
fn currency_name(defs: &Defs, code: &str) -> String {
    let alias = match code {
        "exalt" => "exalted",
        "exalted" => "exalt",
        other => other,
    };
    defs.statics
        .iter()
        .find(|s| s.id == code)
        .or_else(|| defs.statics.iter().find(|s| s.id == alias))
        .map(|s| s.name.clone())
        .unwrap_or_else(|| currency_ko(code).to_string())
}

impl Listing {
    /// 가격 수 ('3', '1.5')
    pub fn amount_text(&self) -> String {
        if self.amount == self.amount.trunc() { format!("{}", self.amount as i64) } else { format!("{}", self.amount) }
    }

    /// 기준 화폐로 환산한 값과 그 화폐 id — 가격 화폐가 기준 화폐면 None
    pub fn conv(&self) -> Option<(String, &'static str)> {
        let p = self.pivot_amount?;
        (currency_ko(&self.currency) != self.pivot_ko).then(|| (short_num(p), self.pivot_cur))
    }

    /// 로그용 한 줄 ('3 카오스 ≈ …')
    #[allow(dead_code)]
    pub fn price_text(&self) -> String {
        let mut text = format!("{} {}", self.amount_text(), currency_ko(&self.currency));
        if let Some((p, _)) = self.conv() {
            text += &format!("  ≈ {p} {}", self.pivot_ko);
        }
        text
    }

    /// 등록된 지 몇 초 (시각을 못 읽으면 None)
    pub fn age_secs(&self) -> Option<i64> {
        parse_iso(&self.indexed).map(|t| (now() - t).max(0.0) as i64)
    }
}

/// 초 → '5분 전' · '2시간 전' · '3일 전'
pub fn age_label(s: i64) -> String {
    if s < 3600 {
        format!("{}분 전", s / 60)
    } else if s < 86400 {
        format!("{}시간 전", s / 3600)
    } else {
        format!("{}일 전", s / 86400)
    }
}

impl Listing {
}

/// '2026-11-16T05:00:00Z' → 유닉스 초
fn parse_iso(s: &str) -> Option<f64> {
    let s = s.trim_end_matches('Z');
    let (date, time) = s.split_once('T')?;
    let d: Vec<i64> = date.split('-').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let t: Vec<f64> = time.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if d.len() != 3 || t.len() < 2 {
        return None;
    }
    // 날짜 → 1970-01-01부터 날 수 (Howard Hinnant의 days_from_civil)
    let (y, m, day) = (if d[1] <= 2 { d[0] - 1 } else { d[0] }, d[1], d[2]);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days as f64 * 86400.0 + t[0] * 3600.0 + t[1] * 60.0 + t.get(2).copied().unwrap_or(0.0))
}

pub const STATUS_TEXT: [(&str, &str); 4] =
    [("securable", "즉시 구입"), ("online", "직접 거래"), ("available", "즉시 구입+직접 거래"), ("any", "전체")];

pub fn status_text(s: &str) -> String {
    STATUS_TEXT.iter().find(|(k, _)| *k == s).map(|(_, v)| v.to_string()).unwrap_or_else(|| s.to_string())
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub game: Game,
    pub label: String,
    pub league: String,
    pub total: u64,
    pub listings: Vec<Listing>,
    pub web_url: String,
    pub note: String,
    pub status_text: String,
    pub criteria: Vec<String>,
    /// 고유: poe.ninja 시세 (결과 창 제목 줄 오른쪽 끝, 2026-12-21 사용자 요청)
    pub ninja: Option<crate::engine::Money>,
}

/// POE2 검색 경로에 realm 세그먼트('poe2')가 붙는지 (0 = 모름, 1 = 붙음, 2 = 안 붙음)
static POE2_REALM: AtomicU8 = AtomicU8::new(0);

fn search(http: &Http, game: Game, league: &str, query: &Value) -> Result<(String, Vec<String>, u64), NetError> {
    let lg = quote(league);
    let data = if game == Game::Poe1 {
        Http::checked(http.trade_post_raw(&format!("/api/trade/search/{lg}"), query)?)?
    } else {
        let paths = match POE2_REALM.load(Ordering::Relaxed) {
            1 => vec![format!("/api/trade2/search/poe2/{lg}")],
            2 => vec![format!("/api/trade2/search/{lg}")],
            _ => vec![format!("/api/trade2/search/poe2/{lg}"), format!("/api/trade2/search/{lg}")],
        };
        let mut got = None;
        for (i, path) in paths.iter().enumerate() {
            let resp = http.trade_post_raw(path, query)?;
            if resp.status == 404 && i == 0 && paths.len() > 1 {
                continue;
            }
            if POE2_REALM.load(Ordering::Relaxed) == 0 && resp.status < 300 {
                POE2_REALM.store(if path.contains("search/poe2/") { 1 } else { 2 }, Ordering::Relaxed);
            }
            got = Some(Http::checked(resp)?);
            break;
        }
        got.ok_or_else(|| NetError::Other("POE2 검색 경로를 찾지 못함".into()))?
    };
    let id = data["id"].as_str().unwrap_or("").to_string();
    let ids = data["result"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    Ok((id, ids, data["total"].as_u64().unwrap_or(0)))
}

/// 매물 조회. 거래소 fetch는 한 번에 10개까지라 10개씩 나눠 보낸다.
fn fetch(http: &Http, game: Game, qid: &str, ids: &[String]) -> Result<Vec<Listing>, NetError> {
    let mut out = Vec::new();
    for chunk in ids.chunks(10) {
        let joined = chunk.join(",");
        let path = if game == Game::Poe1 {
            format!("/api/trade/fetch/{joined}?query={qid}")
        } else {
            let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "&realm=poe2" } else { "" };
            format!("/api/trade2/fetch/{joined}?query={qid}{realm}")
        };
        let data = http.trade_get(&path)?;
        for row in data["result"].as_array().into_iter().flatten() {
            if row.is_null() {
                continue;
            }
            let l = &row["listing"];
            out.push(Listing {
                amount: l["price"]["amount"].as_f64().unwrap_or(0.0),
                currency: l["price"]["currency"].as_str().unwrap_or("?").to_string(),
                indexed: l["indexed"].as_str().unwrap_or("").to_string(),
                type_line: row["item"]["typeLine"].as_str().unwrap_or("").to_string(),
                pivot_amount: None,
                pivot_ko: "",
                pivot_cur: "",
                currency_name: String::new(),
                detail: listing_detail(&row["item"]).map(std::sync::Arc::new),
            });
        }
    }
    Ok(out)
}

/// 로그인 없이는 용병 그룹을 한 쿼리에 하나만 받는다 ('쿼리가 너무 복잡합니다… 로그인 시 제한 수치가
/// 증가합니다'). 그룹이 둘 이상이면 앱에서 검색하지 않고 브라우저(로그인된)로 쿼리째 넘긴다.
/// 그룹은 보조 젬을 고른 스킬만 생긴다 (스킬만 고르면 '및' 묶음) → 보조 줄의 키만: 'merc:i' → 그룹 번호.
pub fn merc_group_keys(item: &ParsedItem) -> Vec<(String, usize)> {
    item.merc_mods
        .iter()
        .enumerate()
        .filter(|(_, (_, line))| is_merc_support(line))
        .map(|(i, (g, _))| (format!("merc:{i}"), *g))
        .collect()
}

/// 용병 그룹은 로그인해도 쿼리당 5개까지 (사용자 확인)
pub const MERC_GROUP_MAX: usize = 5;

/// 쿼리를 거래소 주소의 ?q= 값으로. 영문·숫자와 { } [ ] : , 는 그대로 두고 나머지(따옴표, 공백, 한글)만
/// 인코딩한다 — 다 인코딩하면 주소가 1.5배로 길어진다.
fn q_param(query: &Value) -> String {
    let text = query.to_string();
    let mut out = String::with_capacity(text.len() * 2);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'{' | b'}' | b'[' | b']' | b':' | b',') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 국제 거래소 (스팀·GGG 계정). 매물은 카카오 거래소와 같고 주소·로그인만 다르다
pub const GLOBAL_BASE: &str = "https://www.pathofexile.com";

/// 검색 id 없이 쿼리째 여는 거래소 주소 (거래소 페이지가 ?q=를 읽어 그 조건으로 검색한다).
/// global: 국제 거래소로 (설정 browser_site = "global") — POE2는 늘 'poe2/' 경로
pub fn query_url(game: Game, league: &str, query: &Value, global: bool) -> String {
    let lg = quote(league);
    let q = q_param(query);
    let base = if global { GLOBAL_BASE } else { BASE };
    if game == Game::Poe1 {
        return format!("{base}/trade/search/{lg}?q={q}");
    }
    let realm = if global || POE2_REALM.load(Ordering::Relaxed) == 1 { "poe2/" } else { "" };
    format!("{base}/trade2/search/{realm}{lg}?q={q}")
}

/// 「브라우저에서 열기」 주소. 카카오는 검색 id로 연다.
/// 국제 거래소는 쿼리째 연다 — 카카오 검색 id는 서버 번호가 아니라 쿼리를 gzip으로 눌러 담은 카카오 방식이라
/// ('H4sI…', 2026-12-10 확인) 국제 거래소의 짧은 검색 id와 다르다
pub fn web_url(game: Game, league: &str, qid: &str, query: &Value, global: bool) -> String {
    if global {
        return query_url(game, league, query, true);
    }
    let lg = quote(league);
    if game == Game::Poe1 {
        return format!("{BASE}/trade/search/{lg}/{qid}");
    }
    let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "poe2/" } else { "" };
    format!("{BASE}/trade2/search/{realm}{lg}/{qid}")
}

/// POE2 검색은 가격 화폐를 이 둘로 나눠 동시에 검색해 섞는다 (run_search): 거래소 '즉시 구입 가격' 선택지 id
const POE2_PRICE_SPLIT: [&str; 2] = ["exalted_divine", "chaos"];

/// 쿼리에 '즉시 구입 가격' 화폐 조건을 더한 것
fn with_price(query: &Value, option: &str) -> Value {
    let mut q = query.clone();
    q["query"]["filters"]["trade_filters"]["filters"]["price"] = json!({"option": option});
    q
}

/// 매물을 기준 화폐로 환산해 실제로 싼 순으로 다시 세운다. 거래소 서버의 가격 정렬은 자체
/// 환율표를 써서 실시간 시세를 못 따라간다 (POE2에서 카오스가 엑잘보다 비싼데도 싸 보이던 이유).
/// 환산할 수 없는 화폐는 서버 순서 그대로 뒤에 남긴다.
pub fn rank_listings(prices: Option<&Prices>, game: Game, listings: Vec<Listing>) -> Vec<Listing> {
    let Some(p) = prices else { return listings };
    if listings.len() < 2 {
        return listings;
    }
    let mut ordered: Vec<(f64, usize, Listing)> = Vec::new();
    let mut unknown: Vec<Listing> = Vec::new();
    for (i, mut l) in listings.into_iter().enumerate() {
        let rate = p.pivot_price(&l.currency).or_else(|| match l.currency.as_str() {
            "exalt" => p.pivot_price("exalted"),
            "exalted" => p.pivot_price("exalt"),
            _ => None,
        });
        match rate {
            Some(r) => {
                let v = l.amount * r;
                l.pivot_amount = Some(v);
                l.pivot_ko = unit_ko(game);
                l.pivot_cur = crate::exchange::pivot_id(game);
                ordered.push((v, i, l));
            }
            None => unknown.push(l),
        }
    }
    if ordered.is_empty() {
        return unknown;
    }
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    ordered.into_iter().map(|x| x.2).chain(unknown).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchConfig {
    pub status: String,
    pub result_count: usize,
    pub rank: bool,
    pub price_pool: usize,
    /// 「브라우저에서 열기」를 국제 거래소로 (설정 browser_site = "global") — 카카오 계정이 없는 스팀 사용자.
    /// 검색 자체는 늘 카카오 거래소 API로 한다 (로그인 없이 되고 매물이 같다)
    pub global_site: bool,
    /// 화폐 시세 줄을 그 시간 가장 많이 거래된 기본 화폐로 (설정 price_main_currency)
    pub main_currency: bool,
}

/// 고른 옵션으로 검색 → 결과.
/// 고른 옵션으로 쿼리를 만들되, 거래소 옵션과 대조하지 못한 옵션이 있으면 만들지 않는다 —
/// 그 옵션을 빼고 검색하면 엉뚱한 시세가 나온다. 무엇을 못 찾았는지만 돌려준다.
/// (로컬/전역 판단이 틀려 못 찾았을 수 있어 다른 변형으로도 대조해 본다)
pub fn checked_query(defs: &Defs, item: &ParsedItem, selected: &BTreeSet<String>, status: &str) -> Result<(Value, QueryInfo), NetError> {
    let first = build_query(defs, item, selected, status, Variant::Auto);
    let ok = if first.1.unmatched.is_empty() {
        Some(first.clone())
    } else {
        [Variant::Local, Variant::Global]
            .into_iter()
            .map(|v| build_query(defs, item, selected, status, v))
            .find(|r| r.1.unmatched.is_empty())
    };
    let Some(ok) = ok else { return Err(NetError::Unmatched(first.1.unmatched)) };
    let groups = ok.0["query"]["stats"].as_array().into_iter().flatten().filter(|g| g["type"] == "mercenary").count();
    if groups > MERC_GROUP_MAX {
        return Err(NetError::Other(format!(
            "용병 그룹(보조 젬을 고른 스킬)은 로그인해도 {MERC_GROUP_MAX}개까지만 걸 수 있습니다 — 지금 {groups}개. 보조 젬 체크를 줄여 주세요"
        )));
    }
    Ok(ok)
}

pub fn run_search(
    http: &Http,
    defs: &Defs,
    prices: Option<&Prices>,
    item: &ParsedItem,
    league: &str,
    selected: &BTreeSet<String>,
    cfg: &SearchConfig,
) -> Result<SearchResult, NetError> {
    let status = cfg.status.as_str();
    let (mut query, mut info) = checked_query(defs, item, selected, status)?;
    // 검색 한 번 = 매물 목록 묶음들 [(검색 id, 매물 id들, 매물 수)]. POE2는 거래소의 가격 정렬이 자체 환율표를 써서
    // 실제 시세와 어긋난다 (1카오스 ≈ 4엑잘인데 카오스 매물이 앞을 채운다, 2026-12-13 화폐거래소 집계) → 가격 화폐를
    // 둘로 나눠 동시에 검색하고(엑잘티드 오브 및 신성한 오브 / 카오스 오브) 받아 온 매물을 인게임 시세로 환산해 섞는다.
    // 그 밖의 화폐로 올린 매물은 빠진다 (사용자 결정 2026-12-14 — 확인하고 다시 검색하면 순차 두 번이라 느렸다)
    let split = item.game == Game::Poe2;
    let run = |q: &Value| -> Result<Vec<(String, Vec<String>, u64)>, NetError> {
        if !split {
            return Ok(vec![search(http, item.game, league, q)?]);
        }
        let qs: Vec<Value> = POE2_PRICE_SPLIT.iter().map(|opt| with_price(q, opt)).collect();
        std::thread::scope(|s| {
            let hs: Vec<_> = qs.iter().map(|q| s.spawn(move || search(http, item.game, league, q))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(NetError::Other("검색 스레드 오류".into())))).collect()
        })
    };
    let count = |parts: &[(String, Vec<String>, u64)]| parts.iter().map(|p| p.2).sum::<u64>();
    let mut found: Option<Vec<(String, Vec<String>, u64)>> = None;
    let mut query_error: Option<NetError> = None;
    // 즉시 구입 매물이 없으면 직접 거래로 넘어가지 않고 '없음'으로 끝낸다
    match run(&query) {
        Ok(r) => found = Some(r),
        Err(e @ NetError::Query(_)) => query_error = Some(e),
        Err(e) => return Err(e),
    }
    // 로컬/전역 옵션 판단이 틀렸을 수 있으니, 결과가 0이면 반대 변형으로 한 번 더
    // (용병 소환장엔 로컬 옵션이 없다 — 다시 만들면 위에서 합친 용병 그룹이 되살아날 뿐)
    if found.as_ref().is_some_and(|f| count(f) == 0) && item.merc_build.is_empty() {
        let alt = if info.used_local { Variant::Global } else { Variant::Local };
        let (aq, ai) = build_query(defs, item, selected, status, alt);
        if aq != query {
            if let Ok(r) = run(&aq) {
                if count(&r) > 0 {
                    found = Some(r);
                    query = aq;
                    info = ai;
                }
            }
        }
    }
    // 거래소 등록 형식과 다른 이름(신규 아이템 등)은 유사 검색으로
    if found.is_none() && !matches!(item.rarity.as_str(), "희귀" | "일반") {
        let q = json!({"query": {"status": {"option": status}, "term": item.search_label()}, "sort": {"price": "asc"}});
        if let Ok(r) = run(&q) {
            found = Some(r);
            query = q;
            info = QueryInfo {
                title: item.search_label().to_string(),
                criteria: vec![format!("유사 이름 검색: \"{}\"", item.search_label())],
                note: "정확 검색이 안 돼 이름으로 훑었습니다".into(),
                ..Default::default()
            };
        }
    }
    let Some(parts) = found else {
        return Err(query_error.unwrap_or_else(|| NetError::Other("검색 실패".into())));
    };
    let total = count(&parts);
    let want = cfg.result_count.max(1);
    let mut pool = if cfg.rank || split { want.max(cfg.price_pool) } else { want };
    // 희귀도 없는 아이템은 등급마다 이름이 다르다 — 접두어 없는 가운데 등급은 다른 등급까지
    // 잡히므로 받아온 매물의 실제 이름으로 거른다 (걸러져 모자랄 수 있어 조금 더 받는다).
    let exact = item.rarity.is_empty() && !item.name.is_empty() && query["query"].get("type").is_some();
    if exact {
        pool = pool.max(30);
    }
    // 묶음마다 앞쪽 매물을 (동시에) 받아 한데 모은다
    let fetched: Vec<Vec<Listing>> = std::thread::scope(|s| {
        let hs: Vec<_> =
            parts.iter().map(|(qid, ids, _)| s.spawn(move || fetch(http, item.game, qid, &ids[..pool.min(ids.len())]))).collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(NetError::Other("매물 받기 스레드 오류".into())))).collect::<Result<_, _>>()
    })?;
    let mut listings: Vec<Listing> = fetched.into_iter().flatten().collect();
    // POE2는 늘 엑잘·신성 / 카오스 두 갈래라 결과 창에 따로 알리지 않는다 (2026-12-18 사용자 요청)
    if exact {
        let before = listings.len();
        listings.retain(|l| l.type_line.is_empty() || l.type_line == item.name);
        let dropped = before - listings.len();
        if dropped > 0 {
            let sep = if info.note.is_empty() { "" } else { " · " };
            info.note = format!("{}{sep}이름이 다른 등급 {dropped}개 제외 (총 매물 수에는 포함)", info.note);
        }
    }
    // 화폐를 나눠 받은 것은 섞어야 하므로 늘 환산해 세운다
    if cfg.rank || split {
        listings = rank_listings(prices, item.game, listings);
    }
    listings.truncate(want);
    for l in &mut listings {
        l.currency_name = currency_name(defs, &l.currency);
    }
    // 카카오 사전에 아직 없는 옵션으로 건 검색: 카카오 거래소 페이지는 그 옵션을 몰라 조건이 깨져 보인다 → 열기만 막는다
    let kakao_blind = !info.intl_only.is_empty() && !cfg.global_site;
    if kakao_blind {
        let sep = if info.note.is_empty() { "" } else { " · " };
        info.note = format!("{}{sep}카카오 거래소에 아직 없는 옵션이 있어 브라우저 열기는 막음 ({})", info.note, info.intl_only.join(", "));
    }
    Ok(SearchResult {
        ninja: None,
        game: item.game,
        label: info.title,
        league: league.to_string(),
        total,
        listings,
        // 화폐를 나눠 검색했으면 브라우저는 나누기 전 조건 그대로 (쿼리째)
        web_url: if kakao_blind {
            String::new()
        } else if split {
            query_url(item.game, league, &query, cfg.global_site)
        } else {
            web_url(item.game, league, &parts[0].0, &query, cfg.global_site)
        },
        note: info.note,
        status_text: status_text(status),
        criteria: info.criteria,
    })
}

#[allow(dead_code)]
pub fn key(game: Game) -> &'static str {
    game_key(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「브라우저에서 열기」: 카카오는 검색 id, 국제는 쿼리째 (?q=) — POE2 국제는 늘 poe2/
    #[test]
    fn browser_site_urls() {
        let q = json!({"query": {"status": {"option": "securable"}}, "sort": {"price": "asc"}});
        let qid = "H4sIabc";
        assert_eq!(web_url(Game::Poe1, "Standard", qid, &q, false), "https://poe.kakaogames.com/trade/search/Standard/H4sIabc");
        let g1 = web_url(Game::Poe1, "Standard", qid, &q, true);
        assert!(g1.starts_with("https://www.pathofexile.com/trade/search/Standard?q={"), "{g1}");
        let g2 = web_url(Game::Poe2, "Forbidden Rites", qid, &q, true);
        assert!(g2.starts_with("https://www.pathofexile.com/trade2/search/poe2/Forbidden%20Rites?q={"), "{g2}");
        assert!(!g2.contains(qid));
        assert!(g2.contains("securable"));
    }

    #[test]
    fn ranges_and_tiers() {
        assert_eq!(strip_ranges("+37(36-45)%"), "+37%");
        assert_eq!(strip_ranges("번개 피해 1(1-3)~34(31-43) 추가"), "번개 피해 1~34 추가");
        assert_eq!(strip_ranges("(설명 괄호) 그대로"), "(설명 괄호) 그대로");
        assert_eq!(strip_ranges("화염 저항 -28(-40-+40)%"), "화염 저항 -28%");
        assert_eq!(strip_ranges("번개 저항 +33(-40-+40)%"), "번개 저항 +33%");
        assert_eq!(strip_ranges("Lesser Aegis Affinity(...) 부여"), "Lesser Aegis Affinity 부여");
        assert_eq!(tier_mins("생명력 최대치 +123(115-129)"), vec![115.0]);
        assert_eq!(tier_mins("1(1-3)~34(31-43)"), vec![1.0, 31.0]);
        assert_eq!(mod_filter("+123(115-129) 최대 생명력", "x", false, None)["value"]["min"], 115.0);
        assert_eq!(mod_filter("화염 저항 +32%", "x", false, None)["value"]["min"], 32.0);
        // '#~# 추가'는 평균: 같은 계층 이상 = 범위 최소값들의 평균 (1+31)/2
        assert_eq!(mod_filter("1(1-3)~34(31-43) 추가", "x", false, None)["value"]["min"], 16.0);
        assert_eq!(mod_filter("공격 시 물리 피해 10~20 추가", "x", false, None)["value"]["min"], 15.0);
        // 선택지형 옵션: id와 선택지를 나누고 문구 속 숫자는 쓰지 않는다
        let f = mod_filter("추가된 소형 패시브 스킬 효과: 비-피해 상태 이상 효과 10% 증가", "enchant.stat_3948993189|23", false, None);
        assert_eq!(f, json!({"id": "enchant.stat_3948993189", "value": {"option": 23}}));
        // '감소'로 보이는 '증가' 스탯: 값이 음수 → 같은 계층 이상 = 가장 약한 감소 이하
        let f = mod_filter("플레이어에게 적용되는 중독 지속시간 24(25-20)% 감소", "x", true, None);
        assert_eq!(f["value"]["max"], -20.0);
        assert_eq!(mod_filter("무언가 30% 감소", "x", true, None)["value"]["max"], -30.0);
        // 고유: 현재값을 최소로 (범위 최소값 아님)
        assert_eq!(mod_filter("+123(115-129) 최대 생명력", "x", false, Some(true))["value"]["min"], 123.0);
        assert_eq!(mod_filter("플레이어에게 적용되는 중독 지속시간 24(25-20)% 감소", "x", true, Some(true))["value"]["max"], -24.0);
        assert_eq!(mod_filter("1(1-3)~34(31-43) 추가", "x", false, Some(true))["value"]["min"], 17.5);
        assert_eq!(pair_numbers("골렘이 주는 공격 물리 피해 3-7 추가"), Some((3.0, 7.0)));
        assert_eq!(pair_numbers("화염 저항 +30%"), None);
        assert_eq!(mod_filter("효과 10% 증가", "enchant.stat_1|23", false, Some(true))["value"]["option"], 23);
        // 군단 주얼 시드 번호는 같은 값만
        assert!(is_exact_stat("explicit.stat_3418580811|21") && !is_exact_stat("explicit.stat_448592698|221"));
        assert_eq!(exact_value(json!({"id": "x", "value": {"min": 4521.0}}))["value"], json!({"min": 4521.0, "max": 4521.0}));
        // 값이 있는 'id|번호'('모든 급습 스킬 레벨 +#')는 번호까지 id, 값은 현재값
        let f = mod_filter_as("모든 급습 스킬 레벨 +2(1-2)", "explicit.stat_448592698|221", false, Some(true), false);
        assert_eq!(f, json!({"id": "explicit.stat_448592698|221", "value": {"min": 2.0}}));
        assert_eq!(tier_ranges("24(25-20)% 감소"), vec![(25.0, 20.0)]);
        // 계층 범위 읽기: 현재값·앞 수·뒤 수 ('115-129'의 '-'는 이음표)
        assert_eq!(tier_rolls("+123(115-129) 최대 생명력"), vec![(123.0, 115.0, 129.0)]);
        assert_eq!(tier_rolls("-9(-10--8)"), vec![(-9.0, -10.0, -8.0)]);
        assert_eq!(tier_rolls("1(1-3)~34(31-43) 추가"), vec![(1.0, 1.0, 3.0), (34.0, 31.0, 43.0)]);
        // 1 차이가 큰 롤(정수, 폭 2 이하, 값 10 이하)은 현재 수치로
        let min = |t: &str| mod_filter(t, "x", false, None)["value"]["min"].as_f64().unwrap();
        assert_eq!(min("모든 주문 스킬 레벨 +6(5-6)"), 6.0);
        assert_eq!(min("모든 주문 스킬 레벨 +5(5-6)"), 5.0);
        assert_eq!(min("번개 저항 최대치 +2(1-3)%"), 2.0); // 폭 2
        assert_eq!(min("공격 및 시전 속도 8(7-8)% 증가"), 8.0);
        assert_eq!(min("모든 능력치 +10(8-10)"), 10.0); // 값 10까지
        assert_eq!(min("민첩 +9(8-12)"), 8.0); // 폭 4 → 계층 최소값
        assert_eq!(min("모든 원소 저항 +12(11-13)%"), 11.0); // 값 10 넘음 → 계층 최소값
        assert_eq!(min("초당 생명력 재생 1.5(1.2-1.8)"), 1.2); // 소수 → 계층 최소값
        assert_eq!(min("번개 피해 1(1-2)~4(3-4) 추가"), 2.5); // 양 끝 다 현재값 → (1+4)/2
        assert_eq!(min("번개 피해 2(1-2)~34(31-43) 추가"), 16.5); // 앞만 현재값 → (2+31)/2
        // 한쪽에만 범위가 적힌 줄도 두 수의 평균
        assert_eq!(min("공격 시 번개 피해 1~32(28-32) 추가"), 14.5); // (1+28)/2
        assert_eq!(min("화염 피해 12(8-14)~20 추가"), 14.0); // (8+20)/2
        assert_eq!(min("공격 시 화염 피해 2(1-2)~3 추가"), 2.5); // 앞은 현재값 → (2+3)/2
        assert_eq!(min("Adds 1-32(28-32) Lightning Damage"), 14.5);
        // 숫자가 여럿인 줄: 문구의 '#' 자리에 온 수만 (범위까지)
        let slot = |t: &str, l: &str| slot_in(t, l);
        assert_eq!(slot("충전 획득 시 #% 확률로 충전 1개 추가 획득", "충전 획득 시 50(40-60)% 확률로 충전 1개 추가 획득").as_deref(), Some("50(40-60)"));
        assert_eq!(slot("힘 #당 비무장 피해 1% 증폭", "힘 5당 비무장 피해 1% 증폭").as_deref(), Some("5"));
        assert_eq!(slot("1레벨당 모든 능력치 #", "1레벨당 모든 능력치 +1").as_deref(), Some("1"));
        assert_eq!(slot("레벨 2당 정신력 #", "레벨 2당 정신력 -1").as_deref(), Some("-1"));
        assert_eq!(slot("냉기 저항 5%당 생명력 #% 증가", "냉기 저항 5%당 생명력 3(2-4)% 감소").as_deref(), Some("3(2-4)"));
        assert_eq!(slot("최대치의 #%~#%와 동일한 피해", "최대치의 6(6-8)%~10(10-12)%와 동일한 피해").as_deref(), Some("6(6-8)~10(10-12)"));
        assert_eq!(slot("이동 속도가 0%-#% 중 무작위로 증가", "이동 속도가 0%-40% 중 무작위로 증가").as_deref(), Some("40"));
        assert_eq!(slot("부활 타이머 -#초", "부활 타이머 -1.5(1-2)초").as_deref(), Some("1.5(1-2)"));
        // 피해 'A~B'의 ↓는 양쪽 범위 최대값의 평균 이하
        assert_eq!(pair_bound("번개 피해 1~28(28-32) 추가", None, true), Some(16.5));
        assert_eq!(pair_bound("1(1-5)~34(31-43) 추가", None, true), Some(24.0));
        assert_eq!(pair_bound("1(1-5)~34(31-43) 추가", Some(true), true), Some(17.5));
        assert_eq!(slot("힘 10당 피해 #% 증가", "힘 20당 피해 5% 증가"), None); // 틀에 적힌 수가 다름
        assert_eq!(slot("피해 #~# 보유, 하나당 #~#", "피해 8~12 보유, 하나당 +3~+4"), None); // 값이 둘
        assert_eq!(mod_filter("무언가 2(3-1)% 감소", "x", true, None)["value"]["max"], -2.0);
        assert_eq!(mod_filter("무언가 24(25-20)% 감소", "x", true, None)["value"]["max"], -20.0);
        // 방향 낱말 뒤집기는 양쪽으로, 섞여 있어도 한 번에
        assert_eq!(flip_direction("받는 피해 10% 감소"), "받는 피해 10% 증가");
        assert_eq!(flip_direction("받는 피해 10% 증가"), "받는 피해 10% 감소");
        assert_eq!(flip_direction("받는 물리 피해 5% 증폭"), "받는 물리 피해 5% 감폭");
        assert_eq!(flip_direction("받는 물리 피해 5% 감폭"), "받는 물리 피해 5% 증폭");
        assert_eq!(flip_direction("A 증가, B 감폭"), "A 감소, B 증폭");
        assert_eq!(direction_word("x 10% 증폭"), "증폭");
        assert_eq!(direction_word("x 10% 감소"), "감소");
        // 같은 스탯 두 조건 합치기
        assert_eq!(sum_values(&json!({"min": 35.0}), &json!({"min": 20.0})), Some(json!({"min": 55.0})));
        assert_eq!(sum_values(&json!({"max": -20.0}), &json!({"max": -10.0})), Some(json!({"max": -30.0})));
        assert_eq!(sum_values(&json!({"min": 0.4}), &json!({"min": 0.3})), Some(json!({"min": 0.7})));
        assert_eq!(sum_values(&Value::Null, &Value::Null), Some(Value::Null));
        assert_eq!(sum_values(&json!({"option": 3}), &json!({"option": 3})), Some(json!({"option": 3})));
        assert_eq!(sum_values(&json!({"min": 10.0}), &json!({"max": -5.0})), None);
        assert_eq!(merc_stat_text("상위 효과 범위 증가 (등급: 3)"), "상위 효과 범위 증가 (3등급)");
        assert_eq!(merc_stat_text("원소 약화"), "원소 약화");
        assert!(is_merc_support("냉기 추가 (등급: 2)") && !is_merc_support("화염 벽"));
        // 주소에 넣는 쿼리: 따옴표·한글은 인코딩, 괄호·콜론·쉼표는 그대로 (주소 길이를 아낀다)
        assert_eq!(q_param(&json!({"a": "가 b"})), "{%22a%22:%22%EA%B0%80%20b%22}");
    }

    /// 같은 유산이 두 줄이면 '2 이상', 한 줄이면 값 없이 (마법사의 피)
    #[test]
    fn repeated_choice_lines() {
        let entry = |id: &str, text: &str| json!({"id": id, "text": text, "type": "explicit"});
        let mut defs = Defs::default();
        let mut t = StatTables::default();
        for e in [entry("explicit.stat_264262054|9", "루비의 유산"), entry("explicit.stat_264262054|11", "은의 유산")] {
            let (id, text) = (e["id"].as_str().unwrap().to_string(), e["text"].as_str().unwrap().to_string());
            t.raw.insert(text.clone(), id.clone());
            t.text_of.insert(id, text);
        }
        defs.stats.insert("explicit".into(), t);
        let text = "아이템 종류: 허리띠\n아이템 희귀도: 고유\n마법사의 피\n특수 허리띠\n--------\n아이템 레벨: 80\n--------\n\
                    { 고유 속성 부여 }\n루비의 유산 — 변경이 불가능한 값\n{ 고유 속성 부여 }\n은의 유산 — 변경이 불가능한 값\n\
                    { 고유 속성 부여 }\n루비의 유산 — 변경이 불가능한 값\n";
        let item = crate::item::parse(text, Game::Poe2).unwrap();
        let filters = |keys: &[&str]| {
            let sel: BTreeSet<String> = keys.iter().map(|k| k.to_string()).collect();
            build_query_with(&defs, &item, &sel, "any", Variant::Auto, None, None).0["query"]["stats"][0]["filters"].clone()
        };
        assert_eq!(filters(&["mod:0"]), json!([{"id": "explicit.stat_264262054|9"}]));
        assert_eq!(
            filters(&["mod:0", "mod:1", "mod:2"]),
            json!([{"id": "explicit.stat_264262054|9", "value": {"min": 2}}, {"id": "explicit.stat_264262054|11"}])
        );
    }

    /// 미확인 고유 창에서 고른 고유: 이름 + 베이스 + 미확인 매물만
    #[test]
    fn unidentified_unique_pick() {
        let d = Defs::default();
        let text = "아이템 종류: 주얼\n아이템 희귀도: 고유\n다이아몬드\n--------\n아이템 레벨: 84\n--------\n미확인\n";
        let it = crate::item::parse(text, crate::watcher::Game::Poe2).unwrap();
        assert!(it.name.is_empty() && it.unidentified);
        let (it, on) = unidentified_pick(&d, &it, "치장한 자");
        let (q, _) = build_query_with(&d, &it, &on, "any", Variant::Auto, None, None);
        assert_eq!((&q["query"]["name"], &q["query"]["type"]), (&json!("치장한 자"), &json!("다이아몬드")));
        let misc = &q["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc["identified"]["option"], "false");
        assert_eq!(misc["corrupted"]["option"], "false");
    }

    /// 고유는 옵션 수를 기본 체크로 (창백한 군주의 요구 2줄·3줄). 확인 못 한 꼴은 체크를 끄고, 고유가 아니면 없다
    #[test]
    fn unique_mod_counts() {
        let defs = Defs::default();
        let head = "아이템 종류: 주얼\n아이템 희귀도: 고유\n창백한 군주의 요구\n다이아몬드\n--------\n아이템 레벨: 80\n--------\n";
        let low = "{ 고유 속성 부여 }\n하위 마술 친화력 부여\n{ 고유 속성 부여 }\n중위 흐름 친화력 부여\n";
        let row = |text: &str, game: Game| {
            let item = crate::item::parse(text, game).unwrap();
            let row = mod_options_with(&defs, &item, None).into_iter().find(|m| m.0 == "mod_count").map(|m| (m.1, m.2));
            let sel: BTreeSet<String> = ["mod_count".to_string()].into_iter().collect();
            let q = build_query_with(&defs, &item, &sel, "any", Variant::Auto, None, None).0;
            (row, q["query"]["stats"][0]["filters"][0]["value"].clone())
        };
        let two = format!("{head}{low}");
        assert_eq!(row(&two, Game::Poe2), (Some(("속성 부여 2개".into(), true)), json!({"min": 2, "max": 2})));
        // 고정 속성·인챈트는 세지 않는다
        let three = format!("{head}{{ 타락 향상 }}\n힘 +4\n--------\n{{ 고정 속성 부여 }}\n힘 +5\n--------\n{low}{{ 고유 속성 부여 }}\n상위 탄력성 친화력 부여\n");
        assert_eq!(row(&three, Game::Poe2), (Some(("속성 부여 3개".into(), true)), json!({"min": 3, "max": 3})));
        // 한 옵션이 두 줄
        let wide = format!("{two}{{ 고유 속성 부여 }}\n힘 +5\n민첩 +5\n");
        assert_eq!(row(&wide, Game::Poe2), (Some(("속성 부여 3~4개".into(), true)), json!({"min": 3, "max": 4})));
        let desecrated = format!("{two}{{ 훼손된 접두어 속성 부여 }}\n힘 +5\n");
        assert_eq!(row(&desecrated, Game::Poe2).0, Some(("속성 부여 3개".into(), false)));
        assert_eq!(row(&two, Game::Poe1), (None, Value::Null));
        assert_eq!(row(&two.replace("희귀도: 고유", "희귀도: 희귀"), Game::Poe2), (None, Value::Null));
    }

    #[test]
    fn iso_time() {
        assert_eq!(parse_iso("1970-01-02T00:00:00Z"), Some(86400.0));
        assert_eq!(parse_iso("2026-11-16T05:00:00Z"), Some(1794805200.0));
    }

    #[test]
    fn short_numbers() {
        assert_eq!(short_num(1234.4), "1,234");
        assert_eq!(short_num(12.34), "12.3");
        assert_eq!(short_num(1.50), "1.5");
        assert_eq!(comma1(1234.56), "1,234.6");
    }
}

/// 비교용 출력: SAMPLES_DIR의 아이템 글(poe1_*.txt / poe2_*.txt)마다 옵션 목록과
/// 여러 선택 조합의 쿼리를 만들어 SAMPLES_DIR/rust_queries.json에 쓴다 (고치기 전후를 맞대어 볼 때).
/// 정의 데이터는 CACHE_DIR. `cargo test --profile fast dump_queries -- --ignored`
#[cfg(test)]
mod compare {
    use super::*;
    use crate::cache::Cache;

    #[test]
    #[ignore]
    fn dump_queries() {
        let (Ok(dir), Ok(cache_dir)) = (std::env::var("SAMPLES_DIR"), std::env::var("CACHE_DIR")) else { return };
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        let defs1 = Defs::load(None, &cache, Game::Poe1, None).expect("poe1 정의");
        let defs2 = Defs::load(None, &cache, Game::Poe2, None).expect("poe2 정의");
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "txt")).collect();
        names.sort();
        let mut out = Map::new();
        for path in names {
            let key = path.file_stem().unwrap().to_string_lossy().to_string();
            let game = if key.starts_with("poe2") { Game::Poe2 } else { Game::Poe1 };
            let defs = if game == Game::Poe2 { &defs2 } else { &defs1 };
            let text = std::fs::read_to_string(&path).unwrap();
            let Ok(item) = crate::item::parse(&text, game) else { continue };
            let mods: Vec<String> = mod_options(defs, &item).into_iter().map(|m| m.0).collect();
            let dps: Vec<String> = dps_targets(&item).into_iter().map(|d| d.0.to_string()).collect();
            let default = default_selection(defs, &item);
            let set = |extra: &[&str], base: &BTreeSet<String>| -> BTreeSet<String> {
                base.iter().cloned().chain(extra.iter().map(|s| s.to_string())).collect()
            };
            let mods_ref: Vec<&str> = mods.iter().map(String::as_str).collect();
            let dps_ref: Vec<&str> = dps.iter().map(String::as_str).collect();
            let empty = BTreeSet::new();
            let mut extra5 = vec!["ilvl", "links"];
            extra5.extend(dps_ref.iter());
            let cases: Vec<(&str, BTreeSet<String>, Variant)> = vec![
                ("default", default.clone(), Variant::Auto),
                ("default+mods", set(&mods_ref, &default), Variant::Auto),
                ("base+mods/global", set(&mods_ref, &set(&["base"], &empty)), Variant::Global),
                ("base+mods/local", set(&mods_ref, &set(&["base"], &empty)), Variant::Local),
                ("default+ilvl+links+dps", set(&extra5, &default), Variant::Auto),
                ("hand+mods", set(&mods_ref, &set(&["hand"], &empty)), Variant::Auto),
            ];
            let mut row = Map::new();
            row.insert("available".into(), json!(available_options(&item)));
            row.insert("scope".into(), json!(scope_options(defs, &item)));
            row.insert("dps".into(), json!(dps_options(&item)));
            row.insert("mods".into(), json!(mod_options(defs, &item).into_iter().map(|m| (m.0, m.1, m.3)).collect::<Vec<_>>()));
            for (name, sel, variant) in cases {
                let (q, info) = build_query(defs, &item, &sel, "securable", variant);
                row.insert(name.into(), json!({"query": q, "title": info.title, "criteria": info.criteria,
                                               "note": info.note, "used_local": info.used_local,
                                               "unmatched": info.unmatched}));
            }
            out.insert(key, Value::Object(row));
        }
        std::fs::write(std::path::Path::new(&dir).join("rust_queries.json"),
                       serde_json::to_string(&Value::Object(out)).unwrap()).unwrap();
    }
}

/// 게임 데이터(옵션 문구 틀·클립보드 문구)를 켠 판과 끈 판(기존) 맞대어 보기.
///   A. 줄 단위 전수: 문구 틀의 모든 한글 문장에 숫자를 넣어 게임에 보이는 모양의 줄을 만들고,
///      기존 대조와 새 대조가 고르는 거래소 스탯(과 부호)을 한 줄씩 비교한다.
///   B. 아이템 단위: SAMPLES_DIR의 아이템 글마다 파싱 결과와 여러 선택 조합의 쿼리 전체를 비교한다.
/// 결과는 CMP_DIR/client_compare_{poe1,poe2}.txt
/// `CACHE_DIR=… SAMPLES_DIR=… CMP_DIR=… POE1_GGPK=… POE2_GGPK=… cargo test --release client_vs_old -- --ignored --nocapture`
#[cfg(test)]
mod client_compare {
    use super::*;
    use crate::cache::Cache;
    use crate::labels::Labels;
    use std::collections::HashMap;
    use std::fmt::Write as _;

    /// 문구 틀 문장 → 게임에 보이는 줄 ('#'마다 7, 13, 21 …)
    fn render(text: &str) -> String {
        let nums = ["7", "13", "21", "34", "55"];
        let mut out = String::new();
        let mut k = 0;
        for ch in text.chars() {
            if ch == '#' {
                out.push_str(nums[k.min(nums.len() - 1)]);
                k += 1;
            } else {
                out.push(ch);
            }
        }
        out
    }

    /// 실제 거래소(POE2): 훼손 옵션이 어느 구역으로 잡히는지, 룬 옵션이 검색되는지 (리그 목록 1 + 검색 4 + 매물 1)
    /// `LIVE2=1 [LEAGUE=…] cargo test --release live_desecrated -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_desecrated() {
        if std::env::var("LIVE2").is_err() {
            return;
        }
        let http = Http::new().unwrap();
        let leagues = http.trade_get("/api/trade2/data/leagues").expect("리그 목록");
        let ids: Vec<String> =
            leagues["result"].as_array().into_iter().flatten().filter_map(|l| l["id"].as_str().map(str::to_string)).collect();
        println!("리그 {ids:?}");
        let league = std::env::var("LEAGUE")
            .ok()
            .or_else(|| ids.iter().find(|l| !l.contains("Standard") && !l.starts_with("HC") && !l.contains("Hardcore")).cloned())
            .expect("리그");
        println!("고른 리그 {league}");
        let x = "stat_2505884597"; // 피해의 #%를 추가 냉기 피해로 획득
        // 마법봉·22 이상으로 좁혀 상한(10000)에 안 걸리게
        let v = json!({"min": 22});
        let cases: Vec<(&str, Vec<Value>)> = vec![
            ("훼손만", vec![json!({"id": format!("desecrated.{x}"), "value": v})]),
            ("일반만", vec![json!({"id": format!("explicit.{x}"), "value": v})]),
            ("훼손+일반 동시", vec![json!({"id": format!("desecrated.{x}"), "value": v}), json!({"id": format!("explicit.{x}"), "value": v})]),
            ("룬 마나 최대치 75 이상", vec![json!({"id": "rune.stat_1050105434", "value": {"min": 75}})]),
        ];
        let mut first_desecrated: Option<(String, Vec<String>)> = None;
        for (name, filters) in cases {
            let q = json!({"query": {"status": {"option": "securable"}, "stats": [{"type": "and", "filters": filters}],
                "filters": {"type_filters": {"filters": {"category": {"option": "weapon.wand"}}}}}, "sort": {"price": "asc"}});
            match search(&http, Game::Poe2, &league, &q) {
                Ok((qid, ids, total)) => {
                    println!("{name}: {total}개");
                    if name == "훼손만" && !ids.is_empty() {
                        first_desecrated = Some((qid, ids.into_iter().take(2).collect()));
                    }
                }
                Err(e) => println!("{name}: 오류 {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        // 훼손 옵션이 붙은 매물의 옵션 칸 이름 (explicitMods에 들어 있는지, 따로 있는지)
        if let Some((qid, ids)) = first_desecrated {
            let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "&realm=poe2" } else { "" };
            let data = http.trade_get(&format!("/api/trade2/fetch/{}?query={qid}{realm}", ids.join(","))).expect("매물");
            for row in data["result"].as_array().into_iter().flatten() {
                let item = &row["item"];
                let keys: Vec<&String> = item.as_object().map(|o| o.keys().filter(|k| k.ends_with("Mods")).collect()).unwrap_or_default();
                println!("매물 {} 옵션 칸 {keys:?}", item["typeLine"]);
                for k in &keys {
                    println!("  {k}: {}", item[k.as_str()]);
                }
                println!("  extended.mods 칸 {:?}", item["extended"]["mods"].as_object().map(|o| o.keys().collect::<Vec<_>>()));
                println!("  extended.hashes {}", item["extended"]["hashes"]);
            }
        }
    }

    /// 실제 거래소: 방어 수치 필터가 20퀄 환산값인지, 우리 환산(로컬 % 증가 포함)이 맞는지, 타락도 환산하는지.
    /// 게임마다: 퀄 5 이하 희귀 갑옷(옵션 있음) / 퀄 5 이하 타락 갑옷을 방어도 범위로 찾아, 매물의 값·퀄리티·옵션으로
    /// 아이템 글을 만들어 defence_targets가 낸 값이 그 범위에 드는지 본다 (리그 목록 1 + (검색 1 + 매물 1) × 2)
    /// `LIVE_DEF=1 cargo test --release live_defence -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_defence() {
        if std::env::var("LIVE_DEF").is_err() {
            return;
        }
        let http = Http::new().unwrap();
        for (game, api, group) in [(Game::Poe1, "trade", "armour_filters"), (Game::Poe2, "trade2", "equipment_filters")] {
            let leagues = http.trade_get(&format!("/api/{api}/data/leagues")).expect("리그 목록");
            let league = leagues["result"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["id"].as_str())
                .find(|l| !l.contains("Standard") && !l.starts_with("HC") && !l.contains("Hardcore"))
                .unwrap()
                .to_string();
            let (lo, hi) = if game == Game::Poe1 { (900, 1000) } else { (400, 460) };
            for corrupted in [false, true] {
                let mut filters = json!({
                    "type_filters": {"filters": {"category": {"option": "armour.chest"}, "rarity": {"option": "rare"}}},
                    "misc_filters": {"filters": {"quality": {"max": 5}, "corrupted": {"option": if corrupted { "true" } else { "false" }}}},
                });
                filters[group] = json!({"filters": {"ar": {"min": lo, "max": hi}}});
                let q = json!({"query": {"status": {"option": "securable"}, "filters": filters}, "sort": {"price": "asc"}});
                println!("== {} {league} 타락 {corrupted}: 방어도 {lo}~{hi}, 퀄리티 5 이하 희귀", game.label());
                let (qid, ids, total) = match search(&http, game, &league, &q) {
                    Ok(r) => r,
                    Err(e) => {
                        println!("오류 {e}");
                        continue;
                    }
                };
                println!("매물 {total}개");
                std::thread::sleep(std::time::Duration::from_secs(2));
                let ids: Vec<String> = ids.into_iter().take(10).collect();
                if ids.is_empty() {
                    continue;
                }
                let path = if game == Game::Poe1 {
                    format!("/api/trade/fetch/{}?query={qid}", ids.join(","))
                } else {
                    let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "&realm=poe2" } else { "" };
                    format!("/api/trade2/fetch/{}?query={qid}{realm}", ids.join(","))
                };
                let data = http.trade_get(&path).expect("매물");
                let (mut inside, mut n) = (0, 0);
                for row in data["result"].as_array().into_iter().flatten() {
                    let it = &row["item"];
                    let prop = |name: &str| -> Option<String> {
                        it["properties"].as_array()?.iter().find_map(|p| {
                            let nm = strip_markup_simple(p["name"].as_str()?);
                            (nm == name).then(|| p["values"][0][0].as_str().unwrap_or("").to_string())
                        })
                    };
                    let (Some(ar), Some(ql)) = (prop("방어도"), prop("퀄리티")) else { continue };
                    let mods: Vec<String> = ["implicitMods", "explicitMods", "fracturedMods", "craftedMods", "runeMods"]
                        .iter()
                        .flat_map(|k| it[*k].as_array().cloned().unwrap_or_default())
                        .filter_map(|m| m.as_str().map(strip_markup_simple).or_else(|| m["description"].as_str().map(strip_markup_simple)))
                        .collect();
                    let text = format!(
                        "아이템 종류: 갑옷\n아이템 희귀도: 희귀\n시험\n{}\n--------\n퀄리티: {ql}\n방어도: {ar}\n--------\n{{ 접두어 속성 부여 }}\n{}\n{}",
                        it["typeLine"].as_str().unwrap_or(""),
                        mods.join("\n"),
                        if corrupted { "--------\n타락\n" } else { "" }
                    );
                    let parsed = crate::item::parse(&text, game).unwrap();
                    let t = defence_targets(&parsed);
                    let v = t.iter().find(|x| x.0 == "ar").map(|x| x.2).unwrap_or(0.0);
                    let ok = (lo as f64 - 1.0..=hi as f64).contains(&v);
                    n += 1;
                    inside += ok as usize;
                    println!("  {} 퀄 {ql} 방어도 {ar} → 환산 {v} {} | {:?}", it["typeLine"], if ok { "범위 안" } else { "범위 밖" },
                        mods.iter().filter(|m| m.contains("방어도") || m.contains("회피") || m.contains("에너지 보호막")).collect::<Vec<_>>());
                }
                println!("  → 범위 안 {inside}/{n}");
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
    }

    /// '[Armour|방어도]' → '방어도'
    fn strip_markup_simple(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('[') {
            out.push_str(&rest[..i]);
            let Some(j) = rest[i..].find(']') else { break };
            let inner = &rest[i + 1..i + j];
            out.push_str(inner.rsplit('|').next().unwrap_or(inner));
            rest = &rest[i + j + 1..];
        }
        out.push_str(rest);
        out
    }

    /// 실제 거래소(POE2): '스킬 부여' 조건의 값이 스킬 레벨인지 (검색 3번)
    /// `LIVE2=1 [LEAGUE=…] cargo test --release live_skill -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_skill() {
        if std::env::var("LIVE2").is_err() {
            return;
        }
        let http = Http::new().unwrap();
        let league = std::env::var("LEAGUE").unwrap_or_else(|_| "Forbidden Rites".into());
        for (name, value) in [("값 없음", None), ("14 이상", Some(14)), ("30 이상", Some(30))] {
            let mut f = json!({"id": "skill.galvanic_field"});
            if let Some(v) = value {
                f["value"] = json!({"min": v});
            }
            let q = json!({"query": {"status": {"option": "securable"}, "stats": [{"type": "and", "filters": [f]}],
                "filters": {"type_filters": {"filters": {"category": {"option": "weapon.wand"}}}}}, "sort": {"price": "asc"}});
            match search(&http, Game::Poe2, &league, &q) {
                Ok((_, _, total)) => println!("충격장 {name}: {total}개"),
                Err(e) => println!("충격장 {name}: 오류 {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    }

    /// 실제 거래소: 힘줄 절단 지도 옵션을 값 없이 / 100 이상으로 (요청 2번)
    /// `LEAGUE=… cargo test --release live_maim -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_maim() {
        let Ok(league) = std::env::var("LEAGUE") else { return };
        let http = Http::new().unwrap();
        for value in [None, Some(100.0)] {
            let mut f = json!({"id": "explicit.stat_4164174520"});
            if let Some(v) = value {
                f["value"] = json!({"min": v});
            }
            let q = json!({"query": {"status": {"option": "securable"}, "stats": [{"type": "and", "filters": [f]}]}, "sort": {"price": "asc"}});
            match search(&http, Game::Poe1, &league, &q) {
                Ok((_, _, total)) => println!("값 {value:?}: {total}개"),
                Err(e) => println!("값 {value:?}: 오류 {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    }

    #[test]
    #[ignore]
    fn client_vs_old() {
        let (Ok(cache_dir), Ok(out_dir)) = (std::env::var("CACHE_DIR"), std::env::var("CMP_DIR")) else { return };
        let samples = std::env::var("SAMPLES_DIR").ok();
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        for (game, env) in [(Game::Poe1, "POE1_GGPK"), (Game::Poe2, "POE2_GGPK")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let defs = Defs::load(None, &cache, game, None).expect("정의");
            let data = crate::client::extract(std::path::Path::new(&ggpk), game).expect("게임 데이터");
            let labels = Labels::with_client(&data.labels);
            let sd = crate::statdesc::StatDesc::new(data.stats);
            let mut rep = String::new();

            // ---------- A. 줄 단위 ----------
            let mut lines: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            for d in sd.all() {
                for l in &d.0 {
                    let g = render(&l.0);
                    if seen.insert(g.clone()) {
                        lines.push(g);
                    }
                }
            }
            let _ = writeln!(rep, "== {} 줄 단위: 문구 틀 문장 {}개 → 서로 다른 줄 {}개", game.label(), sd.len(), lines.len());
            for section in ["explicit", "implicit", "enchant"] {
                let Some(t) = defs.stats.get(section) else { continue };
                let text_of: HashMap<&str, &str> = t.raw.iter().map(|(k, v)| (v.as_str(), k.as_str())).collect();
                let show = |r: &Option<Hit>| match r {
                    None => "없음".to_string(),
                    Some(h) => format!(
                        "{}{}{}{} 「{}」",
                        h.sid,
                        if h.local { " 로컬" } else { "" },
                        if h.negated { " 부호반대" } else { "" },
                        h.value.map(|v| format!(" 값 {v}")).unwrap_or_default(),
                        text_of.get(h.sid.as_str()).copied().unwrap_or("?")
                    ),
                };
                for use_local in [false, true] {
                    let (mut same, mut new_only, mut old_only) = (0, Vec::new(), Vec::new());
                    let (mut differ, mut neg_only) = (Vec::new(), Vec::new());
                    let mut both_none = 0;
                    for line in &lines {
                        let old = lookup_stat(t, line, use_local, None, None);
                        let new = lookup_stat(t, line, use_local, None, Some(&sd));
                        match (&old, &new) {
                            (None, None) => both_none += 1,
                            (Some(_), None) => old_only.push(format!("{line}\n      기존 {}", show(&old))),
                            (None, Some(_)) => new_only.push(format!("{line}\n      새로 {}", show(&new))),
                            (Some(a), Some(b)) if a == b => same += 1,
                            (Some(a), Some(b)) if a.sid == b.sid && a.local == b.local => {
                                neg_only.push(format!("{line}\n      기존 {}\n      새로 {}", show(&old), show(&new)))
                            }
                            _ => differ.push(format!("{line}\n      기존 {}\n      새로 {}", show(&old), show(&new))),
                        }
                    }
                    let _ = writeln!(
                        rep,
                        "\n-- 구역 {section}{}: 같음 {same} · 둘 다 못 찾음 {both_none} · 새로만 찾음 {} · 기존만 찾음 {} · 스탯 다름 {} · 부호·값 다름 {}",
                        if use_local { " (로컬 우선)" } else { "" },
                        new_only.len(),
                        old_only.len(),
                        differ.len(),
                        neg_only.len()
                    );
                    for (title, list, cap) in
                        [("기존만 찾음", &old_only, 400), ("스탯 다름", &differ, 400), ("부호·값 다름", &neg_only, 400), ("새로만 찾음", &new_only, 400)]
                    {
                        if list.is_empty() {
                            continue;
                        }
                        let _ = writeln!(rep, "  [{title}] (앞 {}개)", list.len().min(cap));
                        for x in list.iter().take(cap) {
                            let _ = writeln!(rep, "    {x}");
                        }
                    }
                }
            }

            // ---------- B. 아이템 단위 ----------
            if let Some(dir) = &samples {
                let mut paths: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
                paths.retain(|p| p.extension().is_some_and(|x| x == "txt") && p.file_name().unwrap().to_string_lossy().starts_with(crate::defs::game_key(game)));
                paths.sort();
                let (mut same_items, mut diff_items) = (0, 0);
                let _ = writeln!(rep, "\n== {} 아이템 단위: {}개", game.label(), paths.len());
                for path in paths {
                    let key = path.file_stem().unwrap().to_string_lossy().to_string();
                    let text = std::fs::read_to_string(&path).unwrap();
                    let old_item = crate::item::parse_with(&text, game, &Labels::default());
                    let new_item = crate::item::parse_with(&text, game, &labels);
                    let (Ok(oi), Ok(ni)) = (old_item, new_item) else {
                        let _ = writeln!(rep, "  {key}: 파싱 안 됨 (양쪽 같은지만 확인)");
                        continue;
                    };
                    let mut diffs: Vec<String> = Vec::new();
                    let summary = |it: &ParsedItem| {
                        format!(
                            "{:?} {:?}",
                            (&it.rarity, &it.name, &it.base_type, it.item_level, it.map_tier, it.gem_level, it.gem_quality, &it.mod_groups,
                             &it.implicit_mods, &it.fractured_mods, &it.enchant_mods),
                            (&it.explicit_groups, &it.merc_mods, &it.sockets, &it.prop_labels, it.phys, &it.ele, it.chaos, it.aps,
                             it.quality, it.corrupted)
                        )
                    };
                    let (so, sn) = (summary(&oi), summary(&ni));
                    if so != sn {
                        diffs.push(format!("파싱 결과 다름\n      기존 {so}\n      새로 {sn}"));
                    }
                    let mods_o: Vec<String> = mod_options_with(&defs, &oi, None).into_iter().map(|m| m.0).collect();
                    let mods_n: Vec<String> = mod_options_with(&defs, &ni, Some(&sd)).into_iter().map(|m| m.0).collect();
                    if mods_o != mods_n {
                        diffs.push(format!("옵션 목록 다름: 기존 {mods_o:?} / 새로 {mods_n:?}"));
                    }
                    let default = default_selection(&defs, &ni);
                    let with = |extra: &[String], base: &BTreeSet<String>| -> BTreeSet<String> {
                        base.iter().cloned().chain(extra.iter().cloned()).collect()
                    };
                    let mut dps: Vec<String> = dps_targets(&ni).into_iter().map(|d| d.0.to_string()).collect();
                    dps.extend(["ilvl".to_string(), "links".to_string()]);
                    let base: BTreeSet<String> = ["base".to_string()].into_iter().collect();
                    let cases: Vec<(&str, BTreeSet<String>, Variant)> = vec![
                        ("default", default.clone(), Variant::Auto),
                        ("default+mods", with(&mods_n, &default), Variant::Auto),
                        ("base+mods/global", with(&mods_n, &base), Variant::Global),
                        ("base+mods/local", with(&mods_n, &base), Variant::Local),
                        ("default+ilvl+links+dps", with(&dps, &default), Variant::Auto),
                    ];
                    for (name, sel, variant) in cases {
                        let (qo, io) = build_query_with(&defs, &oi, &sel, "securable", variant, None, None);
                        let (qn, inn) = build_query_with(&defs, &ni, &sel, "securable", variant, Some(&sd), None);
                        if qo != qn || io.criteria != inn.criteria || io.unmatched != inn.unmatched {
                            diffs.push(format!(
                                "쿼리 다름 [{name}]\n      기존 조건 {:?} 못찾음 {:?}\n      새로 조건 {:?} 못찾음 {:?}\n      기존 {}\n      새로 {}",
                                io.criteria, io.unmatched, inn.criteria, inn.unmatched, qo["query"]["stats"], qn["query"]["stats"]
                            ));
                        }
                    }
                    if diffs.is_empty() {
                        same_items += 1;
                        let _ = writeln!(rep, "  {key}: 같음");
                    } else {
                        diff_items += 1;
                        let _ = writeln!(rep, "  {key}: 다름 {}건", diffs.len());
                        for d in diffs {
                            let _ = writeln!(rep, "    {d}");
                        }
                    }
                }
                let _ = writeln!(rep, "  → 같음 {same_items} · 다름 {diff_items}");
            }
            let path = std::path::Path::new(&out_dir).join(format!("client_compare_{}.txt", crate::defs::game_key(game)));
            std::fs::write(&path, &rep).unwrap();
            // 요약만 화면에
            for l in rep.lines().filter(|l| l.starts_with("==") || l.starts_with("-- ") || l.contains("→ 같음")) {
                println!("{l}");
            }
        }
    }
}

/// 세 방식 맞대어 보기: 기존 대조 / 한글 문구 틀(지금) / 영어 대응표(+못 찾으면 한글 문구 틀).
/// EN_STATS 폴더에 글로벌 거래소 영어 사전(trade.json = POE1, trade2.json = POE2)을 둔다.
/// 결과는 CMP_DIR/en_compare_{poe1,poe2}.txt
/// `CACHE_DIR=… CMP_DIR=… EN_STATS=… SAMPLES_DIR=… POE1_GGPK=… POE2_GGPK=… cargo test --release en_vs_ko -- --ignored --nocapture`
#[cfg(test)]
mod en_compare {
    use super::*;
    use crate::cache::Cache;
    use crate::labels::Labels;
    use std::fmt::Write as _;

    /// 영어 거래소 사전 파일(받은 그대로, {"result": [...]}) → 구역별 사전
    fn en_tables(path: &std::path::Path) -> HashMap<String, StatTables> {
        let v: Value = serde_json::from_slice(&std::fs::read(path).expect("영어 사전")).unwrap();
        crate::defs::en_tables(&v["result"].to_string())
    }

    fn render(text: &str) -> String {
        let nums = ["7", "13", "21", "34", "55"];
        let mut out = String::new();
        let mut k = 0;
        for ch in text.chars() {
            if ch == '#' {
                out.push_str(nums[k.min(nums.len() - 1)]);
                k += 1;
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    #[ignore]
    fn en_vs_ko() {
        let (Ok(cache_dir), Ok(out_dir), Ok(en_dir)) =
            (std::env::var("CACHE_DIR"), std::env::var("CMP_DIR"), std::env::var("EN_STATS"))
        else {
            return;
        };
        let samples = std::env::var("SAMPLES_DIR").ok();
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        for (game, env, en_file) in [(Game::Poe1, "POE1_GGPK", "trade.json"), (Game::Poe2, "POE2_GGPK", "trade2.json")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let defs = Defs::load(None, &cache, game, None).expect("정의");
            let data = crate::client::extract(std::path::Path::new(&ggpk), game).expect("게임 데이터");
            let labels = Labels::with_client(&data.labels);
            let sd = crate::statdesc::StatDesc::new(data.stats);
            let en = en_tables(&std::path::Path::new(&en_dir).join(en_file));
            let mut rep = String::new();
            let mut lines: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            for d in sd.all() {
                for l in &d.0 {
                    let g = render(&l.0);
                    if seen.insert(g.clone()) {
                        lines.push(g);
                    }
                }
            }
            let _ = writeln!(rep, "== {} 줄 {}개", game.label(), lines.len());
            for section in ["explicit", "implicit", "enchant"] {
                let (Some(t), Some(et)) = (defs.stats.get(section), en.get(section)) else { continue };
                let text_of = |sid: &str| t.text_of.get(sid).map(String::as_str).unwrap_or("?").to_string();
                let show = |r: &Option<Hit>| match r {
                    None => "없음".to_string(),
                    Some(h) => format!(
                        "{}{}{}{} 「{}」",
                        h.sid,
                        if h.local { " 로컬" } else { "" },
                        if h.negated { " 부호반대" } else { "" },
                        h.value.map(|v| format!(" 값 {v}")).unwrap_or_default(),
                        text_of(&h.sid)
                    ),
                };
                for use_local in [false, true] {
                    // 쌍마다: 같음 · 뒤만 찾음 · 앞만 찾음 · 스탯 다름 · 로컬만 다름 · 부호·값 다름
                    let mut tallies: Vec<(&str, [usize; 6], Vec<String>)> =
                        vec![("기존→영어", [0; 6], Vec::new()), ("한글→영어", [0; 6], Vec::new())];
                    let mut en_used = 0;
                    for line in &lines {
                        let old = lookup_stat(t, line, use_local, None, None);
                        let ko = lookup_stat(t, line, use_local, None, Some(&sd));
                        let by_en = lookup_en(t, et, line, use_local, None, &sd);
                        if by_en.is_some() {
                            en_used += 1;
                        }
                        let new = by_en.or_else(|| ko.clone());
                        for (k, before) in [(0usize, &old), (1, &ko)] {
                            let slot = match (before, &new) {
                                (None, None) => continue,
                                (Some(a), Some(b)) if a == b => 0,
                                (None, Some(_)) => 1,
                                (Some(_), None) => 2,
                                (Some(a), Some(b)) if a.sid != b.sid && t.text_of.get(&a.sid) == t.text_of.get(&b.sid) => 4,
                                (Some(a), Some(b)) if a.sid != b.sid => 3,
                                _ => 5,
                            };
                            tallies[k].1[slot] += 1;
                            if slot != 0 && (k == 1 || slot != 1) {
                                let name = ["", "새로 찾음", "못 찾게 됨", "스탯 다름", "로컬·전역 다름", "부호·값 다름"][slot];
                                tallies[k].2.push(format!("[{name}] {line}\n      앞 {}\n      뒤 {}", show(before), show(&new)));
                            }
                        }
                    }
                    let _ = writeln!(rep, "\n-- 구역 {section}{} (영어로 찾은 줄 {en_used})", if use_local { " 로컬 우선" } else { "" });
                    for (name, c, list) in &tallies {
                        let _ = writeln!(
                            rep,
                            "  {name}: 같음 {} · 새로 찾음 {} · 못 찾게 됨 {} · 스탯 다름 {} · 로컬·전역 다름 {} · 부호·값 다름 {}",
                            c[0], c[1], c[2], c[3], c[4], c[5]
                        );
                        for x in list.iter().take(500) {
                            let _ = writeln!(rep, "    {x}");
                        }
                    }
                }
            }
            // 아이템 단위: 한글 문구 틀 vs 영어 대응표
            if let Some(dir) = &samples {
                let mut paths: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
                paths.retain(|p| p.extension().is_some_and(|x| x == "txt") && p.file_name().unwrap().to_string_lossy().starts_with(crate::defs::game_key(game)));
                paths.sort();
                let (mut same, mut diff) = (0, 0);
                let _ = writeln!(rep, "\n== {} 아이템 단위 (한글 문구 틀 → 영어 대응표): {}개", game.label(), paths.len());
                for path in paths {
                    let key = path.file_stem().unwrap().to_string_lossy().to_string();
                    let Ok(it) = crate::item::parse_with(&std::fs::read_to_string(&path).unwrap(), game, &labels) else { continue };
                    let mods: Vec<String> = mod_options_with(&defs, &it, Some(&sd)).into_iter().map(|m| m.0).collect();
                    let default = default_selection(&defs, &it);
                    let base: BTreeSet<String> = ["base".to_string()].into_iter().collect();
                    let mut diffs = Vec::new();
                    for (name, sel, variant) in [
                        ("default+mods", default.iter().cloned().chain(mods.iter().cloned()).collect::<BTreeSet<_>>(), Variant::Auto),
                        ("base+mods/global", base.iter().cloned().chain(mods.iter().cloned()).collect(), Variant::Global),
                        ("base+mods/local", base.iter().cloned().chain(mods.iter().cloned()).collect(), Variant::Local),
                    ] {
                        let (qa, ia) = build_query_with(&defs, &it, &sel, "securable", variant, Some(&sd), None);
                        let (qb, ib) = build_query_with(&defs, &it, &sel, "securable", variant, Some(&sd), Some(&en));
                        if qa != qb || ia.criteria != ib.criteria || ia.unmatched != ib.unmatched {
                            diffs.push(format!(
                                "[{name}]\n      한글 조건 {:?} 못찾음 {:?}\n      영어 조건 {:?} 못찾음 {:?}\n      한글 {}\n      영어 {}",
                                ia.criteria, ia.unmatched, ib.criteria, ib.unmatched, qa["query"]["stats"], qb["query"]["stats"]
                            ));
                        }
                    }
                    if diffs.is_empty() {
                        same += 1;
                        let _ = writeln!(rep, "  {key}: 같음");
                    } else {
                        diff += 1;
                        let _ = writeln!(rep, "  {key}: 다름 {}건", diffs.len());
                        for d in diffs {
                            let _ = writeln!(rep, "    {d}");
                        }
                    }
                }
                let _ = writeln!(rep, "  → 같음 {same} · 다름 {diff}");
            }
            std::fs::write(std::path::Path::new(&out_dir).join(format!("en_compare_{}.txt", crate::defs::game_key(game))), &rep).unwrap();
            for l in rep.lines().filter(|l| l.starts_with("==") || l.starts_with("-- ") || l.starts_with("  기존→") || l.starts_with("  한글→") || l.contains("→ 같음")) {
                println!("{l}");
            }
        }
    }
}

/// 아이템 글 파일로 옵션 대조·쿼리를 찍어 본다 (붙여넣은 아이템 확인용).
/// `CACHE_DIR=… EN_STATS=… POE2_GGPK=… ITEMS=a.txt;b.txt cargo test --release dump_items -- --ignored --nocapture`
#[cfg(test)]
mod dump {
    use super::*;
    use crate::cache::Cache;

    #[test]
    #[ignore]
    fn dump_items() {
        let (Ok(cache_dir), Ok(items)) = (std::env::var("CACHE_DIR"), std::env::var("ITEMS")) else { return };
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        for path in items.split(';') {
            let text = std::fs::read_to_string(path).unwrap();
            let game = if path.contains("poe2") { Game::Poe2 } else { Game::Poe1 };
            let defs = Defs::load(None, &cache, game, None).expect("정의");
            let (ggpk_env, en_file) = if game == Game::Poe2 { ("POE2_GGPK", "trade2.json") } else { ("POE1_GGPK", "trade.json") };
            let data = crate::client::extract(std::path::Path::new(&std::env::var(ggpk_env).unwrap()), game).unwrap();
            let labels = crate::labels::Labels::with_client(&data.labels);
            let mut installed = crate::labels::Labels::with_client(&data.labels); // 앱처럼 (종류 id 표 등)
            installed.item_classes = data.classes.clone();
            crate::labels::install(game, installed);
            let sd = crate::statdesc::StatDesc::new(data.stats);
            // 영어 사전: EN_STATS 폴더가 있으면 그것, 없으면 캐시의 정의에 같이 있는 것
            let en = std::env::var("EN_STATS")
                .ok()
                .map(|d| {
                    let v: Value = serde_json::from_slice(&std::fs::read(std::path::Path::new(&d).join(en_file)).unwrap()).unwrap();
                    crate::defs::en_tables(&v["result"].to_string())
                })
                ;
            let it = crate::item::parse_with(&text, game, &labels).unwrap();
            println!("\n===== {path}");
            println!("mod_groups {:?}", it.mod_groups);
            println!("explicit_groups {:?}", it.explicit_groups);
            println!("implicit {:?} fractured {:?} enchant {:?} tagged {:?}", it.implicit_mods, it.fractured_mods, it.enchant_mods, it.tagged_mods);
            println!("loose {:?}", it.loose_lines);
            println!("수치 옵션 {:?}", defence_options(&it));
            println!("경로석 보상 {:?} (등급 {:?})", map_reward_options(&defs, &it), it.map_tier);
            // 유사 옵션은 앱처럼 전역 문구 틀로 옵션을 찾는다
            if crate::statdesc::get(game).is_none() {
                let again = crate::client::extract(std::path::Path::new(&std::env::var(ggpk_env).unwrap()), game).unwrap();
                crate::statdesc::install(game, crate::statdesc::StatDesc::new(again.stats));
            }
            println!("유사 옵션 {:?}", pseudo_totals(&defs, &it).iter().map(|(i, t)| crate::pseudo::RULES[*i].label(*t)).collect::<Vec<_>>());
            let mods = mod_options_with(&defs, &it, Some(&sd));
            for m in &mods {
                println!("  옵션 {} 「{}」 {}{}", m.0, m.1, m.3, if m.2 { " ✔기본 체크" } else { "" });
            }
            let sel: BTreeSet<String> =
                default_selection(&defs, &it).into_iter().chain(mods.iter().map(|m| m.0.clone())).chain(map_reward_options(&defs, &it).into_iter().map(|m| m.0)).collect();
            let (q, info) = build_query_with(&defs, &it, &sel, "securable", Variant::Auto, Some(&sd), en.as_ref().or(Some(&defs.en_stats)));
            println!("조건 {:?}\n못찾음 {:?}\n국제 사전에만 {:?}\nstats {}\nfilters {}", info.criteria, info.unmatched, info.intl_only, q["query"]["stats"], q["query"]["filters"]);
            // 합쳐지는 옵션 줄 (앱의 옵션 목록 그대로): 합계 줄만 / 접사 줄과 함께 고른 조건
            for m in mod_options(&defs, &it).iter().filter(|m| m.3 == "pseudo") {
                let only: BTreeSet<String> = default_selection(&defs, &it).into_iter().chain([m.0.clone()]).collect();
                let (q1, i1) = build_query(&defs, &it, &only, "securable", Variant::Auto);
                println!("  유사 줄 {} 「{}」 {:?} {}", m.0, m.1, i1.criteria, q1["query"]["stats"]);
            }
            for m in mod_options(&defs, &it).iter().filter(|m| m.3 == "sum") {
                println!("  합계 줄 {} 「{}」", m.0, m.1);
                let only: BTreeSet<String> = default_selection(&defs, &it).into_iter().chain([m.0.clone()]).collect();
                let (q1, i1) = build_query(&defs, &it, &only, "securable", Variant::Auto);
                let mut both = sel.clone();
                both.insert(m.0.clone());
                let (_, i2) = build_query(&defs, &it, &both, "securable", Variant::Auto);
                println!("    합계만 {:?} {}\n    접사 줄과 함께 {:?}", i1.criteria, q1["query"]["stats"], i2.criteria);
            }
            // 옵션 창 조건 칸 (DIRS=1이면 방향을 하나씩 돌려 본 쿼리도). 실제 앱처럼 전역 문구 틀로
            if std::env::var("DIRS").is_ok() {
                let again = crate::client::extract(std::path::Path::new(&std::env::var(ggpk_env).unwrap()), game).unwrap();
                crate::statdesc::install(game, crate::statdesc::StatDesc::new(again.stats));
                let mut conds: Vec<_> = mod_conditions(&defs, &it).into_iter().collect();
                conds.sort_by(|a, b| a.0.cmp(&b.0));
                for (k, c) in conds {
                    let label = mods.iter().find(|m| m.0 == k).map(|m| m.1.replace('\n', " / ")).unwrap_or_default();
                    let mut line =
                        format!("  조건 칸 {k} 「{label}」 → {} {} (↑ {} / ↓ {}, 기억 {})", if c.dir == Dir::Down { &c.nums.1 } else { &c.nums.0 }, c.dir.arrow(), c.nums.0, c.nums.1, c.mem.0);
                    for nd in [Dir::Up, Dir::Down, Dir::Any] {
                        let sel: BTreeSet<String> = [k.clone(), dir_key(&k, nd)].into_iter().collect();
                        let (q, _) = build_query(&defs, &it, &sel, "securable", Variant::Auto);
                        let g = &q["query"]["stats"][0]["filters"][0];
                        line += &format!(" | {} {}", nd.arrow(), if g["value"].is_null() { "값 없음".to_string() } else { g["value"].to_string() });
                    }
                    println!("{line}");
                }
            }
        }
    }
}

/// 방어 수치 20퀄 환산 (실검색으로 확인한 규칙: 단순 곱셈, POE2 타락은 그대로)
#[cfg(test)]
mod defence {
    use super::*;

    fn chest(game: Game, quality: &str, corrupted: bool) -> ParsedItem {
        let text = format!(
            "아이템 종류: 갑옷\n아이템 희귀도: 희귀\n시험\n우수한 고리 갑옷\n--------\n퀄리티: {quality} (augmented)\n방어도: 808 (augmented)\n에너지 보호막: 163 (augmented)\n--------\n아이템 레벨: 84\n--------\n{{ 접두어 속성 부여 \"시험\" (등급: 1) }}\n방어도 및 에너지 보호막 40(39-42)% 증가\n{}",
            if corrupted { "--------\n타락\n" } else { "" }
        );
        crate::item::parse(&text, game).unwrap()
    }

    #[test]
    fn q20_defences() {
        let it = chest(Game::Poe1, "+5%", false);
        assert_eq!((it.armour, it.energy_shield, it.evasion), (Some(808.0), Some(163.0), None));
        // 808 × 120/105 = 923.4, 163 × 120/105 = 186.3 — 로컬 40% 증가는 따지지 않는다
        assert_eq!(defence_targets(&it), vec![("ar", "방어도", 923.0, true), ("es", "에너지 보호막", 186.0, true)]);
        // POE1 타락도 환산, POE2 타락은 그대로, 20퀄 이상은 그대로
        assert_eq!(defence_targets(&chest(Game::Poe1, "+5%", true))[0].2, 923.0);
        assert_eq!(defence_targets(&chest(Game::Poe2, "+5%", true))[0], ("ar", "방어도", 808.0, false));
        assert_eq!(defence_targets(&chest(Game::Poe1, "+20%", false))[0], ("ar", "방어도", 808.0, false));
        // 쿼리: POE1 armour_filters, POE2 equipment_filters
        let defs_less = |game| {
            let it = chest(game, "+5%", false);
            let sel: BTreeSet<String> = ["ar".to_string()].into_iter().collect();
            let mut filters = Map::new();
            for (key, _, value, _) in defence_targets(&it) {
                if sel.contains(key) {
                    set_filter(&mut filters, defence_group(game), key, json!({"min": value}));
                }
            }
            Value::Object(filters)
        };
        assert_eq!(defs_less(Game::Poe1), json!({"armour_filters": {"filters": {"ar": {"min": 923.0}}}}));
        assert_eq!(defs_less(Game::Poe2), json!({"equipment_filters": {"filters": {"ar": {"min": 923.0}}}}));
    }

    /// POE2 셉터 정신력: 속성 줄 최종값 그대로 (퀄리티 환산 없음) → equipment_filters.spirit
    #[test]
    fn sceptre_spirit() {
        let text = "아이템 종류: 셉터
아이템 희귀도: 희귀
시험
성소 셉터
--------
퀄리티: +5% (augmented)
정신력: 161 (augmented)
--------
아이템 레벨: 80
--------
정신력 61% 증가
마나 최대치 +20
";
        let it = crate::item::parse(text, Game::Poe2).unwrap();
        assert_eq!(it.spirit, Some(161.0));
        assert_eq!(defence_targets(&it), vec![("spirit", "정신력", 161.0, false)]);
        assert_eq!(defence_options(&it)[0].1, "정신력 161+");
        let mut filters = Map::new();
        for (key, _, value, _) in defence_targets(&it) {
            set_filter(&mut filters, defence_group(Game::Poe2), key, json!({"min": value}));
        }
        assert_eq!(Value::Object(filters), json!({"equipment_filters": {"filters": {"spirit": {"min": 161.0}}}}));
    }
}

/// 전수 점검 (표본 없이 신규 콘텐츠가 빠지는지 미리 보기). 결과는 CMP_DIR/coverage_{poe1,poe2}.txt
/// 1) 게임 데이터 문구 틀의 모든 한글 문장(숫자를 넣은 것)을 앱의 대조에 넣어, 거래소 구역마다 한 번도 닿지 않은 옵션
/// 2) 게임 데이터의 아이템 종류 표 → 거래소 카테고리
/// `CACHE_DIR=… CMP_DIR=… POE1_GGPK=… POE2_GGPK=… [ONLINE=1] cargo test --release coverage -- --ignored --nocapture`
/// ONLINE이면 하루 지난 거래소 정의를 새로 받는다 (CACHE_DIR은 복사본으로)
#[cfg(test)]
mod coverage {
    use super::*;
    use crate::cache::Cache;
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    fn render(text: &str) -> String {
        let nums = ["7", "13", "21", "34", "55"];
        let mut out = String::new();
        let mut k = 0;
        for ch in text.chars() {
            if ch == '#' {
                out.push_str(nums[k.min(nums.len() - 1)]);
                k += 1;
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    #[ignore]
    fn coverage() {
        let (Ok(cache_dir), Ok(out_dir)) = (std::env::var("CACHE_DIR"), std::env::var("CMP_DIR")) else { return };
        let http = std::env::var("ONLINE").is_ok().then(|| Http::new().unwrap());
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        for (game, env) in [(Game::Poe1, "POE1_GGPK"), (Game::Poe2, "POE2_GGPK")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let ggpk = std::path::Path::new(&ggpk);
            let defs = Defs::load(http.as_ref(), &cache, game, None).expect("정의");
            let data = crate::client::extract(ggpk, game).expect("게임 데이터");
            let sd = crate::statdesc::StatDesc::new(data.stats);
            let mut rep = String::new();

            // ---------- 1) 옵션 ----------
            let mut lines: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            let mut en_lines: HashSet<String> = HashSet::new();
            for d in sd.all() {
                for l in &d.0 {
                    let g = render(&l.0);
                    if seen.insert(g.clone()) {
                        lines.push(g);
                    }
                }
                for l in &d.2 {
                    en_lines.insert(loose_nums(&l.0));
                }
            }
            let _ = writeln!(rep, "== {} 옵션: 게임 문장 {}개, 영어 사전 {}", game.label(), lines.len(), if defs.en_stats.is_empty() { "없음" } else { "있음" });
            let mut sections: Vec<&String> = defs.stats.keys().collect();
            sections.sort();
            let mut summary = Vec::new();
            for section in sections {
                let t = &defs.stats[section];
                let et = defs.en_stats.get(section);
                let mut reached: HashSet<String> = HashSet::new();
                for line in &lines {
                    for use_local in [false, true] {
                        let h = et
                            .and_then(|et| lookup_en(t, et, line, use_local, None, &sd))
                            .or_else(|| lookup_stat(t, line, use_local, None, Some(&sd)));
                        if let Some(h) = h {
                            reached.insert(h.sid);
                        }
                    }
                }
                let reached_text: HashSet<&str> = reached.iter().filter_map(|s| t.text_of.get(s).map(String::as_str)).collect();
                // 거래소에 영어 문구가 같은 번호가 둘 있기도 하다 (effect_·indexable_ 따위 — 한글 번역만 조금 다르다)
                let reached_en: HashSet<&str> =
                    reached.iter().filter_map(|s| et.and_then(|et| et.text_of.get(s)).map(String::as_str)).collect();
                let mut ids: Vec<(&String, &String)> = t.text_of.iter().collect();
                ids.sort();
                // 원인별: 같은 문구 다른 번호로 닿음 / 선택지형(id|N) / 영어 사전에 없음 / 게임에 영어 문장 있음(대조 실패) / 게임 문구 틀에 없음
                let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
                let mut options_total = 0;
                for (sid, text) in &ids {
                    if sid.contains('|') {
                        options_total += 1;
                    }
                    if reached.contains(*sid) {
                        continue;
                    }
                    let en_text = et.and_then(|et| et.text_of.get(*sid));
                    // 게임 문구 틀에 없는 옵션: 복사한 줄이 거래소 한글 문구와 같으면 그대로 이어진다 → 거래소 문구에 수를 넣어 한 번 더
                    let direct = || {
                        let g = render(text);
                        [false, true].iter().any(|&local| {
                            lookup_stat(t, &g, local, None, Some(&sd))
                                .is_some_and(|h| h.sid == **sid || t.text_of.get(&h.sid).is_some_and(|x| x == *text))
                        })
                    };
                    let why = if sid.contains('|') {
                        // 선택지형은 문구에 수가 없다 (할당 반발, 군 주얼 인챈트 …) — 거래소 문구 그대로 넣어 본다
                        if direct() { "a 선택지형(id|N) — 거래소 문구 그대로면 닿음" } else { "a2 선택지형(id|N) — 안 닿음" }
                    } else if reached_text.contains(text.as_str()) {
                        "b 같은 한글 문구의 다른 번호로 닿음"
                    } else if en_text.is_some_and(|e| reached_en.contains(e.as_str())) {
                        "b2 같은 영어 문구의 다른 번호로 닿음"
                    } else if en_text.is_none() {
                        "e 영어 사전에 없음"
                    } else if en_lines.contains(&loose_nums(en_text.unwrap())) {
                        "c 게임에 영어 문장 있음 (대조 실패)"
                    } else if direct() {
                        "d 게임 문구 틀에 없음 — 거래소 문구 그대로면 닿음"
                    } else {
                        "f 게임 문구 틀에 없음 — 거래소 문구 그대로도 안 닿음"
                    };
                    by.entry(why).or_default().push(format!("{sid}  「{text}」  en「{}」", en_text.map(String::as_str).unwrap_or("-")));
                }
                let total = ids.len();
                let miss: usize = by.values().map(Vec::len).sum();
                summary.push(format!(
                    "  {section}: 전체 {total} (선택지형 {options_total}) · 닿음 {} · 못 닿음 {miss} [{}]",
                    total - miss,
                    by.iter().map(|(k, v)| format!("{} {}", k.split_once(' ').map_or(*k, |x| x.1), v.len())).collect::<Vec<_>>().join(", ")
                ));
                let _ = writeln!(rep, "\n-- 구역 {section}");
                for (why, list) in &by {
                    let _ = writeln!(rep, "  [{}] {}개", why.split_once(' ').map_or(*why, |x| x.1), list.len());
                    for x in list.iter().take(400) {
                        let _ = writeln!(rep, "    {x}");
                    }
                }
            }
            let _ = writeln!(rep, "\n== 구역 요약");
            for x in &summary {
                let _ = writeln!(rep, "{x}");
            }

            // ---------- 2) 아이템 종류 ----------
            let classes = crate::client::table_pairs(ggpk, game, "itemclasses.datc64").expect("아이템 종류 표");
            let _ = writeln!(rep, "\n== {} 아이템 종류 {}개 → 거래소 카테고리", game.label(), classes.len());
            let (mut ok, mut none) = (0, Vec::new());
            for (id, ko) in &classes {
                match category_of(&defs, ko) {
                    Some((cid, name)) => {
                        ok += 1;
                        let _ = writeln!(rep, "  {id} 「{ko}」 → {cid} ({name})");
                    }
                    None => match category_by_class_id(&defs, id).filter(|_| !ko.is_empty()) {
                        Some((cid, name)) => {
                            ok += 1;
                            let _ = writeln!(rep, "  {id} 「{ko}」 → {cid} ({name})  ← 영어 id로");
                        }
                        None => none.push(format!("{id} 「{ko}」")),
                    },
                }
            }
            let _ = writeln!(rep, "  → 이어짐 {ok} · 못 이음 {}", none.len());
            for x in &none {
                let _ = writeln!(rep, "  [못 이음] {x}");
            }

            std::fs::write(std::path::Path::new(&out_dir).join(format!("coverage_{}.txt", crate::defs::game_key(game))), &rep).unwrap();
            for l in rep.lines().filter(|l| l.starts_with("==") || l.starts_with("  ") && l.contains("전체 ") || l.contains("→ 이어짐")) {
                println!("{l}");
            }
        }
    }
}

/// 줄 하나가 어떻게 이어지는지 단계별로 찍는다 (잘못된 연결 추적용)
/// `CACHE_DIR=… POE2_GGPK=… GAME=poe2 SECTION=explicit LINE='경험치 획득 5% 증가' cargo test --profile fast why_line -- --ignored --nocapture`
/// (영어 사전은 캐시의 정의에 같이 있다)
#[cfg(test)]
mod why {
    use super::*;
    use crate::cache::Cache;

    #[test]
    #[ignore]
    fn why_line() {
        let (Ok(cache_dir), Ok(line)) = (std::env::var("CACHE_DIR"), std::env::var("LINE")) else { return };
        let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
        let section = std::env::var("SECTION").unwrap_or_else(|_| "explicit".into());
        let ggpk_env = if game == Game::Poe2 { "POE2_GGPK" } else { "POE1_GGPK" };
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        let defs = Defs::load(None, &cache, game, None).unwrap();
        let sd = crate::statdesc::StatDesc::new(crate::client::extract(std::path::Path::new(&std::env::var(ggpk_env).unwrap()), game).unwrap().stats);
        let t = &defs.stats[&section];
        let et = &defs.en_stats[&section];
        println!("줄 「{line}」 구역 {section}");
        println!("글자 그대로: {:?}", lookup_exact(t, &line, false, None));
        for (c, neg, val) in sd.candidates(&strip_ranges(&line)) {
            println!("문구 틀 후보 「{c}」 neg {neg} val {val:?} 겹침 {} 한국 사전 {:?}", t.dup.contains(&c), lookup_exact(t, &c, false, None));
        }
        for (d, k) in sd.matches(&strip_ranges(&line)) {
            let desc = sd.desc(d);
            println!("항목 {d} 문장 {k} local {} n {} 영어 {:?}", desc.4, desc.5, desc.2.iter().map(|l| (&l.0, l.1, &l.4)).collect::<Vec<_>>());
            println!("  한글 {:?}", desc.0.iter().map(|l| (&l.0, l.1, &l.4)).collect::<Vec<_>>());
            for e in &desc.2 {
                println!("  영어 「{}」 → raw {:?} norm {:?} local {:?}", e.0, et.raw.get(&e.0), et.norm.get(&norm_nums(&e.0)), et.local.get(&e.0));
            }
        }
        println!("영어 대응표 결과: {:?}", lookup_en(t, et, &line, false, None, &sd));
        println!("한글 문구 틀 결과: {:?}", lookup_stat(t, &line, false, None, Some(&sd)));
    }
}

/// 실제 거래소: 번호마다 매물 몇 개를 받아 그 번호가 붙은 문장·아이템 종류를 본다 (겹치는 번호 짝의 정답 확인)
/// `LIVE_IDS='explicit.stat_57434274;explicit.stat_3666934677' GAME=poe2 [GAP=8] cargo test --release live_ids -- --ignored --nocapture`
/// 새 리그 비교(data_diff)가 남긴 new_ids_{게임}.txt를 그대로 넣으면 된다. 간격을 줄이면 거래소가 30분 막는다
#[cfg(test)]
mod live_ids {
    use super::*;

    #[test]
    #[ignore]
    fn live_ids() {
        let Ok(ids) = std::env::var("LIVE_IDS") else { return };
        let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
        let api = if game == Game::Poe1 { "trade" } else { "trade2" };
        let http = Http::new().unwrap();
        let leagues = http.trade_get(&format!("/api/{api}/data/leagues")).expect("리그 목록");
        let league = leagues["result"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["id"].as_str())
            .find(|l| !l.contains("Standard") && !l.starts_with("HC") && !l.contains("Hardcore"))
            .unwrap()
            .to_string();
        let gap = std::time::Duration::from_secs(std::env::var("GAP").ok().and_then(|g| g.parse().ok()).unwrap_or(8));
        for sid in ids.split(';').filter(|s| !s.is_empty()) {
            let q = json!({"query": {"status": {"option": "any"}, "stats": [{"type": "and", "filters": [{"id": sid}]}]}, "sort": {"price": "asc"}});
            std::thread::sleep(gap);
            let (qid, got, total) = match search(&http, game, &league, &q) {
                Ok(r) => r,
                Err(e) => {
                    println!("{sid}: 오류 {e}");
                    continue;
                }
            };
            println!("== {sid}: 매물 {total}개");
            let got: Vec<String> = got.into_iter().take(5).collect();
            if got.is_empty() {
                continue;
            }
            std::thread::sleep(gap);
            let path = if game == Game::Poe1 {
                format!("/api/trade/fetch/{}?query={qid}", got.join(","))
            } else {
                let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "&realm=poe2" } else { "" };
                format!("/api/trade2/fetch/{}?query={qid}{realm}", got.join(","))
            };
            let data = http.trade_get(&path).expect("매물");
            let (sec, bare) = sid.split_once('.').unwrap_or(("explicit", sid));
            for row in data["result"].as_array().into_iter().flatten() {
                let it = &row["item"];
                let mods = it[format!("{sec}Mods")].as_array().cloned().unwrap_or_default();
                let idx: Vec<usize> = it["extended"]["hashes"][sec]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|h| h[0].as_str().is_some_and(|s| s.ends_with(bare)))
                    .flat_map(|h| h[1].as_array().cloned().unwrap_or_default())
                    .filter_map(|i| i.as_u64().map(|i| i as usize))
                    .collect();
                let text: Vec<String> = idx
                    .iter()
                    .filter_map(|&i| mods.get(i))
                    .map(|m| m.as_str().map(str::to_string).or_else(|| m["description"].as_str().map(str::to_string)).unwrap_or_default())
                    .collect();
                println!("  {} ({}) → {:?}", it["typeLine"], it["baseType"], text);
            }
        }
    }
}

/// 새 리그·패치 전후 데이터 비교 (search/data_diff.rs)
#[cfg(test)]
mod data_diff;

/// 모든 아이템 검색 점검 — 거래소 아이템·화폐 목록 전부를 앱 흐름에 넣어 본다, 네트워크 안 씀 (search/all_items.rs)
#[cfg(test)]
mod all_items;

/// 실제 거래소: 유사 옵션 규칙표(pseudo.rs)가 거래소 계산과 맞는지 확인한다.
/// 카카오 거래소는 매물에 유사 합계를 주지 않아서, 검색을 판정 기준으로 쓴다: 유사 조건을 최소=최대=X로 걸면
/// 나오는 매물은 모두 거래소 계산으로 정확히 X다 → 그 매물의 모든 구역 옵션으로 규칙표 합계를 내 X와 비교.
/// `GAME=poe1 [ONLY=life,mana] [GAP=8] [LEAGUE=Standard] cargo test --profile fast live_pseudo -- --ignored --nocapture`
/// 요청 간격(GAP 초)을 줄이면 거래소가 30분 막는다 (3초 간격으로 40번쯤 보내니 429)
#[cfg(test)]
mod live_pseudo {
    use super::*;

    /// 옵션 줄 첫 수 (부호 포함)
    fn first_num(s: &str) -> Option<f64> {
        let b = s.as_bytes();
        let i = b.iter().position(|c| c.is_ascii_digit())?;
        let mut j = i;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
            j += 1;
        }
        let v: f64 = s[i..j].parse().ok()?;
        Some(if i > 0 && b[i - 1] == b'-' { -v } else { v })
    }

    /// 유사 옵션마다 확인할 값들
    fn values(id: &str) -> &'static [f64] {
        let tail = id.trim_start_matches("pseudo.pseudo_");
        match tail {
            
            "total_elemental_resistance" => &[60.0, 95.0, 130.0, 170.0],
            "total_life" => &[60.0, 90.0, 120.0],
            "total_mana" => &[50.0, 75.0],
            "increased_spell_damage" => &[40.0, 70.0, 100.0],
            _ => &[40.0, 80.0],
        }
    }

    #[test]
    #[ignore]
    fn live_pseudo() {
        let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
        let only = std::env::var("ONLY").unwrap_or_default();
        let api = if game == Game::Poe1 { "trade" } else { "trade2" };
        let http = Http::new().unwrap();
        // LEAGUE로 정할 수 있다 (시즌 리그가 없을 때 Standard)
        let league = std::env::var("LEAGUE").unwrap_or_else(|_| {
            let leagues = http.trade_get(&format!("/api/{api}/data/leagues")).expect("리그 목록");
            leagues["result"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["id"].as_str())
                .find(|l| !l.contains("Standard") && !l.starts_with("HC") && !l.contains("Hardcore"))
                .expect("시즌 리그 없음 — LEAGUE=Standard")
                .to_string()
        });
        println!("리그 {league}");
        let (mut ok_all, mut bad_all) = (0, 0);
        let gap = std::time::Duration::from_secs(std::env::var("GAP").ok().and_then(|g| g.parse().ok()).unwrap_or(8));
        for rule in crate::pseudo::RULES.iter().filter(|r| (r.poe2 || game == Game::Poe1) && only.split(',').any(|o| r.id.contains(o))) {
            let (mut ok, mut bad) = (0, 0);
            for &x in values(rule.id) {
                let q = json!({"query": {"status": {"option": "any"}, "stats": [{"type": "and", "filters": [{"id": rule.id, "value": {"min": x, "max": x}}]}]}, "sort": {"price": "asc"}});
                std::thread::sleep(gap);
                let (qid, got, total) = match search(&http, game, &league, &q) {
                    Ok(r) => r,
                    Err(e) => {
                        println!("{} = {x}: 검색 오류 {e}", rule.id);
                        continue;
                    }
                };
                let got: Vec<String> = got.into_iter().take(10).collect();
                if got.is_empty() {
                    println!("{} = {x}: 매물 없음", rule.id);
                    continue;
                }
                std::thread::sleep(gap);
                let path = if game == Game::Poe1 {
                    format!("/api/trade/fetch/{}?query={qid}", got.join(","))
                } else {
                    let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "&realm=poe2" } else { "" };
                    format!("/api/trade2/fetch/{}?query={qid}{realm}", got.join(","))
                };
                let data = match http.trade_get(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        println!("{} = {x}: 매물 오류 {e}", rule.id);
                        continue;
                    }
                };
                let mut line_ok = 0;
                for row in data["result"].as_array().into_iter().flatten() {
                    let it = &row["item"];
                    // 모든 구역 (…Mods): 스탯 번호 → 값 합
                    let mut vals: HashMap<String, f64> = HashMap::new();
                    let mut lines = Vec::new();
                    for (k, mods) in it.as_object().into_iter().flatten() {
                        if !k.ends_with("Mods") {
                            continue;
                        }
                        for m in mods.as_array().into_iter().flatten() {
                            let (Some(h), Some(t)) = (m["hash"].as_str(), m["description"].as_str()) else { continue };
                            let bare = h.rsplit('.').next().unwrap_or(h);
                            lines.push(format!("{h} 「{t}」"));
                            if let Some(v) = first_num(t) {
                                *vals.entry(bare.to_string()).or_default() += v;
                            }
                        }
                    }
                    let mine = crate::pseudo::total(rule, game == Game::Poe1, |s| vals.get(s).copied()).unwrap_or(0.0);
                    if (mine - x).abs() < 0.51 {
                        ok += 1;
                        line_ok += 1;
                    } else {
                        bad += 1;
                        println!("  ✗ {} — 거래소 {x}, 규칙표 {mine}", it["typeLine"]);
                        for l in &lines {
                            println!("      {l}");
                        }
                    }
                }
                println!("  {} = {x}: 매물 {total}개 중 10개 확인, 맞음 {line_ok}", rule.id);
            }
            println!("== {} 맞음 {ok} 틀림 {bad}", rule.id);
            ok_all += ok;
            bad_all += bad;
        }
        println!("전체 맞음 {ok_all} 틀림 {bad_all}");
    }
}

/// 실제 거래소: 쿼리 JSON을 그대로 보내 매물 수를 본다 (';;'로 여러 개)
/// `LIVE_QUERY='{"query":…};;{…}' GAME=poe2 [LEAGUE=Standard] [FETCH=5] cargo test --release live_query -- --ignored --nocapture`
/// FETCH=n이면 앞 n개 매물의 속성 줄과 옵션도 보여 준다 (검색과 가져오기 사이 8초)
#[cfg(test)]
mod live_query {
    use super::*;

    static DUMPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    #[ignore]
    fn live_query() {
        let Ok(qs) = std::env::var("LIVE_QUERY") else { return };
        let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
        let api = if game == Game::Poe1 { "trade" } else { "trade2" };
        let http = Http::new().unwrap();
        let league = std::env::var("LEAGUE").unwrap_or_else(|_| {
            let leagues = http.trade_get(&format!("/api/{api}/data/leagues")).expect("리그 목록");
            leagues["result"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["id"].as_str())
                .find(|l| !l.contains("Standard") && !l.starts_with("HC") && !l.contains("Hardcore"))
                .expect("시즌 리그 없음 — LEAGUE=Standard")
                .to_string()
        });
        let fetch: usize = std::env::var("FETCH").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
        let gap = std::time::Duration::from_secs(8);
        for q in qs.split(";;") {
            let v: Value = serde_json::from_str(q).expect("쿼리 JSON");
            std::thread::sleep(gap);
            let (qid, got) = match search(&http, game, &league, &v) {
                Ok((qid, got, total)) => {
                    println!("{total}개 ← {}", &q[..q.len().min(160)]);
                    (qid, got)
                }
                Err(e) => {
                    println!("오류 {e} ← {}", &q[..q.len().min(160)]);
                    continue;
                }
            };
            let got: Vec<String> = got.into_iter().take(fetch.min(10)).collect();
            if got.is_empty() {
                continue;
            }
            std::thread::sleep(gap);
            let path = if game == Game::Poe1 {
                format!("/api/trade/fetch/{}?query={qid}", got.join(","))
            } else {
                let realm = if POE2_REALM.load(Ordering::Relaxed) == 1 { "&realm=poe2" } else { "" };
                format!("/api/trade2/fetch/{}?query={qid}{realm}", got.join(","))
            };
            let data = match http.trade_get(&path) {
                Ok(d) => d,
                Err(e) => {
                    println!("  매물 오류 {e}");
                    continue;
                }
            };
            // DUMP=파일: 받은 매물 원본을 그대로 남긴다 (여러 검색이면 뒤에 번호)
            if let Ok(p) = std::env::var("DUMP") {
                let n = DUMPED.fetch_add(1, Ordering::Relaxed);
                let _ = std::fs::write(format!("{p}.{n}.json"), serde_json::to_string_pretty(&data).unwrap());
            }
            for row in data["result"].as_array().into_iter().flatten() {
                let it = &row["item"];
                println!("  ■ {} {}", it["name"].as_str().unwrap_or(""), it["typeLine"].as_str().unwrap_or(""));
                for p in it["properties"].as_array().into_iter().flatten() {
                    println!("      속성 {} {}", p["name"], p["values"]);
                }
                for (k, mods) in it.as_object().into_iter().flatten() {
                    if !k.ends_with("Mods") {
                        continue;
                    }
                    for m in mods.as_array().into_iter().flatten() {
                        println!("      {k} {} 「{}」", m["hash"].as_str().unwrap_or(""), m["description"].as_str().unwrap_or(m.as_str().unwrap_or("")));
                    }
                }
            }
        }
    }
}

/// 계산한 번호(새) vs 지금 방식(영어 대응표 → 한글 문구 틀·기존 대조). 문구 틀 모든 문장 × 구역 × 로컬 여부.
/// 결과는 CMP_DIR/calc_compare_{poe1,poe2}.txt
/// `CACHE_DIR=… CMP_DIR=… EN_STATS=… POE1_GGPK=… POE2_GGPK=… cargo test --release calc_vs_now -- --ignored --nocapture`
#[cfg(test)]
mod calc_compare {
    use super::*;
    use crate::cache::Cache;
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    fn render(text: &str) -> String {
        let nums = ["7", "13", "21", "34", "55"];
        let mut out = String::new();
        let mut k = 0;
        for ch in text.chars() {
            if ch == '#' {
                out.push_str(nums[k.min(nums.len() - 1)]);
                k += 1;
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    #[ignore]
    fn calc_vs_now() {
        let (Ok(cache_dir), Ok(out_dir), Ok(en_dir)) = (std::env::var("CACHE_DIR"), std::env::var("CMP_DIR"), std::env::var("EN_STATS")) else {
            return;
        };
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        for (game, env, en_file) in [(Game::Poe1, "POE1_GGPK", "trade.json"), (Game::Poe2, "POE2_GGPK", "trade2.json")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let defs = Defs::load(None, &cache, game, None).expect("정의");
            let sd = crate::statdesc::StatDesc::new(crate::client::extract(std::path::Path::new(&ggpk), game).unwrap().stats);
            let v: Value = serde_json::from_slice(&std::fs::read(std::path::Path::new(&en_dir).join(en_file)).unwrap()).unwrap();
            let en = crate::defs::en_tables(&v["result"].to_string());
            let mut lines: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            for d in sd.all() {
                for l in &d.0 {
                    let g = render(&l.0);
                    if seen.insert(g.clone()) {
                        lines.push(g);
                    }
                }
            }
            let mut rep = String::new();
            let _ = writeln!(rep, "== {} 줄 {}개", game.label(), lines.len());
            for section in ["explicit", "implicit", "enchant", "fractured", "crafted", "rune", "desecrated"] {
                let Some(t) = defs.stats.get(section) else { continue };
                let et = en.get(section);
                let ko = |s: &str| t.text_of.get(s).cloned().unwrap_or_else(|| "?".into());
                let ent = |s: &str| et.and_then(|e| e.text_of.get(s)).cloned().unwrap_or_else(|| "-".into());
                for use_local in [false, true] {
                    let mut c: BTreeMap<&str, usize> = BTreeMap::new();
                    let mut list: BTreeMap<&str, Vec<String>> = BTreeMap::new();
                    for line in &lines {
                        let now = et
                            .and_then(|et| lookup_en(t, et, line, use_local, None, &sd))
                            .or_else(|| lookup_stat(t, line, use_local, None, Some(&sd)));
                        let calc = lookup_calc(t, line, use_local, None, &sd, None);
                        let new = combine_hits(calc, now.clone());
                        let kind = match (&now, &new) {
                            (None, None) => continue,
                            (Some(a), Some(b)) if a.sid == b.sid && a.negated == b.negated && a.value == b.value && b.alts.is_empty() => "같음",
                            (None, Some(b)) if !b.alts.is_empty() => "새로 찾음 (하나라도 묶음)",
                            (None, Some(_)) => "새로 찾음",
                            (Some(_), None) => "못 찾게 됨",
                            (Some(a), Some(b)) if a.sid == b.sid && !b.alts.is_empty() => "같은 번호 + 다른 후보 묶음",
                            (Some(a), Some(b)) if b.alts.iter().any(|x| x.0 == a.sid) => "지금 번호가 후보 묶음 안",
                            (Some(a), Some(b)) if a.sid != b.sid => "번호 다름",
                            _ => "부호·값 다름",
                        };
                        *c.entry(kind).or_default() += 1;
                        if kind != "같음" {
                            let show = |h: &Option<Hit>| match h {
                                None => "없음".to_string(),
                                Some(h) => format!(
                                    "{}{}{} 「{}」 en「{}」{}",
                                    h.sid,
                                    if h.negated { " 부호반대" } else { "" },
                                    h.value.map(|v| format!(" 값 {v}")).unwrap_or_default(),
                                    ko(&h.sid),
                                    ent(&h.sid),
                                    if h.alts.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" + 후보 {}", h.alts.iter().map(|a| format!("{}{} en「{}」", a.0, if a.1 { " 부호반대" } else { "" }, ent(&a.0))).collect::<Vec<_>>().join(", "))
                                    }
                                ),
                            };
                            list.entry(kind).or_default().push(format!("{line}\n        지금 {}\n        계산 {}", show(&now), show(&new)));
                        }
                    }
                    let _ = writeln!(rep, "\n-- {section}{}: {}", if use_local { " 로컬 우선" } else { "" }, c.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(" · "));
                    for (k, l) in &list {
                        let _ = writeln!(rep, "   [{k}] {}개", l.len());
                        for x in l.iter().take(300) {
                            let _ = writeln!(rep, "      {x}");
                        }
                    }
                }
            }
            std::fs::write(std::path::Path::new(&out_dir).join(format!("calc_compare_{}.txt", crate::defs::game_key(game))), &rep).unwrap();
            for l in rep.lines().filter(|l| l.starts_with("==") || l.starts_with("-- ")) {
                println!("{l}");
            }
        }
    }
}

/// 성능 재기: 게임 파일에서 뽑기 / 캐시 읽기 / 대조 색인 / 아이템당 검색 조건 만들기
/// `PERF_CACHE=<빈 폴더> CACHE_DIR=… EN_STATS=… SAMPLES_DIR=… POE1_GGPK=… POE2_GGPK=… cargo test --release perf_measure -- --ignored --nocapture`
#[cfg(test)]
mod perf {
    use super::*;
    use crate::cache::Cache;
    use std::time::Instant;

    #[test]
    #[ignore]
    fn perf_measure() {
        let (Ok(perf_dir), Ok(cache_dir), Ok(samples)) = (std::env::var("PERF_CACHE"), std::env::var("CACHE_DIR"), std::env::var("SAMPLES_DIR")) else {
            return;
        };
        let pc = Cache::new(std::path::PathBuf::from(&perf_dir));
        let dc = Cache::new(std::path::PathBuf::from(cache_dir));
        for (game, env, key) in [(Game::Poe1, "POE1_GGPK", "poe1"), (Game::Poe2, "POE2_GGPK", "poe2")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let ggpk = std::path::PathBuf::from(ggpk);
            let t = Instant::now();
            let data = crate::client::rebuild(&pc, game, &ggpk).expect("뽑기");
            let extract = t.elapsed();
            drop(data);
            let t = Instant::now();
            let data = match crate::client::lookup(&pc, game, ggpk.parent()) {
                crate::client::Lookup::Fresh(d, _) => d,
                _ => panic!("캐시가 신선하지 않음"),
            };
            let read = t.elapsed();
            let n = data.stats.len();
            let t = Instant::now();
            let sd = crate::statdesc::StatDesc::new(data.stats);
            let index = t.elapsed();
            let t = Instant::now();
            let defs = Defs::load(None, &dc, game, None).expect("정의");
            let defs_t = t.elapsed();
            // 아이템당: 파싱 + 옵션 목록 + 모든 옵션 고른 쿼리
            let mut paths: Vec<_> = std::fs::read_dir(&samples).unwrap().filter_map(|e| e.ok()).map(|e| e.path())
                .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(key)).collect();
            paths.sort();
            let texts: Vec<String> = paths.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
            let en = (!defs.en_stats.is_empty()).then_some(&defs.en_stats);
            let rounds = 20;
            let t = Instant::now();
            let mut lines = 0;
            for _ in 0..rounds {
                for text in &texts {
                    let it = crate::item::parse(text, game).unwrap();
                    let mods = mod_options_with(&defs, &it, Some(&sd));
                    lines += mods.len();
                    let sel: BTreeSet<String> = default_selection(&defs, &it).into_iter().chain(mods.into_iter().map(|m| m.0)).collect();
                    let _ = build_query_with(&defs, &it, &sel, "securable", Variant::Auto, Some(&sd), en);
                }
            }
            let per_item = t.elapsed() / (rounds * texts.len().max(1)) as u32;
            let size = std::fs::metadata(std::path::Path::new(&perf_dir).join(crate::client::file_name(game))).map(|m| m.len()).unwrap_or(0);
            println!(
                "{}: 게임 파일에서 뽑기 {:.2}초 · 캐시 읽기 {:.2}초 (파일 {:.1}MB, 문구 틀 항목 {n}개) · 대조 색인 {:.3}초 · 거래소 정의 읽기 {:.2}초 · 아이템당 {:.2}ms (표본 {}개, 옵션 {}줄)",
                game.label(), extract.as_secs_f64(), read.as_secs_f64(), size as f64 / 1e6, index.as_secs_f64(), defs_t.as_secs_f64(),
                per_item.as_secs_f64() * 1000.0, texts.len(), lines / rounds as usize
            );
        }
    }
}

#[cfg(test)]
mod dir_tests {
    use super::*;

    #[test]
    fn dps_label() {
        let l = |p: u8| dps_pick_label(p).iter().map(|x| x.0).collect::<String>();
        assert_eq!(l(DMG_ALL), "모든");
        assert_eq!(l(0b0_1111), "물+원소");
        assert_eq!(l(0b1_0001), "물+카");
        assert_eq!(l(0b0_1001), "물+번");
        assert_eq!(l(0b0_1110), "원소");
        assert_eq!(l(0b1_1110), "원소+카");
        assert_eq!(l(0b0_0110), "화+냉");
        assert_eq!(l(0b0_0001), "물리");
        let v = DpsView { q20: false, dps: [100.0, 0.0, 0.0, 50.0, 30.0], aps: 2.0 };
        assert_eq!(v.picked(0b0_1001), (150.0, 75.0));
        assert_eq!(v.picked(DMG_ALL), (180.0, 90.0));
    }

    #[test]
    fn flip_uses_other_end_of_tier() {
        assert_eq!(display_range("스킬의 총 마나 소모 -9(-10--8)"), Some((-10.0, -8.0)));
        assert_eq!(display_range("시전 속도 26(25-28)% 증가"), Some((25.0, 28.0)));
        assert_eq!(display_range("화염 저항 +40%"), None);
        // 레어 '-9(-10--8)': 기존 '최소 -10' → ↓ '최대 -8' (같은 등급 전체), ↑로 두면 그대로
        let line = "스킬의 총 마나 소모 -9(-10--8)";
        let mut f = json!({"id": "explicit.stat_3736589033", "value": {"min": -10.0}});
        apply_dir(&mut f, line, Dir::Down, Some(false));
        assert_eq!(f["value"], json!({"max": -8.0}));
        let mut f = json!({"id": "x", "value": {"min": -10.0}});
        apply_dir(&mut f, line, Dir::Up, Some(false));
        assert_eq!(f["value"], json!({"min": -10.0}));
        // 규칙대로면(폭 2·값 10 이하) 지금 값 -9로 걸려 있다 → ↓도 -9
        let mut f = json!({"id": "x", "value": {"min": -9.0}});
        apply_dir(&mut f, line, Dir::Down, None);
        assert_eq!(f["value"], json!({"max": -9.0}));
        // 롤이 계층 최소값과 같은 줄: 계층 기준이면 ↓는 계층 최대값 48, 지금 값 기준이면 46
        let line = "번개 저항 +46(46-48)%";
        for (cur, want) in [(None, 48.0), (Some(false), 48.0), (Some(true), 46.0)] {
            let mut f = json!({"id": "x", "value": {"min": 46.0}});
            apply_dir(&mut f, line, Dir::Down, cur);
            assert_eq!(f["value"], json!({"max": want}), "{cur:?}");
        }
        // 반대로 롤이 계층 최대값인 줄: ↓는 두 기준 다 48 (계층 기준 '최소 46' → 반대쪽 끝 48, 지금 값 48 그대로)
        let line = "번개 저항 +48(46-48)%";
        for (cur, from) in [(Some(false), 46.0), (Some(true), 48.0)] {
            let mut f = json!({"id": "x", "value": {"min": from}});
            apply_dir(&mut f, line, Dir::Down, cur);
            assert_eq!(f["value"], json!({"max": 48.0}), "{cur:?}");
        }
        // '30(25-35)% 감소' (거래소 값 -30): 기존 '최대 -25'(25% 이상 감소) → ↓ '최소 -35'(35% 이하 감소)
        let line = "능력치 요구사항 30(25-35)% 감소";
        let mut f = json!({"id": "x", "value": {"max": -25.0}});
        apply_dir(&mut f, line, Dir::Down, None);
        assert_eq!(f["value"], json!({"min": -35.0}));
        // 고유: 기준값이 지금 값(45) → 방향만 바뀐다
        let line = "받는 물리 피해 45(40-50)% 증가";
        let mut f = json!({"id": "x", "value": {"min": 45.0}});
        apply_dir(&mut f, line, Dir::Down, Some(true));
        assert_eq!(f["value"], json!({"max": 45.0}));
        // 값 없음
        let mut f = json!({"id": "x", "value": {"min": 45.0}});
        apply_dir(&mut f, line, Dir::Any, Some(true));
        assert!(f.get("value").is_none());
    }
}

/// 매물 정보 창 줄: 실제 POE2 매물 3개 (2026-12-10 받은 것, 아이콘·id·판매자 뺌) + 손으로 만든 POE1 매물 (옛 형식: 옵션이 글자)
#[cfg(test)]
pub(crate) mod listing_info {
    use super::*;

    pub(crate) const SAMPLE: &str = include_str!("search/listing_sample.json");

    fn texts(d: &ListingDetail) -> Vec<String> {
        d.lines.iter().map(|(k, t)| format!("{k:?} {t}")).collect()
    }

    #[test]
    fn poe2_sample() {
        let v: Value = serde_json::from_str(SAMPLE).unwrap();
        let d = listing_detail(&v["result"][0]["item"]).unwrap();
        let t = texts(&d);
        assert_eq!(d.rarity, "희귀");
        assert_eq!(&t[..2], ["Name 혼백 가죽모", "Base 쪽모이 조끼"]);
        for want in [
            "Prop 갑옷",
            "Prop 회피: 492",
            "Req 요구 사항: 레벨 45, 72 민첩",
            "Req 홈 2개: 정신 룬, 빙하 룬",
            "Req 아이템 레벨: 48",
            "Rune 마나 최대치 +30",
            "Rune 냉기 저항 +14%",
            "RuneBound 결속됨: 생명력 최대치 +40",
            "Explicit 회피 +136",
            "Explicit 기절 한계치 +109",
        ] {
            assert!(t.iter().any(|x| x == want), "{want} 없음: {t:#?}");
        }
        assert!(!t.iter().any(|x| x.contains('[')), "표시가 남음: {t:#?}");
        // 구역 사이에만 나눔 줄, 끝에는 없다
        assert_ne!(d.lines.last().unwrap().0, DetailKind::Sep);
        // 두 번째는 타락
        let d = listing_detail(&v["result"][1]["item"]).unwrap();
        assert_eq!(d.lines.last().unwrap(), &(DetailKind::Flag, "타락".to_string()));
        // 세 번째: 퀄리티, 여러 표시가 섞인 룬 줄
        let t = texts(&listing_detail(&v["result"][2]["item"]).unwrap());
        assert!(t.iter().any(|x| x == "Prop 퀄리티: +6%"), "{t:#?}");
        assert!(t.iter().any(|x| x == "Rune 방어도, 회피, 에너지 보호막 16% 증가"), "{t:#?}");
    }

    #[test]
    fn poe1_old_format() {
        let item = serde_json::json!({
            "frameType": 3, "name": "<<set:MS>><<set:M>><<set:S>>죽음의 뿔", "typeLine": "죄인 삼각모",
            "properties": [{"name": "방어도", "values": [["120", 1]], "displayMode": 0}, {"name": "경험치", "values": [["1/2", 0]], "displayMode": 2},
                           {"name": "{0} 확률로 막기", "values": [["25%", 0]], "displayMode": 3}],
            "sockets": [{"group": 0, "sColour": "R"}, {"group": 0, "sColour": "G"}, {"group": 1, "sColour": "B"}],
            "implicitMods": ["화염 저항 +10%"], "explicitMods": ["생명력 최대치 +80"], "craftedMods": ["마나 최대치 +20"],
            "corrupted": true, "identified": true,
        });
        let t = texts(&listing_detail(&item).unwrap());
        assert_eq!(&t[..2], ["Name 죽음의 뿔", "Base 죄인 삼각모"]);
        for want in ["Prop 방어도: 120", "Prop 25% 확률로 막기", "Req 홈: R-G B", "Implicit 화염 저항 +10%", "Explicit 생명력 최대치 +80", "Crafted 마나 최대치 +20", "Flag 타락"] {
            assert!(t.iter().any(|x| x == want), "{want} 없음: {t:#?}");
        }
        assert!(!t.iter().any(|x| x.contains("경험치")), "{t:#?}");
        // 보여 줄 게 없으면 None (ui_real의 흉내 매물)
        assert!(listing_detail(&serde_json::json!({"typeLine": ""})).is_none());
    }
}

/// 옵션을 다 붙인 시험 아이템으로 실제 앱 흐름(파서 → 접사 묶기 → 검색 조건)을 점검한다 (2026-12-12).
/// 게임의 옵션 표에서 베이스마다 붙을 수 있는 접두·접미 옵션을 모두 붙인 고급 복사 문구를 만들고(client::mods_dump),
/// 접사마다 그것만 골라 검색 조건을 만들어 거래소 번호를 정답(스탯 이름으로 계산한 번호)과 맞대 본다.
/// 아이템 맥락에서만 갈리는 것(무기·방어구의 '(특정)' 번호, 지도 옵션 후보 …)까지 잡는다.
///
/// `CACHE_DIR=… POE2_GGPK=… CMP_DIR=<결과 폴더> [CLASSES=TowerShield,Targe (아이템 종류 Id)] cargo test --profile fast affix_items -- --ignored --nocapture`
/// 결과: CMP_DIR/affix_{게임}.txt (요약·문제 목록), CMP_DIR/affix_items/{이름표}.txt (만든 아이템 문구)
#[cfg(test)]
mod affix {
    use super::*;
    use crate::cache::Cache;
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    #[test]
    #[ignore]
    fn affix_items() {
        let (Ok(cache_dir), Ok(out_dir), Ok(ggpk)) = (std::env::var("CACHE_DIR"), std::env::var("CMP_DIR"), std::env::var("POE2_GGPK")) else { return };
        let game = Game::Poe2;
        let ggpk = std::path::Path::new(&ggpk);
        let out_dir = std::path::PathBuf::from(out_dir);
        let classes_env = std::env::var("CLASSES").unwrap_or_else(|_| "TowerShield,CrestShield,Targe,Buckler".into());
        let classes: Vec<&str> = classes_env.split(',').map(str::trim).collect();
        let cache = Cache::new(std::path::PathBuf::from(cache_dir));
        let defs = Defs::load(None, &cache, game, None).expect("정의");
        let data = crate::client::extract(ggpk, game).unwrap();
        let labels = crate::labels::Labels::with_client(&data.labels);
        crate::statdesc::install(game, crate::statdesc::StatDesc::new(data.stats));
        let lookup = |n: u32, v: Option<i64>| match v {
            Some(v) => defs.stats["explicit"].text_of.get(&format!("explicit.stat_{n}|{v}")).cloned(),
            None => {
                let pre = format!("explicit.stat_{n}|");
                defs.stats["explicit"].text_of.iter().filter(|(k, _)| k.starts_with(&pre)).min_by_key(|(k, _)| k.as_str()).map(|(_, t)| t.clone())
            }
        };
        let items = match crate::client::mods_dump::affix_items(ggpk, game, &classes, &labels, &lookup) {
            Ok(i) => i,
            Err(e) => {
                let all = crate::client::table_pairs(ggpk, game, "itemclasses.datc64").unwrap();
                panic!("{e} — 아이템 종류 Id: {}", all.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", "));
            }
        };
        let section_defs = |sec: &str| &defs.stats[sec];
        // 거래소 사전의 스탯 id ('id|번호'는 번호 앞까지) — '거래소에 있는가'는 이것으로
        let trade_ids: std::collections::HashSet<&str> = defs.stats.values().flat_map(|s| s.text_of.keys()).map(|k| k.split('|').next().unwrap_or(k)).collect();
        let _ = std::fs::create_dir_all(out_dir.join("affix_items"));
        // 옵션 창에서 방향(↑↓)·기준값(현재/계층)을 바꿔도 자기 아이템이 걸리는가 — 줄과 조건이 같으면 결과도 같아 한 번만 본다
        let turned: std::sync::Mutex<HashSet<String>> = Default::default();
        // 아이템마다 따로 점검한다 → 코어마다 나눠 돌리고 결과는 아이템 차례대로 잇는다 (2026-12-22)
        let check = |it_src: &crate::client::mods_dump::AffixItem| -> (String, String) {
            let mut rep = String::new();
            let mut summary = String::new();
            std::fs::write(out_dir.join("affix_items").join(format!("{}.txt", it_src.label)), &it_src.text).unwrap();
            let _ = writeln!(rep, "\n===== {} (옵션 {}개, 못 붙임 {}개)", it_src.label, it_src.mods.len(), it_src.skipped.len());
            let it = match crate::item::parse_with(&it_src.text, game, &labels) {
                Ok(i) => i,
                Err(e) => {
                    let _ = writeln!(rep, "  파싱 실패: {e:?}");
                    return (rep, summary);
                }
            };
            let (groups, _) = split_flags(&defs, &it, crate::statdesc::get(game).as_deref());
            let n_explicit = it_src.mods.iter().filter(|m| m.section == "explicit").count();
            if groups.len() != n_explicit {
                let _ = writeln!(rep, "  접사 묶음 수가 다름: 앱 {} / 붙인 것 {n_explicit}", groups.len());
            }
            let cat = item_category(&defs, &it).map(|c| c.0).unwrap_or_else(|| "없음".into());
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            for m in &it_src.mods {
                let sec = m.section;
                let explicit = section_defs(sec);
                let sel: BTreeSet<String> = m.sel.iter().cloned().collect();
                let (q, info) = build_query(&defs, &it, &sel, "securable", Variant::Auto);
                let filters: Vec<&Value> = q["query"]["stats"].as_array().into_iter().flatten().flat_map(|g| g["filters"].as_array().into_iter().flatten()).collect();
                let prefix = format!("{sec}.stat_");
                // 'id|번호'는 번호 앞까지가 스탯 번호
                let got: BTreeSet<u32> = filters.iter().filter_map(|f| f["id"].as_str()?.strip_prefix(prefix.as_str())?.split('|').next()?.parse().ok()).collect();
                // 형식: 보내는 id가 거래소 사전에 글자 그대로 있는가 (POE2 'id|번호'를 나눠 보내면 없는 id → 0개·'사용할 수 없는 옵션')
                let bad_ids: Vec<&str> = filters.iter().filter_map(|f| f["id"].as_str()).filter(|id| !defs.stats.values().any(|s| s.text_of.contains_key(*id))).collect();
                let want: BTreeSet<u32> = m.expect.iter().copied().collect();
                let in_trade = |n: u32| trade_ids.contains(format!("{sec}.stat_{n}").as_str());
                let missing_trade: Vec<u32> = want.iter().copied().filter(|&n| !in_trade(n)).collect();
                // 앱이 읽은 줄 (선택 키가 가리키는 것)
                let read: Vec<String> = m
                    .sel
                    .iter()
                    .flat_map(|k| {
                        let (p, i) = k.split_once(':').unwrap();
                        let i: usize = i.parse().unwrap();
                        match p {
                            "mod" => groups.get(i).cloned().unwrap_or_default(),
                            "emod" => it.enchant_mods.get(i).cloned().into_iter().collect(),
                            _ => it.tagged_mods.get(i).map(|t| t.1.clone()).into_iter().collect(),
                        }
                    })
                    .collect();
                let kind = if read != m.lines {
                    "줄 묶음 다름"
                } else if !bad_ids.is_empty() {
                    "형식 틀림"
                } else if !info.unmatched.is_empty() {
                    if missing_trade.is_empty() { "못 이음" } else { "거래소에 없음" }
                } else if want.iter().filter(|&&n| in_trade(n)).all(|n| got.contains(n))
                    && got.iter().all(|n| want.contains(n) || want.iter().any(|w| explicit.text_of.get(&format!("{sec}.stat_{w}")) == explicit.text_of.get(&format!("{sec}.stat_{n}"))))
                {
                    // 정답 밖 번호는 거래소 문구가 정답과 같은 것만 ('정신력 #' 번호 둘 → '둘 중 하나' 묶음, 의도한 동작)
                    // 값: 스탯 하나·숫자 하나인 옵션은 기준값이 표시 범위 안인가
                    // 0을 넘는 범위('(-40-+40)', 고유)는 부호째로, 나머지는 크기로 (뒤집힌 '감소' 줄은 부호가 반대)
                    let v = filters.first().and_then(|f| f["value"]["min"].as_f64().or_else(|| f["value"]["max"].as_f64()));
                    let inside = |v: f64, a: f64, b: f64| v >= a.min(b) - 1e-6 && v <= a.max(b) + 1e-6;
                    // 이 아이템 자신이 걸리는 조건인가, 거래소 문구에 값 자리가 있는데 값 없이 걸지 않았나 — 조건마다 본다.
                    // 범위 안인지만 보고 숫자 여럿인 줄은 안 봐서 '번개 피해 1~4(4-6)'가 최소 4로 걸리는 것을 놓쳤다 (2026-12-22)
                    let own_of = |f: &Value| -> Option<f64> {
                        let n: u32 = f["id"].as_str()?.strip_prefix(prefix.as_str())?.split('|').next()?.parse().ok()?;
                        // 정답과 문구가 같은 다른 번호는 줄이 하나일 때만 (어느 줄의 것인지 알 수 있게)
                        m.range.own.iter().find(|o| o.0 == n).or(match &m.range.own[..] { [o] => Some(o), _ => None })?.1
                    };
                    let excluded = filters.iter().any(|f| {
                        own_of(f).is_some_and(|x| {
                            // 거래소 값은 0.01까지 반올림한다. '감소' 줄은 부호가 반대라 상한은 크기로
                            f["value"]["min"].as_f64().is_some_and(|v| v > x + 0.011) || f["value"]["max"].as_f64().is_some_and(|v| v < -x.abs() - 0.011)
                        })
                    });
                    let no_value = filters.iter().any(|f| {
                        own_of(f).is_some() && f.get("value").is_none() && f["id"].as_str().and_then(|id| explicit.text_of.get(id)).is_some_and(|t| t.contains('#'))
                    });
                    // 거래소 문구는 '증가'인데 줄은 '감소'(또는 반대) → 거래소 값의 부호가 반대라 상한으로 걸려야 한다.
                    // 정답 값은 줄에 보이는 크기라 위의 비교로는 못 잡는다
                    let downs = |s: &str| s.matches("감소").count() + s.matches("감폭").count();
                    let ups = |s: &str| s.matches("증가").count() + s.matches("증폭").count();
                    let line_all = m.lines.join("\n");
                    let wrong_sign = m.range.own.len() == 1
                        && filters.iter().any(|f| {
                            let Some(tx) = f["id"].as_str().and_then(|id| explicit.text_of.get(id)).filter(|t| t.contains('#')) else { return false };
                            let flipped = downs(tx) != downs(&line_all) && downs(tx) + ups(tx) == downs(&line_all) + ups(&line_all);
                            flipped && f["value"]["min"].as_f64().is_some_and(|v| v > 0.0)
                        });
                    let mut turn_bad: Vec<String> = Vec::new();
                    let turn_key = format!("{sec} {} {line_all} {filters:?}", it_src.label.contains("_unique_"));
                    if let ([key], [(_, Some(x))], true) = (&m.sel[..], &m.range.own[..], v.is_some() && turned.lock().unwrap().insert(turn_key)) {
                        for (d, now) in [(Dir::Up, false), (Dir::Up, true), (Dir::Down, false), (Dir::Down, true)] {
                            let sel: BTreeSet<String> = [key.clone(), dir_key(key, d), base_key(key, now)].into_iter().collect();
                            let (q, _) = build_query(&defs, &it, &sel, "securable", Variant::Auto);
                            let fs = q["query"]["stats"].as_array().into_iter().flatten().flat_map(|g| g["filters"].as_array().into_iter().flatten());
                            for (f, was) in fs.zip(&filters) {
                                // 거래소 값: 기본 조건이 상한이면 부호가 반대인 줄
                                let x = if was["value"]["max"].is_number() && !was["value"]["min"].is_number() { -x.abs() } else { *x };
                                let (lo, hi) = (f["value"]["min"].as_f64(), f["value"]["max"].as_f64());
                                let ok = match (lo, hi) {
                                    (None, None) => false,
                                    // 현재값 기준이면 이 아이템의 값 그대로
                                    _ if now => lo.or(hi).is_some_and(|b| (b - x).abs() <= 0.011),
                                    _ => lo.is_none_or(|b| b <= x + 0.011) && hi.is_none_or(|b| b >= x - 0.011),
                                };
                                if !ok {
                                    turn_bad.push(format!("{d:?} {} {}", if now { "현재값" } else { "계층값" }, f["value"]));
                                }
                            }
                        }
                    }
                    if !turn_bad.is_empty() {
                        let _ = writeln!(rep, "  <화살표> 「{line_all}」 기본 {} → {}", filters[0]["value"], turn_bad.join(", "));
                    }
                    match (m.range.one, v) {
                        (Some((a, b)), Some(v)) if filters.len() == 1 && !inside(v, a, b) && !inside(v.abs(), a.abs(), b.abs()) => "값 범위 밖",
                        _ if excluded => "자기 값이 빠짐",
                        _ if wrong_sign => "부호 반대",
                        _ if !turn_bad.is_empty() => "방향 바꾸면 빠짐",
                        _ if no_value => "값 없이 검색",
                        _ if !missing_trade.is_empty() => "일부 거래소에 없음",
                        _ => "맞음",
                    }
                } else if got.iter().any(|n| want.contains(n)) {
                    "후보 섞임"
                } else {
                    "다른 번호"
                };
                *counts.entry(kind).or_default() += 1;
                if kind != "맞음" {
                    let _ = writeln!(
                        rep,
                        "  [{kind}] {} {} 「{}」 정답 {sec} {:?}{} / 앱 {:?} {}{}{}",
                        m.kind,
                        m.id,
                        m.lines.join(" / "),
                        want,
                        if missing_trade.is_empty() { String::new() } else { format!(" (거래소에 없음 {missing_trade:?})") },
                        got,
                        filters.iter().map(|f| f["value"].to_string()).collect::<Vec<_>>().join(" "),
                        if info.unmatched.is_empty() { String::new() } else { format!(" 못 이음 {:?}", info.unmatched) },
                        if bad_ids.is_empty() { String::new() } else { format!(" 사전에 없는 id {bad_ids:?}") },
                    );
                }
            }
            // 옵션을 다 고른 검색 조건도 만들어지는가
            let all: BTreeSet<String> = it_src.mods.iter().flat_map(|m| m.sel.iter().cloned()).collect();
            let (q, info) = build_query(&defs, &it, &all, "securable", Variant::Auto);
            let n_filters: usize = q["query"]["stats"].as_array().into_iter().flatten().map(|g| g["filters"].as_array().map_or(0, Vec::len)).sum();
            let _ = writeln!(summary, "{:40} 종류 {cat:16} 옵션 {:3} {:?} | 다 고름: 조건 {n_filters}, 못 이음 {}", it_src.label, it_src.mods.len(), counts, info.unmatched.len());
            let mut why: BTreeMap<String, usize> = BTreeMap::new();
            for (_, e) in &it_src.skipped {
                *why.entry(e.split_whitespace().take(2).collect::<Vec<_>>().join(" ")).or_default() += 1;
            }
            let _ = writeln!(rep, "  못 붙인 까닭 {why:?}");
            rep += &it_src.pools;
            // 붙는 옵션 요약: 접두·접미마다 묶음(계층 수, 첫 줄)
            for kind in ["접두", "접미"] {
                let mut fam: Vec<(String, usize, String)> = Vec::new();
                for m in it_src.mods.iter().filter(|m| m.kind == kind) {
                    match fam.iter_mut().find(|f| f.0 == m.family && f.2 == m.lines.join(" / ").chars().filter(|c| !c.is_ascii_digit()).collect::<String>()) {
                        Some(f) => f.1 += 1,
                        None => fam.push((m.family.clone(), 1, m.lines.join(" / ").chars().filter(|c| !c.is_ascii_digit()).collect())),
                    }
                }
                let _ = writeln!(rep, "  {kind} {}종:", fam.len());
                for (f, n, l) in &fam {
                    let _ = writeln!(rep, "    {f} ×{n}  {}", l.replace("(-)", "").replace("()", ""));
                }
            }
            for (id, e) in it_src.skipped.iter().filter(|s| !s.1.starts_with("문구 없음")).take(20) {
                let _ = writeln!(rep, "    {id}: {e}");
            }
            (rep, summary)
        };
        // WORKERS: 종류를 나눠 여러 개를 함께 돌릴 때 하나가 쓸 스레드 수 (없으면 코어 수)
        let n_workers = std::env::var("WORKERS").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let mut done: Vec<(usize, (String, String))> = std::thread::scope(|sc| {
            let workers: Vec<_> = (0..n_workers)
                .map(|_| {
                    sc.spawn(|| {
                        let mut mine = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(it_src) = items.get(i) else { break mine };
                            mine.push((i, check(it_src)));
                        }
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
        });
        done.sort_by_key(|d| d.0);
        let (mut rep, mut summary) = (String::new(), String::new());
        for (_, (r, s)) in done {
            rep += &r;
            summary += &s;
        }
        let file = out_dir.join("affix_poe2.txt");
        std::fs::write(&file, format!("{summary}\n{rep}")).unwrap();
        println!("{summary}\n결과: {}", file.display());
    }
}
