//! 게임의 옵션 표(Mods)를 통째로 뽑아 보는 점검 도구 — 새 아이템·새 옵션이 어디에 붙는지 보려고.
//!
//! 옵션 하나: Id, 한글 이름, 붙는 곳(domain), 생성 종류(접두·접미·고정 …), 레벨, 스탯(이름·최소·최대),
//! 붙을 수 있는 태그와 가중치, 그리고 문구 틀로 만든 한글 문장.
//! 표 칸 위치는 커뮤니티 스키마(poe-tool-dev/dat-schema의 Mods, POE1·POE2 공용)의 앞쪽 칸을 쓰고,
//! 줄마다 '스탯 칸이 Stats 표 줄 번호인가'로 맞는지 확인한다 — 패치로 칸이 밀리면 오류로 알린다.
//!
//! `POE2_GGPK=… [GAME=poe1] [MOD_FILTER=동전] CMP_DIR=<결과 폴더> cargo test --profile fast mods_dump -- --ignored --nocapture`
//! 결과: CMP_DIR/mods_{게임}.txt (MOD_FILTER가 있으면 Id·이름·태그·문장 어디든 그 글자가 든 옵션만)

use super::*;
use std::collections::HashSet;

/// datc64 표 하나 (고정 너비 줄 + 가변 영역)
struct Table<'a> {
    dat: &'a [u8],
    rows: usize,
    width: usize,
    var: &'a [u8],
}

const NULL_KEY: u64 = 0xfefe_fefe_fefe_fefe;

impl<'a> Table<'a> {
    fn new(dat: &'a [u8]) -> R<Table<'a>> {
        let rows = u32_at(dat, 0)? as usize;
        // 끝까지 (문자열이 없는 표는 표시가 파일 맨 끝 8바이트)
        let magic = (4..=dat.len().saturating_sub(8))
            .find(|&p| (p - 4) % rows.max(1) == 0 && dat[p..p + 8] == [0xBB; 8])
            .ok_or("가변 영역 표시가 없음")?;
        Ok(Table { dat, rows, width: (magic - 4) / rows.max(1), var: &dat[magic..] })
    }
    fn at(&self, row: usize, col: usize) -> usize {
        4 + row * self.width + col
    }
    fn i32(&self, row: usize, col: usize) -> i32 {
        u32_at(self.dat, self.at(row, col)).unwrap_or(0) as i32
    }
    fn string(&self, row: usize, col: usize) -> Option<String> {
        let p = u64_at(self.dat, self.at(row, col)).ok()? as usize;
        if p < 8 || p >= self.var.len() {
            return None;
        }
        utf16z(self.var, p)
    }
    /// 다른 표의 줄 번호 (16바이트 중 앞 8바이트). 비어 있으면 None
    fn key(&self, row: usize, col: usize) -> Option<u64> {
        u64_at(self.dat, self.at(row, col)).ok().filter(|&k| k != NULL_KEY)
    }
    /// 목록 (개수 u64, 가변 영역 위치 u64) → 원소마다 `each`(가변 영역, 위치)
    fn list<T>(&self, row: usize, col: usize, elem: usize, each: impl Fn(&[u8], usize) -> Option<T>) -> Vec<T> {
        let (Ok(n), Ok(p)) = (u64_at(self.dat, self.at(row, col)), u64_at(self.dat, self.at(row, col + 8))) else { return Vec::new() };
        let (n, p) = (n as usize, p as usize);
        if n > 4096 || p.saturating_add(n * elem) > self.var.len() {
            return Vec::new();
        }
        (0..n).filter_map(|i| each(self.var, p + i * elem)).collect()
    }
}

/// 스키마의 Mods 앞쪽 칸 (바이트 위치). 문자열 8, 줄 참조 16, 목록 16.
/// POE2는 붙는 태그(158) 바로 뒤의 가중치 목록(174)이 비어 있고, 표 맨 끝(677)에 태그마다 1·0(붙음·안 붙음)만 있다.
/// 실제 가중치(1000 …)는 클라이언트 파일에 없다 — 색인의 모든 표 이름을 훑어도 옵션 가중치 표가 없었다 (2026-12-12)
mod col {
    pub const ID: usize = 0;
    pub const MOD_TYPE: usize = 10;
    pub const LEVEL: usize = 26;
    pub const STATS: [usize; 4] = [30, 46, 62, 78];
    pub const DOMAIN: usize = 94;
    pub const NAME: usize = 98;
    pub const GEN: usize = 106;
    pub const FAMILIES: usize = 110;
    pub const MINMAX: usize = 126; // Stat1Min, Stat1Max, … Stat4Max (i32 × 8)
    pub const SPAWN_TAGS: usize = 158;
    pub const SPAWN_ON: usize = 677; // POE2: 붙는 태그마다 1·0 (i32 목록)
    pub const TAGS: usize = 523; // POE2 위치 (스키마의 TagsKeys 자리 190은 POE2에선 거의 빈 다른 칸)
}

fn gen_name(g: i32) -> String {
    match g {
        1 => "접두".into(),
        2 => "접미".into(),
        3 => "고유".into(),
        5 => "타락".into(),
        6 => "강화".into(),
        7 => "정수?".into(),
        _ => format!("생성{g}"),
    }
}

fn domain_name(d: i32) -> String {
    match d {
        1 => "아이템".into(),
        2 => "플라스크".into(),
        3 => "몬스터".into(),
        4 => "상자".into(),
        5 => "지역".into(),
        9 => "보조 젬?".into(),
        _ => format!("붙는곳{d}"),
    }
}

/// 문구 틀 문장의 '#'를 차례로 '(최소—최대)'로
fn fill(template: &str, ranges: &[(i32, i32)]) -> String {
    let mut out = String::new();
    let mut k = 0;
    for ch in template.chars() {
        if ch == '#' {
            match ranges.get(k) {
                Some((a, b)) if a == b => out.push_str(&a.to_string()),
                Some((a, b)) => out.push_str(&format!("({a}—{b})")),
                None => out.push('#'),
            }
            k += 1;
        } else {
            out.push(ch);
        }
    }
    out
}

#[test]
#[ignore]
fn mods_dump() {
    let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
    let ggpk_env = if game == Game::Poe2 { "POE2_GGPK" } else { "POE1_GGPK" };
    let ggpk = std::path::PathBuf::from(std::env::var(ggpk_env).expect(ggpk_env));
    let filter = std::env::var("MOD_FILTER").ok().filter(|f| !f.is_empty());
    let out_dir = std::path::PathBuf::from(std::env::var("CMP_DIR").expect("CMP_DIR"));

    let names = ["mods.datc64", "stats.datc64", "tags.datc64", "modfamily.datc64"];
    // 글이 있는 표(Mods 이름)는 한글 폴더, 없는 표(Stats·Tags)는 기본 폴더에만 있다
    let dirs: Vec<&str> = table_dirs(game).into_iter().chain(["data/balance/", "data/"]).collect();
    let paths: Vec<Vec<String>> = names.iter().map(|n| dirs.iter().map(|d| format!("{d}{n}")).collect()).collect();
    let mut r = Reader::open(&ggpk, &paths.concat()).unwrap();
    let raw: Vec<Vec<u8>> = paths.iter().zip(names).map(|(p, n)| r.first(p).unwrap().unwrap_or_else(|| panic!("{n} 없음"))).collect();
    let (mods, stats, tags, fams) = (Table::new(&raw[0]).unwrap(), Table::new(&raw[1]).unwrap(), Table::new(&raw[2]).unwrap(), Table::new(&raw[3]).unwrap());
    println!("Mods {}줄 × {}바이트, Stats {}줄, Tags {}줄", mods.rows, mods.width, stats.rows, tags.rows);

    // 칸 위치 확인: 스탯 칸은 비었거나 Stats 줄 번호, Id는 ASCII, 첫 스탯이 비면 뒤 스탯도 빈다
    let bad = (0..mods.rows)
        .filter(|&row| {
            let id_ok = mods.string(row, col::ID).is_some_and(|s| !s.is_empty() && s.is_ascii());
            let keys_ok = col::STATS.iter().all(|&c| mods.key(row, c).is_none_or(|k| (k as usize) < stats.rows));
            let type_ok = mods.key(row, col::MOD_TYPE).is_some();
            !(id_ok && keys_ok && type_ok)
        })
        .count();
    assert!(bad * 100 <= mods.rows, "Mods 표 칸이 스키마와 다름: {bad}/{}줄 어긋남 — 칸 위치(col)를 다시 맞춰야 한다", mods.rows);

    let stat_name = |k: u64| stats.string(k as usize, 0).unwrap_or_else(|| format!("?{k}"));
    let tag_name = |k: u64| tags.string(k as usize, 0).unwrap_or_else(|| format!("?{k}"));

    // 문구 틀: 항목마다 스탯 이름들 (앞 파일이 우선 — 앱이 읽는 순서와 같다)
    let csd: Vec<String> = crate::statdesc::FILES.iter().flat_map(|f| csd_dirs(game).map(|d| format!("{d}{f}.csd"))).collect();
    let mut r = Reader::open(&ggpk, &csd).unwrap();
    let mut descs: Vec<(Vec<String>, crate::statdesc::Desc, Vec<String>)> = Vec::new();
    for pair in csd.chunks(2) {
        let Ok(Some(b)) = r.first(pair) else { continue };
        let units = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        let text: String = char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        descs.extend(crate::statdesc::parse_csd_named(text.trim_start_matches('\u{feff}')));
    }
    // 스탯 이름 → 그 스탯이 든 항목들
    let mut by_stat: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (names, _, _)) in descs.iter().enumerate() {
        for n in names {
            by_stat.entry(n.as_str()).or_default().push(i);
        }
    }

