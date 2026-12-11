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
        let magic = (4..dat.len().saturating_sub(8))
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
/// POE2는 붙는 태그(158) 뒤에 가중치 목록이 없다 (표 전체를 훑어 개수가 같은 칸이 없음 — 2026-12-12)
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
    let mut descs: Vec<(Vec<String>, crate::statdesc::Desc)> = Vec::new();
    for pair in csd.chunks(2) {
        let Ok(Some(b)) = r.first(pair) else { continue };
        let units = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        let text: String = char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        descs.extend(crate::statdesc::parse_csd_named(text.trim_start_matches('\u{feff}')));
    }
    // 스탯 이름 → 그 스탯이 든 항목들
    let mut by_stat: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (names, _)) in descs.iter().enumerate() {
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
        let spawn_tags: Vec<String> = mods.list(row, col::SPAWN_TAGS, 16, |v, p| u64_at(v, p).ok().map(tag_name));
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
            let (names, d) = &descs[di];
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
                lines.push(fill(&l.0, &ranges));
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