    let mut rep = String::new();
    let mut shown = 0;
    for row in 0..mods.rows {
        let id = mods.string(row, col::ID).unwrap_or_default();
        let name = mods.string(row, col::NAME).unwrap_or_default();
        let level = mods.i32(row, col::LEVEL);
        let domain = mods.i32(row, col::DOMAIN);
        let gen = mods.i32(row, col::GEN);
        let st: Vec<(String, i32, i32)> = (0..4)
            .filter_map(|i| {
                let k = mods.key(row, col::STATS[i])?;
                Some((stat_name(k), mods.i32(row, col::MINMAX + i * 8), mods.i32(row, col::MINMAX + i * 8 + 4)))
            })
            .collect();
        let spawn_on: Vec<i32> = mods.list(row, col::SPAWN_ON, 4, |v, p| u32_at(v, p).ok().map(|x| x as i32));
        let spawn_tags: Vec<String> = mods
            .list(row, col::SPAWN_TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name))
            .into_iter()
            .enumerate()
            .map(|(i, t)| if spawn_on.get(i) == Some(&0) { format!("{t}✗") } else { t })
            .collect();
        let mod_tags: Vec<String> = mods.list(row, col::TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name));
        let families: Vec<String> = mods.list(row, col::FAMILIES, 16, |v, p| u64_at(v, p).ok().and_then(|k| fams.string(k as usize, 0)));

        // 한글 문장: 스탯마다 그 스탯이 든 항목 중 옵션의 스탯을 가장 많이 덮는 것. 항목의 다른 스탯(옵션에 없는 것)은 0
        let mut lines: Vec<String> = Vec::new();
        let mut used = vec![false; st.len()];
        for i in 0..st.len() {
            if used[i] {
                continue;
            }
            let Some(&di) = by_stat.get(st[i].0.as_str()).and_then(|c| c.iter().max_by_key(|&&d| (descs[d].0.iter().filter(|n| st.iter().any(|s| &s.0 == *n)).count(), std::cmp::Reverse(d)))) else {
                lines.push(format!("[문구 없음: {} {}—{}]", st[i].0, st[i].1, st[i].2));
                continue;
            };
            let (names, d, hs) = &descs[di];
            let ranges: Vec<(i32, i32)> = names
                .iter()
                .map(|n| match st.iter().position(|s| &s.0 == n) {
                    Some(k) => {
                        used[k] = true;
                        (st[k].1, st[k].2)
                    }
                    None => (0, 0),
                })
                .collect();
            // 값이 맞는 문장 (조건이 있으면 최솟값으로 고른다), 없으면 대표 문장
            let line = d.0.iter().find(|l| l.3.is_some_and(|(lo, hi)| (lo..=hi).contains(&(ranges[0].0 as f64)))).or_else(|| d.0.get(d.1));
            if let Some(l) = line {
                let rule = d.0.iter().position(|x| std::ptr::eq(x, l)).and_then(|k| hs.get(k)).filter(|h| !h.trim().is_empty());
                lines.push(fill(&l.0, &ranges) + &rule.map(|h| format!(" [규칙 {}]", h.trim())).unwrap_or_default());
            }
        }

        let entry = format!(
            "{id}  「{name}」  {} · {} · 레벨 {level}\n    문장: {}\n    스탯: {}\n    붙는 태그: {}\n    옵션 태그: {} · 묶음: {}\n",
            domain_name(domain),
            gen_name(gen),
            lines.join(" / ").replace('\n', " ⏎ "),
            st.iter().map(|s| format!("{} {}—{}", s.0, s.1, s.2)).collect::<Vec<_>>().join(", "),
            spawn_tags.join(" "),
            mod_tags.join(" "),
            families.join(" "),
        );
        if filter.as_ref().is_none_or(|f| entry.contains(f.as_str())) {
            rep.push_str(&entry);
            shown += 1;
        }
    }
    let file = out_dir.join(format!("mods_{}.txt", if game == Game::Poe2 { "poe2" } else { "poe1" }));
    let head = format!("{} 옵션 표 {}줄 중 {shown}줄{}\n\n", if game == Game::Poe2 { "POE2" } else { "POE1" }, mods.rows, filter.map(|f| format!(" (거르기: {f})")).unwrap_or_default());
    std::fs::write(&file, head + &rep).unwrap();
    println!("결과: {} ({shown}줄)", file.display());
}

// ---------------- 시험 아이템 만들기 (search.rs의 affix_items 시험이 쓴다) ----------------

/// 시험 아이템에 붙인 옵션 하나
pub(crate) struct AffixMod {
    pub id: String,
    /// 고급 복사처럼 만든 줄들 ('주문 피해 24(20-24)% 증가')
    pub lines: Vec<String>,
    /// 쓴 문구 틀 항목들의 거래소 번호 (스탯 이름으로 계산 — 정답)
    pub expect: Vec<u32>,
    /// 값 검사용 정답
    pub range: Truth,
    /// '접두'·'접미'와 묶음 이름 (붙는 옵션 목록 요약용)
    pub kind: &'static str,
    pub family: String,
    /// 거래소 구역 (explicit · enchant · rune)과 앱 검색 화면의 선택 키 ('mod:3', 'emod:0', 룬 줄마다 'tmod:5' …)
    pub section: &'static str,
    pub sel: Vec<String>,
}

/// 옵션 값의 정답
pub(crate) struct Truth {
    /// 스탯 하나·숫자 하나인 줄의 표시 범위
    pub one: Option<(f64, f64)>,
    /// 거래소 번호마다 이 아이템의 값: 숫자 하나면 그 값, 'A~B'면 두 수의 평균 (거래소가 갖는 값).
    /// 숫자가 여럿인데 짝이 아니거나 이름으로 바뀌는 문장은 정답을 몰라 None (2026-12-22)
    pub own: Vec<(u32, Option<f64>)>,
}

/// 시험 아이템 하나: 이름표, 고급 복사 문구, 붙인 옵션들 (차례대로), 못 붙인 옵션 (Id, 까닭)
pub(crate) struct AffixItem {
    pub label: String,
    pub text: String,
    pub mods: Vec<AffixMod>,
    pub skipped: Vec<(String, String)>,
    /// 이 베이스의 다른 옵션 목록 (훼손된·타락·에센스) — 최솟값판에만
    pub pools: String,
}

/// 값 변환 규칙 하나를 내부 값에 (표시 값). 모르는 규칙이면 None
fn convert(name: &str, v: f64) -> Option<f64> {
    let base = name.trim_end_matches("_if_required");
    let r = match base {
        "negate" => -v,
        "negate_and_double" => -2.0 * v,
        "double" => 2.0 * v,
        "multiplicative_damage_modifier" => v + 100.0,
        "plus_two_hundred" => v + 200.0,
        "times_twenty" => v * 20.0,
        "times_one_point_five" => v * 1.5,
        "multiply_by_four" => v * 4.0,
        "multiply_by_ten" => v * 10.0,
        "30%_of_value" => v * 0.3,
        "60%_of_value" => v * 0.6,
        "locations_to_metres" | "deciseconds_to_seconds" => v / 10.0,
        b if b.starts_with("divide_by_one_hundred_and_negate") => -v / 100.0,
        b if b.starts_with("divide_by_one_hundred") || b.starts_with("old_leech_permyriad") => v / 100.0,
        b if b.starts_with("divide_by_one_thousand") || b.starts_with("milliseconds_to_seconds") => v / 1000.0,
        b if b.starts_with("per_minute_to_per_second") => v / 60.0,
        b if b.starts_with("divide_by_ten") => v / 10.0,
        b if b.starts_with("divide_by_twelve") => v / 12.0,
        b if b.starts_with("divide_by_fifteen") => v / 15.0,
        b if b.starts_with("divide_by_twenty") => v / 20.0,
        b if b.starts_with("divide_by_fifty") => v / 50.0,
        b if b.starts_with("divide_by_two") => v / 2.0,
        b if b.starts_with("divide_by_three") => v / 3.0,
        b if b.starts_with("divide_by_four") => v / 4.0,
        b if b.starts_with("divide_by_five") => v / 5.0,
        b if b.starts_with("divide_by_six") => v / 6.0,
        _ => return None,
    };
    // 소수 자리: _0dp 반올림, _1dp·_2dp 그 자리까지
    let dp = ["_0dp", "_1dp", "_2dp"].iter().position(|d| base.contains(d));
    Some(match dp {
        Some(n) => {
            let m = 10f64.powi(n as i32);
            (r * m).round() / m
        }
        None => r,
    })
}

/// 값 변환 규칙 원문('negate 1 divide_by_one_hundred 2') → [(규칙, 스탯 번호 0부터)]. 값과 무관한 것은 뺀다
fn handler_list(raw: &str) -> Vec<(String, usize)> {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        i += 1;
        if !t.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c.is_ascii_digit()) || t.parse::<usize>().is_ok() {
            continue;
        }
        let idx = toks.get(i).and_then(|n| n.parse::<usize>().ok());
        if idx.is_some() {
            i += 1;
        }
        if matches!(t, "canonical_line" | "markup") || t.starts_with("reminderstring") || t.starts_with("ReminderText") {
            if t == "reminderstring" {
                i += usize::from(toks.get(i).is_some_and(|n| n.parse::<usize>().is_err()));
            }
            continue;
        }
        out.push((t.to_string(), idx.unwrap_or(1).saturating_sub(1)));
    }
    out
}

/// 값 범위 조건 하나('#', '5', '1|#', '#|-1', '!0')에 값이 드는가
fn cond_ok(c: &str, v: f64) -> bool {
    if c == "#" {
        return true;
    }
    if let Some(n) = c.strip_prefix('!') {
        return n.parse::<f64>().is_ok_and(|n| n != v);
    }
    match c.split_once('|') {
        Some((a, b)) => a.parse::<f64>().map_or(true, |a| v >= a) && b.parse::<f64>().map_or(true, |b| v <= b),
        None => c.parse::<f64>().is_ok_and(|n| n == v),
    }
}

fn num_text(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// 옵션 하나의 고급 복사 줄들. pick_max: 각 스탯을 최댓값으로 (아니면 최솟값). 못 만들면 까닭
#[allow(clippy::type_complexity)]
fn render_mod(
    st: &[(String, i32, i32)],
    descs: &[(Vec<String>, crate::statdesc::Desc, Vec<String>)],
    by_stat: &HashMap<&str, Vec<usize>>,
    pick_max: bool,
    lookup: &dyn Fn(u32, Option<i64>) -> Option<String>,
) -> Result<(Vec<String>, Vec<u32>, Truth), String> {
    let mut lines = Vec::new();
    let mut expect = Vec::new();
    let mut ranges_seen: Vec<(f64, f64)> = Vec::new();
    let mut own = Vec::new();
    let mut used = vec![false; st.len()];
    for i in 0..st.len() {
        if used[i] {
            continue;
        }
        let Some(&di) = by_stat
            .get(st[i].0.as_str())
            .and_then(|c| c.iter().max_by_key(|&&d| (descs[d].0.iter().filter(|n| st.iter().any(|s| &s.0 == *n)).count(), std::cmp::Reverse(d))))
        else {
            return Err(format!("문구 없음 {}", st[i].0));
        };
        let (names, d, handlers) = &descs[di];
        // 항목의 스탯마다 (값, 최소, 최대) — 옵션에 없는 스탯은 0
        let vals: Vec<(f64, f64, f64)> = names
            .iter()
            .map(|n| match st.iter().position(|s| &s.0 == n) {
                Some(k) => {
                    used[k] = true;
                    let (a, b) = (st[k].1 as f64, st[k].2 as f64);
                    (if pick_max { b } else { a }, a, b)
                }
                None => (0.0, 0.0, 0.0),
            })
            .collect();
        let Some(li) = d.0.iter().position(|l| {
            let conds: Vec<&str> = l.4.split_whitespace().collect();
            vals.iter().enumerate().all(|(k, v)| conds.get(k).is_none_or(|c| cond_ok(c, v.0)))
        }) else {
            return Err(format!("맞는 문장 없음 {}", names.join(" ")));
        };
        let line = &d.0[li];
        let hs = handler_list(handlers.get(li).map(String::as_str).unwrap_or(""));
        // 표시 값: 스탯마다 규칙을 차례로
        let show = |k: usize, v: f64| -> Option<f64> { hs.iter().filter(|h| h.1 == k).try_fold(v, |v, h| convert(&h.0, v)) };
        let mut shown: Vec<(f64, f64, f64)> = Vec::new();
        // 값이 이름으로 바뀌는 규칙('lesser_affinity', 'passive_hash' …): 거래소 사전의 'id|값' 문구에서 이름을 뽑는다
        // (문장의 몇 번째 '#'인가, 이름, 스탯 번호)
        let mut named: Option<(usize, String, usize)> = None;
        for (k, v) in vals.iter().enumerate() {
            let (Some(x), Some(a), Some(b)) = (show(k, v.0), show(k, v.1), show(k, v.2)) else {
                let rule = || format!("변환 모름 {}", handlers.get(li).cloned().unwrap_or_default());
                // 값이 0—0이면 아이템마다 정해지는 것(믿음의 분광기 '모든 # 스킬 레벨 +#'의 스킬) → 사전의 아무 항목
                let text = lookup(d.6, (v.1 != 0.0 || v.2 != 0.0).then_some(v.0 as i64)).ok_or_else(rule)?;
                // 사전 문구는 이 '#' 하나만 이름으로 바뀌고 나머지 '#'는 그대로다
                let parts: Vec<&str> = line.0.split('#').collect();
                let (slot, name) = (0..parts.len().saturating_sub(1))
                    .find_map(|j| {
                        let name = text.strip_prefix(parts[..=j].join("#").as_str())?.strip_suffix(parts[j + 1..].join("#").as_str())?;
                        (!name.is_empty() && !name.contains('#')).then(|| (j, name.to_string()))
                    })
                    .ok_or_else(rule)?;
                // 게임은 이런 이름 뒤에 설명을 줄여 '(...)'를 붙이기도 한다 ('Lesser Aegis Affinity(...) 부여') — 최댓값판에서 그 꼴도 시험
                named = Some((slot, if pick_max { format!("{name}(...)") } else { name }, k));
                shown.push((v.0, v.0, v.0));
                continue;
            };
            // 뒤집는 문장('감소')은 숫자를 양수로 보여 준다
            let f = |x: f64| if line.1 { x.abs() } else { x };
            shown.push((f(x), f(a).min(f(b)), f(a).max(f(b))));
        }
        // '#'를 차례로 채운다. 문장에 나오는 스탯은 값이 0이 아닌 것들 차례 (빈 스탯은 문장에 안 나온다고 본다)
        let mut out = String::new();
        let mut k = 0;
        let order: Vec<usize> = (0..shown.len()).filter(|&k| (vals[k].1 != 0.0 || vals[k].2 != 0.0) && named.as_ref().is_none_or(|n| n.2 != k)).collect();
        let mut slot = 0;
        for ch in line.0.chars() {
            if ch == '#' {
                slot += 1;
            }
            if let Some((_, name, _)) = named.as_ref().filter(|n| ch == '#' && n.0 + 1 == slot) {
                out.push_str(name);
            } else if ch == '#' {
                let Some(&s) = order.get(k) else { return Err(format!("자리 수 다름 {}", line.0)) };
                let (x, a, b) = shown[s];
                let plus = out.ends_with('+');
                if x < 0.0 && plus {
                    out.pop();
                }
                out.push_str(&num_text(x));
                if a != b {
                    // 0을 넘는 범위는 게임이 위쪽 끝에 부호를 붙인다: '화염 저항 -28(-40-+40)%' (벤토의 도박)
                    let hi = if plus && a < 0.0 && b > 0.0 { format!("+{}", num_text(b)) } else { num_text(b) };
                    out.push_str(&format!("({}-{hi})", num_text(a)));
                }
                ranges_seen.push((a, b));
                k += 1;
            } else {
                out.push(ch);
            }
        }
        // 값 자리 없는 문장('… 무작위 변경 가능 횟수 2배' = 스탯 1)도 기준값을 스탯 값(표시 규칙을 거친 값)과 비교한다 —
        // 문구 속 숫자를 값으로 읽는 것을 잡으려고 (전엔 '#' 자리만 봐서 놓쳤다, 2026-12-22)
        if !line.0.contains('#') {
            ranges_seen.extend(order.iter().map(|&s| (shown[s].1, shown[s].2)));
        }
        lines.extend(out.split('\n').map(str::to_string));
        expect.push(d.6);
        let nums: Vec<f64> = order.iter().map(|&s| shown[s].0).collect();
        own.push((d.6, match nums[..] {
            [x] => Some(x),
            [a, b] if line.0.contains("#~#") || line.0.contains("#%~#") => Some((a + b) / 2.0),
            _ => None,
        // 스탯이 여럿인 항목의 '#' 없는 문장('물리 피해 없음')은 어느 스탯의 값인지 몰라 정답이 없다
        }.filter(|_| named.is_none() && (names.len() == 1 || line.0.contains('#')))));
    }
    let range = (st.len() == 1 && ranges_seen.len() == 1).then(|| ranges_seen[0]);
    Ok((lines, expect, Truth { one: range, own }))
}

/// 베이스마다 붙을 수 있는 접두·접미 옵션(붙는 곳 '아이템')을 다 붙인 시험 아이템 — 최솟값판·최댓값판.
/// 고를 베이스: 아이템 종류 Id가 `classes` 중 하나. 같은 종류·같은 태그 묶음의 베이스는 하나만(표의 마지막 줄).
/// 붙는지는 게임 규칙대로: 옵션의 붙는 태그를 앞에서부터 보다가 베이스가 가진 첫 태그의 1·0 (col::SPAWN_ON)
/// `lookup(거래소 번호, 값)`: 값이 이름으로 바뀌는 줄에 쓸 거래소 사전 문구 ('explicit.stat_N|값', 값이 없으면 아무 항목)
pub(crate) fn affix_items(ggpk: &Path, game: Game, classes: &[&str], labels: &crate::labels::Labels, lookup: &dyn Fn(u32, Option<i64>) -> Option<String>) -> R<Vec<AffixItem>> {
    let names = ["mods.datc64", "stats.datc64", "tags.datc64", "baseitemtypes.datc64", "itemclasses.datc64", "armourtypes.datc64", "shieldtypes.datc64", "weapontypes.datc64", "modfamily.datc64", "essencemods.datc64", "essencetargetitemcategories.datc64", "essences.datc64", "soulcores.datc64", "soulcorestats.datc64", "soulcorestatcategories.datc64"];
    let dirs: Vec<&str> = table_dirs(game).into_iter().chain(["data/balance/", "data/"]).collect();
    let paths: Vec<Vec<String>> = names.iter().map(|n| dirs.iter().map(|d| format!("{d}{n}")).collect()).collect();
    let mut r = Reader::open(ggpk, &paths.concat())?;
    let mut raw: Vec<Vec<u8>> = Vec::new();
    for (p, n) in paths.iter().zip(names) {
        raw.push(r.first(p)?.ok_or(format!("{n} 없음"))?);
    }
    let (mods, stats, tags, bases, cls) = (Table::new(&raw[0])?, Table::new(&raw[1])?, Table::new(&raw[2])?, Table::new(&raw[3])?, Table::new(&raw[4])?);
    // 베이스 수치 표 (첫 칸 = 베이스 줄 번호, 커뮤니티 스키마·2026-12-12 표 확인):
    // ArmourTypes 방어도 16·회피 20·에너지 보호막 24, ShieldTypes 막기 확률 16,
    // WeaponTypes 치명타(1/100 %) 16·공격 시간(ms) 36·물리 피해 최소 40·최대 44
    let by_base = |t: &Table, cols: &[usize]| -> HashMap<u64, Vec<i32>> {
        (0..t.rows).filter_map(|r| Some((t.key(r, 0)?, cols.iter().map(|&c| t.i32(r, c)).collect()))).collect()
    };
    let (armour_t, shield_t, weapon_t, fams) = (Table::new(&raw[5])?, Table::new(&raw[6])?, Table::new(&raw[7])?, Table::new(&raw[8])?);
    // 에센스: EssenceMods 에센스(0)·대상 묶음(16)·옵션(32, 비면 결과 후보 목록 72), 대상 묶음의 아이템 종류 목록(8),
    // Essences 첫 칸 = 베이스 줄 번호 (2026-12-12 표 확인)
    let (ess_mods, ess_cat, ess) = (Table::new(&raw[9])?, Table::new(&raw[10])?, Table::new(&raw[11])?);
    // 룬·소울 코어·우상: SoulCores 베이스(0)·레벨(16) / SoulCoreStats 룬(0)·장비 묶음(16)·
    // 스탯(32)·값(48)·결속됨 스탯(64)·값(80) / 장비 묶음 아이템 종류 목록(8)·범위(32: 0 무예 무기, 5 방어구, 8 목록대로;
    // 목록이 빈 'All'은 모든 장비) (2026-12-12 표 확인)
    let (cores, core_stats, core_cat) = (Table::new(&raw[12])?, Table::new(&raw[13])?, Table::new(&raw[14])?);
    let armour_of = by_base(&armour_t, &[16, 20, 24]);
    let block_of = by_base(&shield_t, &[16]);
    let weapon_of = by_base(&weapon_t, &[16, 36, 40, 44]);
    let tag_name = |k: u64| tags.string(k as usize, 0).unwrap_or_default();

    // 문구 틀
    let csd: Vec<String> = crate::statdesc::FILES.iter().flat_map(|f| csd_dirs(game).map(|d| format!("{d}{f}.csd"))).collect();
    let mut r = Reader::open(ggpk, &csd)?;
    let mut descs: Vec<(Vec<String>, crate::statdesc::Desc, Vec<String>)> = Vec::new();
    for pair in csd.chunks(2) {
        let Ok(Some(b)) = r.first(pair) else { continue };
        let units = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        let text: String = char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        descs.extend(crate::statdesc::parse_csd_named(text.trim_start_matches('\u{feff}')));
    }
    let mut by_stat: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (names, _, _)) in descs.iter().enumerate() {
        for n in names {
            by_stat.entry(n.as_str()).or_default().push(i);
        }
    }

    // 베이스 표: Id(0), 아이템 종류(8), 한글 이름(한글이 가장 다양한 칸), 태그 목록(고를 베이스에서 모두 유효한 태그 목록인 칸)
    let class_id = |row: usize| bases.key(row, 8).and_then(|k| cls.string(k as usize, 0)).unwrap_or_default();
    let class_ko = |row: usize| bases.key(row, 8).and_then(|k| cls.string(k as usize, 8)).unwrap_or_default();
    let picked: Vec<usize> = (0..bases.rows).filter(|&row| classes.contains(&class_id(row).as_str())).collect();
    if picked.is_empty() {
        return Err("고를 베이스가 없음".into());
    }
    let name_col = (8..bases.width.saturating_sub(7).min(160))
        .max_by_key(|&c| {
            let d: HashSet<String> = picked.iter().filter_map(|&r| bases.string(r, c)).filter(|s| has_hangul(s)).collect();
            (d.len(), std::cmp::Reverse(c))
        })
        .unwrap_or(32);
    let tags_col = (0..bases.width.saturating_sub(16))
        .max_by_key(|&c| {
            picked
                .iter()
                .filter(|&&row| {
                    let ks: Vec<u64> = bases.list(row, c, 16, |v, p| u64_at(v, p).ok());
                    !ks.is_empty() && ks.iter().all(|&k| (k as usize) < tags.rows)
                })
                .count()
        })
        .ok_or("태그 칸을 못 찾음")?;
    // 물려받는 태그: 베이스 표에는 자기 태그('str_shield')만 있고 'shield'·'armour'·'default'는 상위 정의 파일
    // (Metadata/Items/Armours/Shields/AbstractShield.it …)의 'tag = "…"'에서 물려받는다. 상위 경로 칸 = 'Metadata/'로
    // 시작하고 'Abstract'가 든 문자열 칸
    let parent_col = (8..bases.width.saturating_sub(7))
        .max_by_key(|&c| picked.iter().filter(|&&r| bases.string(r, c).is_some_and(|s| s.starts_with("Metadata/") && s.contains("Abstract"))).count())
        .unwrap_or(40);
    let mut inherited: HashMap<String, Vec<String>> = HashMap::new();
    for &row in &picked {
        let mut cur = bases.string(row, parent_col).unwrap_or_default();
        let start = cur.clone();
        if inherited.contains_key(&start) {
            continue;
        }
        let mut acc = Vec::new();
        for _ in 0..12 {
            if cur.is_empty() {
                break;
            }
            let p = vec![format!("{}.it", cur.to_lowercase())];
            let Ok(Some(b)) = Reader::open(ggpk, &p).and_then(|mut r| r.first(&p)) else { break };
            let text: String = if b.starts_with(&[0xff, 0xfe]) {
                char::decode_utf16(b[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]))).map(|c| c.unwrap_or(' ')).collect()
            } else {
                String::from_utf8_lossy(&b).into_owned()
            };
            let mut next = String::new();
            for l in text.lines().map(str::trim) {
                if let Some(rest) = l.strip_prefix("extends") {
                    next = rest.trim().trim_matches('"').to_string();
                }
                if let Some(rest) = l.strip_prefix("tag") {
                    if let Some(v) = rest.trim_start().strip_prefix('=') {
                        acc.push(v.trim().trim_matches('"').to_string());
                    }
                }
            }
            cur = if next == "nothing" { String::new() } else { next };
        }
        inherited.insert(start, acc);
    }
    let base_tags = |row: usize| -> Vec<String> {
        let mut t: Vec<String> = bases.list(row, tags_col, 16, |v, p| u64_at(v, p).ok().map(tag_name));
        t.extend(inherited.get(&bases.string(row, parent_col).unwrap_or_default()).cloned().unwrap_or_default());
        t.sort();
        t.dedup();
        t
    };
    let mut groups: Vec<((String, Vec<String>), usize)> = Vec::new();
    for &row in &picked {
        // 문화권 태그('ezomyte_basetype')는 옵션과 무관 — 묶음을 가르지 않는다. 팔지 않는 베이스(데모 …)는 뺀다
        let mut t: Vec<String> = base_tags(row).into_iter().filter(|t| !t.ends_with("_basetype")).collect();
        if t.iter().any(|t| t == "not_for_sale") {
            continue;
        }
        t.sort();
        let key = (class_id(row), t);
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(g) => g.1 = row,
            None => groups.push((key, row)),
        }
    }

    let family_of = |m: usize| mods.list(m, col::FAMILIES, 16, |v, p| u64_at(v, p).ok().and_then(|k| fams.string(k as usize, 0))).join("+");
    let stats_of = |m: usize| -> Vec<(String, i32, i32)> {
        (0..4)
            .filter_map(|i| {
                let k = mods.key(m, col::STATS[i])?;
                Some((stats.string(k as usize, 0)?, mods.i32(m, col::MINMAX + i * 8), mods.i32(m, col::MINMAX + i * 8 + 4)))
            })
            .collect()
    };
    let text_of = |m: usize| match render_mod(&stats_of(m), &descs, &by_stat, true, &|_: u32, _: Option<i64>| None) {
        Ok((l, ..)) => l.join(" / "),
        Err(e) => format!("[{e}]"),
    };
    // 게임 규칙: 옵션의 붙는 태그를 앞에서부터 보다가 아이템이 가진 첫 태그(모든 아이템은 'default')의 1·0
    let spawns = |m: usize, tags_of: &[String]| -> bool {
        let spawn: Vec<String> = mods.list(m, col::SPAWN_TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name));
        let on: Vec<i32> = mods.list(m, col::SPAWN_ON, 4, |v, p| u32_at(v, p).ok().map(|x| x as i32));
        spawn.iter().position(|t| t == "default" || tags_of.contains(t)).is_some_and(|i| on.get(i).copied().unwrap_or(0) != 0)
    };
    // 옵션 목록 요약: 묶음·종류마다 계층 수와 가장 높은 계층의 문장
    let summarize = |title: &str, ms: &[usize]| -> String {
        let mut by: Vec<(String, &'static str, usize, usize)> = Vec::new(); // (묶음, 접두·접미, 계층 수, 가장 높은 레벨의 옵션)
        for &m in ms {
            let (f, g) = (family_of(m), if mods.i32(m, col::GEN) == 1 { "접두" } else if mods.i32(m, col::GEN) == 2 { "접미" } else { "" });
            let shape: String = text_of(m).chars().filter(|c| !c.is_ascii_digit()).collect();
            match by.iter_mut().find(|b| b.0 == f && b.1 == g && text_of(b.3).chars().filter(|c| !c.is_ascii_digit()).collect::<String>() == shape) {
                Some(b) => {
                    b.2 += 1;
                    if mods.i32(m, col::LEVEL) > mods.i32(b.3, col::LEVEL) {
                        b.3 = m;
                    }
                }
                None => by.push((f, g, 1, m)),
            }
        }
        let mut out = format!("  {title} {}종 (옵션 {}개)\n", by.len(), ms.len());
        for (f, g, n, m) in by {
            out += &format!("    {g} {f} ×{n} (레벨 {}) {}\n", mods.i32(m, col::LEVEL), text_of(m));
        }
        out
    };

    let mut out = Vec::new();
    // 고유 옵션 시험 아이템은 아이템 종류마다 하나 (같은 종류의 다른 태그 묶음엔 같은 고유 옵션이 다시 붙는다)
    let mut unique_done: HashSet<String> = HashSet::new();
    // 고유 옵션은 종류마다 거의 같은 목록이 붙는다 (붙는 곳 전체를 붙이므로) — 문구 꼴이 같은 것은 (붙는 곳, 무기, 방어구)마다
    // 처음 나온 종류에서만 시험한다. 종류마다 갈리는 것은 로컬·전역(무기·방어구 속성)뿐이라 그 셋으로 나눈다.
    // 37종을 다 돌리면 고유만 종류마다 2,500–2,900개라 15분 걸리던 것 (2026-12-22). 최솟값판·최댓값판은 따로 센다
    let mut unique_shapes: HashSet<(i32, bool, bool, bool, String)> = HashSet::new();
    for ((cid, tags_of), row) in groups {
        let base_name = bases.string(row, name_col).unwrap_or_default();
        // 베이스의 옵션 붙는 곳 (BaseItemTypes 120: 장비 1, 경로석 6, 주얼 11, 서판 36 — 2026-12-12 표 확인)
        let dom = bases.i32(row, 120);
        let is_map = cid == "Map";
        // 1.0 경로석 옵션의 보상 스탯(…_final_from_map: 경로석 발견·희귀도·무리 규모·몬스터 효율 증폭)은 옵션 줄이 아니라
        // 위쪽 속성 줄로 합쳐 보인다고 보고 뺀다 (실제 1.0 경로석 복사 글로 확인 필요 — 2026-12-12)
        let shown = |st: Vec<(String, i32, i32)>| -> Vec<(String, i32, i32)> {
            if is_map { st.into_iter().filter(|s| !s.0.ends_with("_final_from_map")).collect() } else { st }
        };
        // 다른 옵션 목록: 훼손된(붙는 곳 28 접두·접미, 지도용 'Map…' 빼고) · 타락(붙는 곳 아이템, 생성 종류 5) ·
        // 희생의 오브(생성 종류는 고유, 옵션 태그 upgraded_corruption_mod) · 에센스
        let has_tag = |m: usize, want: &str| mods.list(m, col::TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name)).iter().any(|t| t == want);
        let pick = |dom: i32, gens: &[i32], tag: Option<&str>| -> Vec<usize> {
            (0..mods.rows)
                .filter(|&m| mods.i32(m, col::DOMAIN) == dom && gens.contains(&mods.i32(m, col::GEN)))
                .filter(|&m| (is_map || !mods.string(m, col::ID).unwrap_or_default().starts_with("Map")) && spawns(m, &tags_of))
                .filter(|&m| tag.is_none_or(|t| has_tag(m, t)))
                .collect()
        };
        // 희생의 오브는 이미 붙은 타락 옵션을 강화한다 — 이 아이템의 타락 옵션과 묶음이 같은 것만
        // (주얼용 'CorruptionUpgradeJewel…'은 붙는 태그가 default뿐이라 묶음으로 걸러야 한다)
        let corrupt = pick(dom, &[5], None);
        let corrupt_fams: HashSet<String> = corrupt.iter().map(|&m| family_of(m)).collect();
        let upgrade: Vec<usize> = pick(dom, &[3], Some("upgraded_corruption_mod")).into_iter().filter(|&m| corrupt_fams.contains(&family_of(m))).collect();
        let desecrated = pick(28, &[1, 2], None);
        // 영향(스루드의 완력 …): 아이템이 영향 태그(destruction)를 얻어야 붙는 접두·접미 — 일반 태그로는 안 붙는 것만
        let mut influenced_tags = tags_of.clone();
        influenced_tags.push("destruction".into());
        let influence: Vec<usize> = (0..mods.rows)
            .filter(|&m| mods.i32(m, col::DOMAIN) == dom && matches!(mods.i32(m, col::GEN), 1 | 2))
            .filter(|&m| spawns(m, &influenced_tags) && !spawns(m, &tags_of))
            .collect();
        let mut pools = summarize("영향 (destruction)", &influence) + &summarize("훼손된 속성", &desecrated) + &summarize("타락", &corrupt) + &summarize("희생의 오브", &upgrade);
        let class_row = bases.key(row, 8);
        let mut ess_lines: Vec<String> = Vec::new();
        let mut ess_ms: Vec<usize> = Vec::new();
        for r in 0..ess_mods.rows {
            let Some(c) = ess_mods.key(r, 16) else { continue };
            let classes_in: Vec<u64> = ess_cat.list(c as usize, 8, 16, |v, p| u64_at(v, p).ok());
            if !class_row.is_some_and(|k| classes_in.contains(&k)) {
                continue;
            }
            let name = ess_mods.key(r, 0).and_then(|e| ess.key(e as usize, 0)).and_then(|b| bases.string(b as usize, name_col)).unwrap_or_default();
            let targets: Vec<usize> = match ess_mods.key(r, 32) {
                Some(m) => vec![m as usize],
                None => ess_mods.list(r, 72, 16, |v, p| u64_at(v, p).ok().map(|k| k as usize)),
            };
            // 에센스도 베이스에 맞는 판만 붙는다 (강화의 에센스: 민첩 방패엔 회피만). 붙는 태그가 'default'뿐인
            // 에센스 전용 옵션은 그 1·0과 상관없이 붙는다
            let own_tags = |m: usize| mods.list(m, col::SPAWN_TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name)).iter().any(|t| t != "default");
            for m in targets.into_iter().filter(|&m| m < mods.rows && (!own_tags(m) || spawns(m, &tags_of))) {
                let g = if mods.i32(m, col::GEN) == 1 { "접두" } else { "접미" };
                ess_lines.push(format!("    {g} {name}: {} ({})", text_of(m), mods.string(m, col::ID).unwrap_or_default()));
                if !ess_ms.contains(&m) {
                    ess_ms.push(m);
                }
            }
        }
        ess_lines.sort();
        ess_lines.dedup();
        pools += &format!("  에센스 {}개\n{}\n", ess_lines.len(), ess_lines.join("\n"));
        // 룬: 장비 묶음이 이 베이스를 덮는 줄마다 효과와 결속됨 효과
        let in_cat = |c: usize| -> bool {
            let listed: Vec<u64> = core_cat.list(c, 8, 16, |v, p| u64_at(v, p).ok());
            if class_row.is_some_and(|k| listed.contains(&k)) {
                return true;
            }
            let has = |t: &str| tags_of.iter().any(|x| x == t);
            match core_cat.i32(c, 32) {
                5 => has("armour"),
                // 무예 무기 = 무기 중 마법봉·지팡이·셉터가 아닌 것 (짐작 — 방패 점검엔 안 쓰임)
                0 => has("weapon") && !["wand", "staff", "sceptre"].iter().any(|t| has(t)),
                // 'All' = 모든 장비 (옵션 붙는 곳이 장비인 베이스 — 주얼·경로석·서판엔 룬 자리가 없다)
                _ => dom == 1 && listed.is_empty() && core_cat.string(c, 0).as_deref() == Some("All"),
            }
        };
        let render = |st: Vec<(String, i32, i32)>| match render_mod(&st, &descs, &by_stat, true, &|_: u32, _: Option<i64>| None) {
            Ok((l, ..)) => l.join(" / "),
            Err(e) => format!("[{e}]"),
        };
        // 룬 하나의 효과가 장비 묶음 여러 줄에 나뉠 수 있다 (능력치 룬: 'All' 줄에 효과, 'Armour' 줄에 결속됨) — 룬마다 합친다
        let mut runes: std::collections::BTreeMap<(i32, String), (Vec<String>, Vec<String>, Vec<(String, i32, i32)>)> = Default::default();
        for r in 0..core_stats.rows {
            if !core_stats.key(r, 16).is_some_and(|c| in_cat(c as usize)) {
                continue;
            }
            let Some(core) = core_stats.key(r, 0).map(|k| k as usize).filter(|&k| k < cores.rows) else { continue };
            let name = cores.key(core, 0).and_then(|b| bases.string(b as usize, name_col)).unwrap_or_default();
            let pairs = |sc: usize, vc: usize| -> Vec<(String, i32, i32)> {
                let ks: Vec<u64> = core_stats.list(r, sc, 16, |v, p| u64_at(v, p).ok());
                let vs: Vec<i32> = core_stats.list(r, vc, 4, |v, p| u32_at(v, p).ok().map(|x| x as i32));
                ks.iter().zip(vs).filter_map(|(&k, v)| Some((stats.string(k as usize, 0)?, v, v))).collect()
            };
            let (own, bonded) = (pairs(32, 48), pairs(64, 80));
            let e = runes.entry((cores.i32(core, 16), name)).or_default();
            if !own.is_empty() {
                e.0.push(render(own.clone()));
                e.2.extend(own);
            }
            if !bonded.is_empty() {
                e.1.push(render(bonded));
            }
        }
        pools += &format!("  룬·소울 코어·우상 {}개\n", runes.len());
        for ((level, name), (own, bonded, _)) in &runes {
            pools += &format!("    {name} (레벨 {level}): {}", own.join(" / "));
            if !bonded.is_empty() {
                pools += &format!("  | 결속됨: {}", bonded.join(" / "));
            }
            pools += "\n";
        }
        for pick_max in [false, true] {
            let mut body = String::new();
            let mut list = Vec::new();
            // 붙인 지역 방어 옵션이 만드는 방어 수치 (방어도·회피·에너지 보호막): 베이스에 없던 수치도 옵션이 붙으면
            // 게임이 그 속성 줄을 보여 준다 — 앱은 그 줄로 '(특정)' 옵션을 가린다
            let mut implied = [false; 3];
            let mut skipped = Vec::new();
            for m in 0..mods.rows {
                if mods.i32(m, col::DOMAIN) != dom || !matches!(mods.i32(m, col::GEN), 1 | 2) {
                    continue;
                }
                let spawn: Vec<String> = mods.list(m, col::SPAWN_TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name));
                let on: Vec<i32> = mods.list(m, col::SPAWN_ON, 4, |v, p| u32_at(v, p).ok().map(|x| x as i32));
                // 모든 아이템은 'default' 태그를 가진다
                let first = spawn.iter().position(|t| t == "default" || tags_of.contains(t));
                if first.is_none_or(|i| on.get(i).copied().unwrap_or(0) == 0) {
                    continue;
                }
                let id = mods.string(m, col::ID).unwrap_or_default();
                let st: Vec<(String, i32, i32)> = (0..4)
                    .filter_map(|i| {
                        let k = mods.key(m, col::STATS[i])?;
                        Some((stats.string(k as usize, 0)?, mods.i32(m, col::MINMAX + i * 8), mods.i32(m, col::MINMAX + i * 8 + 4)))
                    })
                    .collect();
                let st = shown(st);
                match render_mod(&st, &descs, &by_stat, pick_max, lookup) {
                    Ok((lines, expect, range)) if !lines.is_empty() => {
                        let kind = if mods.i32(m, col::GEN) == 1 { "접두어" } else { "접미어" };
                        let name = mods.string(m, col::NAME).filter(|n| !n.is_empty()).unwrap_or_else(|| "이름 없음".into());
                        body += &format!("{{ {kind} 속성 부여 \"{name}\" (등급: 1) }}\n{}\n", lines.join("\n"));
                        for (n, ..) in st.iter().filter(|s| s.0.starts_with("local_")) {
                            implied[0] |= n.contains("physical_damage_reduction") || n.contains("armour");
                            implied[1] |= n.contains("evasion");
                            implied[2] |= n.contains("energy_shield");
                        }
                        let family = mods.list(m, col::FAMILIES, 16, |v, p| u64_at(v, p).ok().and_then(|k| fams.string(k as usize, 0))).join("+");
                        let sel = vec![format!("mod:{}", list.len())];
                        list.push(AffixMod { id, lines, expect, range, kind: if kind == "접두어" { "접두" } else { "접미" }, family, section: "explicit", sel });
                    }
                    Ok(_) => skipped.push((id, "줄 없음".into())),
                    Err(e) => skipped.push((id, e)),
                }
            }
            // 속성 줄: 베이스 수치 표에서 (이름은 게임 문구)
            let first = |v: &[String], d: &str| v.first().cloned().unwrap_or_else(|| d.to_string());
            let prop_named = |w: &str| labels.props.iter().find(|p| p.contains(w)).cloned().unwrap_or_else(|| w.to_string());
            let key = row as u64;
            let mut props = String::new();
            if let Some(b) = block_of.get(&key).filter(|b| b[0] > 0) {
                props += &format!("{}: {}%\n", prop_named("막기"), b[0]);
            }
            let def = armour_of.get(&key).cloned().unwrap_or_else(|| vec![0; 3]);
            for (i, name) in [first(&labels.armour, "방어도"), first(&labels.evasion, "회피"), first(&labels.energy_shield, "에너지 보호막")].iter().enumerate() {
                if def[i] > 0 || implied[i] {
                    props += &format!("{name}: {}\n", if def[i] > 0 { def[i] } else { 100 });
                }
            }
            if let Some(w) = weapon_of.get(&key) {
                if w[3] > 0 {
                    props += &format!("{}: {}-{}\n", first(&labels.phys, "물리 피해"), w[2], w[3]);
                }
                props += &format!("{}: {:.2}%\n", prop_named("치명타"), w[0] as f64 / 100.0);
                if w[1] > 0 {
                    props += &format!("{}: {:.2}\n", first(&labels.aps, "초당 공격 횟수"), 1000.0 / w[1] as f64);
                }
            }
            // 경로석: 등급 줄 (베이스 이름 '경로석 (16등급)'의 수) — 앱은 이 줄로 지도인지 안다
            if is_map {
                let tier: String = base_name.chars().filter(|c| c.is_ascii_digit()).collect();
                let head = labels.map_tier.iter().find(|h| h.contains("경로석")).cloned().unwrap_or_else(|| "경로석 등급:".into());
                props += &format!("{head} {tier}\n");
            }
            let props = if props.is_empty() { String::new() } else { format!("{props}--------\n") };
            let text = format!("아이템 종류: {}\n아이템 희귀도: 희귀\n시험 아이템\n{base_name}\n--------\n{props}아이템 레벨: 86\n--------\n{body}", class_ko(row));
            let label = format!("{cid}_{}_{}", tags_of.iter().filter(|t| *t != "default").cloned().collect::<Vec<_>>().join("+"), if pick_max { "max" } else { "min" });
            out.push(AffixItem { label, text: text.trim_end().to_string(), mods: list, skipped, pools: if pick_max { String::new() } else { pools.clone() } });

            // 추가 아이템: 에센스·훼손된 속성(접두·접미 자리라 일반 머리말 → 거래소 explicit) ·
            // 타락·희생의 오브('{ 타락 향상 }' → 거래소 enchant) · 룬(줄 끝 '(rune)' → rune). 결속됨 효과는 거래소 구역이 없어 뺀다
            let (mut body, mut list, mut skipped) = (String::new(), Vec::new(), Vec::new());
            let (mut n_mod, mut n_emod, mut n_tmod) = (0, 0, 0);
            let mut enchant_body = String::new();
            let mut rune_body = String::new();
            let ench_head = labels.enchant_header.iter().find(|h| h.contains("타락")).cloned().unwrap_or_else(|| "타락 향상".into());
            for (m, what) in ess_ms.iter().map(|&m| (m, "에센스")).chain(desecrated.iter().map(|&m| (m, "훼손"))).chain(influence.iter().map(|&m| (m, "영향"))).chain(corrupt.iter().map(|&m| (m, "타락"))).chain(upgrade.iter().map(|&m| (m, "희생"))) {
                let id = mods.string(m, col::ID).unwrap_or_default();
                match render_mod(&shown(stats_of(m)), &descs, &by_stat, pick_max, lookup) {
                    Ok((lines, expect, range)) if !lines.is_empty() => {
                        let family = family_of(m);
                        if matches!(what, "에센스" | "훼손" | "영향") {
                            let kind = if mods.i32(m, col::GEN) == 1 { "접두어" } else { "접미어" };
                            let name = mods.string(m, col::NAME).filter(|n| !n.is_empty()).unwrap_or_else(|| "이름 없음".into());
                            body += &format!("{{ {kind} 속성 부여 \"{name}\" (등급: 1) }}\n{}\n", lines.join("\n"));
                            list.push(AffixMod { id, lines, expect, range, kind: what, family, section: "explicit", sel: vec![format!("mod:{n_mod}")] });
                            n_mod += 1;
                        } else {
                            enchant_body += &format!("{{ {ench_head} }}\n{}\n", lines.join("\n"));
                            let sel = (0..lines.len()).map(|k| format!("emod:{}", n_emod + k)).collect();
                            n_emod += lines.len();
                            list.push(AffixMod { id, lines, expect, range, kind: what, family, section: "enchant", sel });
                        }
                    }
                    Ok(_) => skipped.push((id, "줄 없음".into())),
                    Err(e) => skipped.push((id, e)),
                }
            }
            for ((_, name), (_, _, own)) in &runes {
                if own.is_empty() {
                    continue;
                }
                match render_mod(own, &descs, &by_stat, pick_max, lookup) {
                    Ok((lines, expect, range)) if !lines.is_empty() => {
                        for l in &lines {
                            rune_body += &format!("{l} (rune)\n");
                        }
                        let sel = (0..lines.len()).map(|k| format!("tmod:{}", n_tmod + k)).collect();
                        n_tmod += lines.len();
                        list.push(AffixMod { id: name.clone(), lines, expect, range, kind: "룬", family: String::new(), section: "rune", sel });
                    }
                    Ok(_) => skipped.push((name.clone(), "줄 없음".into())),
                    Err(e) => skipped.push((name.clone(), e)),
                }
            }
            // 게임 복사 글 차례: 인챈트 · 룬 · (구분선) · 일반 옵션
            let mods_part = format!("{enchant_body}--------\n{rune_body}--------\n{body}");
            let text = format!("아이템 종류: {}\n아이템 희귀도: 희귀\n시험 아이템\n{base_name}\n--------\n{props}아이템 레벨: 86\n--------\n{mods_part}", class_ko(row));
            let label = format!("{cid}_{}_extra_{}", tags_of.iter().filter(|t| *t != "default").cloned().collect::<Vec<_>>().join("+"), if pick_max { "max" } else { "min" });
            out.push(AffixItem { label, text: text.trim_end().to_string(), mods: list, skipped, pools: String::new() });

            // 고유 옵션 아이템 (생성 종류 3, 희생의 오브 강화 옵션 빼고): 고유 아이템마다 어떤 옵션이 붙는지는 클라이언트
            // 표에 없어 종류의 옵션 붙는 곳 전체를 붙인다. '(특정)' 옵션은 그 수치가 의미 있는 베이스에만 —
            // 방어 수치(방어도·회피·에너지 보호막·막기)는 방어구, 나머지 특정 옵션은 무기. 문구 꼴이 같은 것은 하나만
            // (2026-12-21: 고유에만 있는 '(-40-+40)' 범위를 전수 점검이 못 잡아서 추가)
            if unique_done.contains(&cid) {
                continue;
            }
            let is_weapon = weapon_of.contains_key(&key);
            let is_armour = def.iter().any(|&v| v > 0) || block_of.contains_key(&key);
            let defence_local = |n: &str| ["armour", "evasion", "energy_shield", "physical_damage_reduction", "block"].iter().any(|w| n.contains(w));
            let (mut body, mut list, mut skipped) = (String::new(), Vec::new(), Vec::new());
            // 고유 옵션은 저절로 붙는 옵션이 아니라 붙는 태그 검사(spawns)를 하지 않는다
            let uniques = (0..mods.rows)
                .filter(|&m| mods.i32(m, col::DOMAIN) == dom && mods.i32(m, col::GEN) == 3)
                .filter(|&m| is_map || !mods.string(m, col::ID).unwrap_or_default().starts_with("Map"));
            for m in uniques {
                if has_tag(m, "upgraded_corruption_mod") {
                    continue;
                }
                let id = mods.string(m, col::ID).unwrap_or_default();
                let st = shown(stats_of(m));
                if st.iter().any(|s| s.0.starts_with("local_") && !(if defence_local(&s.0) { is_armour } else { is_weapon })) {
                    continue;
                }
                match render_mod(&st, &descs, &by_stat, pick_max, lookup) {
                    Ok((lines, expect, range)) if !lines.is_empty() => {
                        let shape: String = lines.join("\n").chars().filter(|c| !c.is_ascii_digit()).collect();
                        if !unique_shapes.insert((dom, is_weapon, is_armour, pick_max, shape)) {
                            continue;
                        }
                        body += &format!("{{ 고유 속성 부여 }}\n{}\n", lines.join("\n"));
                        let sel = vec![format!("mod:{}", list.len())];
                        list.push(AffixMod { id, lines, expect, range, kind: "고유", family: family_of(m), section: "explicit", sel });
                    }
                    Ok(_) => skipped.push((id, "줄 없음".into())),
                    Err(e) => skipped.push((id, e)),
                }
            }
            if pick_max {
                unique_done.insert(cid.clone());
            }
            if list.is_empty() {
                continue;
            }
            let text = format!("아이템 종류: {}\n아이템 희귀도: 고유\n시험 고유\n{base_name}\n--------\n{props}아이템 레벨: 86\n--------\n{body}", class_ko(row));
            let label = format!("{cid}_unique_{}", if pick_max { "max" } else { "min" });
            out.push(AffixItem { label, text: text.trim_end().to_string(), mods: list, skipped, pools: String::new() });
        }
    }
    Ok(out)
}

/// GGPK 색인의 모든 파일 경로 (점검용: 이름을 모르는 표 찾기). 색인 = 번들 이름들 · 파일 기록(20바이트) ·
/// 경로 묶음 기록(해시 8, 위치 4, 크기 4, 하위 크기 4) · 압축된 경로 문자열 번들.
/// 경로 문자열: u32 번호가 0이면 '바탕 모드' 전환, 바탕 모드에선 조각을 모으고, 아니면 (번호-1)번 조각 뒤에 이어 경로 하나
pub(crate) fn list_paths(ggpk: &Path) -> R<Vec<String>> {
    let (mut g, root) = Ggpk::open(ggpk)?;
    let (off, size) = g.find(root, "Bundles2/_.index.bin")?;
    let index = Bundle::open(&mut g, off, size)?;
    let total = index.total;
    let mut s = Stream::new(&mut g, index);
    let mut used = 0usize;
    let nb = s.u32()? as usize;
    used += 4;
    let skip = |s: &mut Stream, n: usize| -> R<()> {
        let mut b = vec![0u8; n.min(1 << 20)];
        let mut left = n;
        while left > 0 {
            let k = left.min(b.len());
            s.read(&mut b[..k])?;
            left -= k;
        }
        Ok(())
    };
    for _ in 0..nb {
        let l = s.u32()? as usize;
        skip(&mut s, l + 4)?;
        used += 4 + l + 4;
    }
    let nf = s.u32()? as usize;
    skip(&mut s, nf * 20)?;
    used += 4 + nf * 20;
    let nr = s.u32()? as usize;
    used += 4;
    let mut reps = Vec::with_capacity(nr);
    let mut rec = [0u8; 20];
    for _ in 0..nr {
        s.read(&mut rec)?;
        reps.push((u32_at(&rec, 8)? as usize, u32_at(&rec, 12)? as usize));
    }
    used += nr * 20;
    let mut inner = vec![0u8; total - used];
    s.read(&mut inner)?;
    // 안쪽 번들 (머리 60바이트: 풀린 크기 20, 블록 수 36, 블록 크기 40, 그다음 블록마다 압축 크기)
    let all = u64_at(&inner, 20)? as usize;
    let blocks = u32_at(&inner, 36)? as usize;
    let gran = u32_at(&inner, 40)? as usize;
    let mut data = Vec::with_capacity(all);
    let mut p = 60 + blocks * 4;
    let mut ex = oozextract::Extractor::new();
    for i in 0..blocks {
        let cs = u32_at(&inner, 60 + i * 4)? as usize;
        let n = gran.min(all - i * gran);
        let mut buf = vec![0u8; n];
        ex.read_from_slice(&inner[p..p + cs], &mut buf).map_err(|e| format!("압축 풀기: {e:?}"))?;
        data.extend_from_slice(&buf);
        p += cs;
    }
    let mut out = Vec::new();
    for (o, n) in reps {
        let (mut q, end) = (o, (o + n).min(data.len()));
        let mut base = false;
        let mut parts: Vec<String> = Vec::new();
        while q + 4 <= end {
            let idx = u32_at(&data, q)? as usize;
            q += 4;
            if idx == 0 {
                base = !base;
                if base {
                    parts.clear();
                }
                continue;
            }
            let z = data[q..end].iter().position(|&c| c == 0).unwrap_or(end - q);
            let mut txt = String::from_utf8_lossy(&data[q..q + z]).into_owned();
            q += z + 1;
            if let Some(pre) = parts.get(idx - 1) {
                txt = format!("{pre}{txt}");
            }
            if base {
                parts.push(txt);
            } else {
                out.push(txt);
            }
        }
    }
    Ok(out)
}

#[test]
#[ignore]
fn list_tables() {
    let g = std::path::PathBuf::from(std::env::var("POE2_GGPK").unwrap());
    let pat = std::env::var("PAT").unwrap_or_else(|_| "weight".into()).to_lowercase();
    let all = list_paths(&g).unwrap();
    println!("경로 {}개", all.len());
    for p in all.iter().filter(|p| p.to_lowercase().contains(&pat) && p.to_lowercase().starts_with("data/")) {
        println!("  {p}");
    }
}
