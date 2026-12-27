//! 거래소 정의 데이터 (static 품목·아이템 목록·옵션 사전, 장비 판정).
//!
//! 거래소는 변경 여부를 알려주지 않는다(ETag·Last-Modified 없음) — 확인하려면 어차피 전부
//! 받아야 하므로 유효기간(24시간) + 리그 변경으로 신선도를 맞춘다.
//! 원본을 통째로 들고 있지 않고 쓰는 필드만 골라 담는다 (메모리).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;

use crate::cache::Cache;
use crate::net::{now, Http};
use crate::watcher::Game;

/// 거래소 정의를 다시 받는 주기. 거래소가 정의에 주는 캐시 기한(max-age=14400)과 같게 4시간 —
/// 바뀌었는지 미리 알려 주는 머리말(ETag)이 없어 받아 봐야 안다. 패치 직후 사전이 늦게 채워져도 4시간 안에 따라간다 (2026-12-12)
pub const DEFS_TTL: f64 = 4.0 * 3600.0;
/// 영어 옵션 사전을 못 받았을 때 다시 시도할 때까지 (그동안 시세를 새로 받을 때마다 조르지 않게)
const EN_RETRY: f64 = 3600.0;
/// 정의 캐시에서 영어 옵션 사전의 종류 이름
const EN_STATS: &str = "stats_en";
/// 정의 캐시에서 영어 아이템 목록의 종류 이름 (고유 이름을 poe.ninja의 영어 이름과 잇는다)
const EN_ITEMS: &str = "items_en";

pub fn api_name(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "trade",
        Game::Poe2 => "trade2",
    }
}

pub fn game_key(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "poe1",
        Game::Poe2 => "poe2",
    }
}

/// 정의 한 종류의 원문. 디스크가 신선하면 디스크, 아니면 받아서 남긴다.
/// offline이면 기한·리그를 보지 않고 디스크만 쓴다 (시험·비교용).
/// 정의 4종 중 하나라도 하루가 지났거나(또는 없거나) 다른 리그 것이면 true — get_def가 새로 받을 조건과 같다
pub fn needs_refresh(cache: &Cache, game: Game, league: Option<&str>) -> bool {
    let stamps = cache.def_stamps(game_key(game));
    ["static", "items", "stats", "filters", EN_STATS, EN_ITEMS].iter().any(|kind| {
        match stamps.get(&format!("{}|{kind}", game_key(game))) {
            None => true,
            Some((ts, lg)) => {
                let same_league = lg.as_deref().is_none_or(|l| l.is_empty()) || league.is_none() || lg.as_deref() == league;
                !(same_league && now() - ts < DEFS_TTL)
            }
        }
    })
}

/// 디스크 항목: (받은 시각, 받을 때의 리그, 원문)
type DiskDef = (f64, Option<String>, Box<RawValue>);

/// `disk`: 정의 파일에서 미리 꺼낸 이 종류 (Defs::load가 파일을 한 번만 읽어 나눠 준다)
pub fn get_def(http: Option<&Http>, cache: &Cache, game: Game, kind: &str, league: Option<&str>, disk: Option<DiskDef>) -> Option<Box<RawValue>> {
    let key = format!("{}|{kind}", game_key(game));
    if let Some((ts, lg, raw)) = &disk {
        let same_league = lg.as_deref().is_none_or(|l| l.is_empty()) || league.is_none() || lg.as_deref() == league;
        if http.is_none() || (same_league && now() - ts < DEFS_TTL) {
            return disk.map(|d| d.2);
        }
        let _ = raw;
    }
    let http = http?;
    let fresh = http.trade_get(&format!("/api/{}/data/{kind}", api_name(game))).ok();
    let result = fresh.and_then(|v| serde_json::value::to_raw_value(&v["result"]).ok());
    match result {
        Some(raw) if raw.get() != "null" => {
            cache.save_def(&key, league, &raw);
            Some(raw)
        }
        // 받지 못했으면 낡은 디스크라도 쓴다 (없는 것보다 낫다)
        _ => disk.map(|d| d.2),
    }
}

/// 글로벌(영어) 거래소의 옵션 사전 원문. 리그와 상관없이 하루 단위로 남긴다.
/// 못 받으면 낡은 것을 쓰고(없으면 빈 사전), 한 시간 뒤에 다시 받아 본다.
pub fn get_en_stats(http: Option<&Http>, cache: &Cache, game: Game, disk: Option<DiskDef>) -> Option<Box<RawValue>> {
    get_en(http, cache, game, "stats", disk)
}

/// 글로벌(영어) 거래소의 정의 한 종류 ('stats' · 'items'). 받는 규칙은 get_en_stats와 같다
pub(crate) fn get_en(http: Option<&Http>, cache: &Cache, game: Game, kind: &str, disk: Option<DiskDef>) -> Option<Box<RawValue>> {
    let key = format!("{}|{kind}_en", game_key(game));
    if let Some((ts, _, _)) = &disk {
        if http.is_none() || now() - ts < DEFS_TTL {
            return disk.map(|d| d.2);
        }
    }
    let http = http?;
    let url = format!("https://www.pathofexile.com/api/{}/data/{kind}", api_name(game));
    let fresh = http
        .get(&url, 20)
        .ok()
        .filter(|r| r.status == 200)
        .and_then(|r| r.json())
        .and_then(|v| serde_json::value::to_raw_value(&v["result"]).ok())
        .filter(|r| r.get().starts_with('['));
    match fresh {
        Some(raw) => {
            cache.save_def(&key, None, &raw);
            Some(raw)
        }
        None => {
            let old = disk.map(|d| d.2);
            let empty = RawValue::from_string("[]".into()).ok()?;
            cache.save_def_at(&key, None, old.as_deref().unwrap_or(&empty), now() - DEFS_TTL + EN_RETRY);
            crate::log!("  영어 정의({kind})를 받지 못했습니다 (한 시간 뒤 다시)");
            old
        }
    }
}

#[derive(Deserialize)]
struct StaticCat {
    #[serde(default)]
    id: String,
    #[serde(default)]
    entries: Vec<StaticEntry>,
}

#[derive(Deserialize)]
struct StaticEntry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    text: String,
    /// 그림 주소 ('/gen/image/{base64 JSON}/…') — 클라이언트 그림 경로가 들어 있다
    #[serde(default)]
    image: Option<String>,
}

#[derive(Deserialize)]
pub struct ItemCat {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub entries: Vec<ItemEntry>,
}

#[derive(Deserialize, Default)]
pub struct ItemFlags {
    #[serde(default)]
    pub unique: bool,
}

#[derive(Deserialize)]
pub struct ItemEntry {
    #[serde(default, rename = "type")]
    pub type_: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub disc: Option<String>,
    #[serde(default)]
    pub flags: ItemFlags,
}

/// static 품목 하나 (화폐·조각·에센스·점술 카드 …)
pub struct StaticItem {
    pub name: String,
    pub id: String,
    pub cat: String,
    /// 클라이언트 그림 경로 ('art/2ditems/currency/currencyrerollrare.dds') — icons.rs
    pub art: Option<String>,
}

#[cfg_attr(test, derive(Default))]
pub struct Defs {
    /// static 품목 (거래소가 준 순서 — 같은 id를 가진 이름 중 앞의 것을 고르는 데 순서가 쓰인다)
    pub statics: Vec<StaticItem>,
    static_index: HashMap<String, usize>,
    pub items: Vec<ItemCat>,
    equip_types: HashSet<String>,
    /// 베이스 이름 (긴 것부터)
    pub types_by_len: Vec<String>,
    /// 옵션 스탯 사전: 거래소 구역 id → 사전 (pseudo·mercenary 말고 전부).
    /// 'desecrated'(훼손)는 담지 않는다 — 거래소의 explicit 조건이 훼손된 옵션까지 잡는다
    /// (2026-11-30 실검색: 마법봉 '추가 냉기 피해 22 이상' 훼손만 3,372 = 훼손+일반 동시 3,372)
    pub stats: HashMap<String, StatTables>,
    /// 글로벌(영어) 거래소의 같은 사전 — 게임 데이터의 영어 문장으로 번호를 찾는다 (번호는 한국과 같다).
    /// 못 받았으면 비어 있다 (그러면 한글 문구 틀 → 기존 대조만).
    pub en_stats: HashMap<String, StatTables>,
    /// 용병 소환장의 스킬·보조 젬 문구 → 스탯 id들 (거래소 '용병' 구역). 문구 그대로만 대조한다.
    /// 같은 문구가 두 id인 것이 있다 ('재의 전령') — 그때는 둘 중 하나로 건다.
    pub merc: HashMap<String, Vec<String>>,
    /// 검색 범위 카테고리: (공백 뺀 이름, 옵션 id, 표시 이름) — 거래소가 준 순서
    pub categories: Vec<(String, String, String)>,
    category_index: HashMap<String, usize>,
    /// 옵션이 아닌 표식 문구 → (종류 misc/pseudo, id)
    pub flags: HashMap<String, (String, String)>,
    pseudo_flags: Vec<(String, (String, String))>,
    /// 엔드게임 필터 (id, 이름, 도움말) — map_bonus '경로석 출현 확률', map_iir '경로석 IIR'(아이템 희귀도 증가) …
    /// 경로석 보상 합계 속성 줄을 이 필터로 검색한다
    pub map_filters: Vec<(String, String, String)>,
    /// 고유 (한글 이름, 한글 베이스) → (영어 이름, 영어 베이스). poe.ninja 고유 시세를 찾는 다리.
    /// 한국·글로벌 거래소의 고유 목록은 같은 차례다 (2026-12-21 확인: POE2 846개·POE1 1,572개, 묶음·베이스 대응 모두 일치)
    pub unique_en: HashMap<(String, String), (String, String)>,
}

/// 옵션 문구 → 스탯 id 사전.
/// 원문 / 숫자를 #으로 / 부호까지 뗀 형태 / 무기·방어구 전용 '(특정)' 변형을 따로 담는다.
#[derive(Default)]
pub struct StatTables {
    pub raw: HashMap<String, String>,
    pub norm: HashMap<String, String>,
    pub local: HashMap<String, String>,
    /// 수량 표현('#개', '#마리')을 뺀 형태 → id. 다른 방법으로 못 찾을 때만 쓴다.
    /// 사전에는 1개일 때 문구('지역에 추가 금고 존재')만 있고 게임은 '지역에 추가 금고 25개 존재'로
    /// 보여 주는 옵션이 있다. 뺀 형태가 둘 이상의 스탯을 가리키면 넣지 않는다.
    pub nocount: HashMap<String, String>,
    /// 스탯 id → 사전 문구 (로컬은 '(특정)'을 뗀 것). 문구 틀로 느슨하게 찾았을 때 고정 숫자가 맞는지 본다.
    pub text_of: HashMap<String, String>,
    /// 둘 이상의 스탯에 붙은 문구 ('1초마다 # 마나 상실'이 번호 둘) — 문구만으로는 어느 스탯인지 모른다
    pub dup: HashSet<String>,
    /// 거래소 구역 이름 ('explicit' …) — 계산한 번호로 'explicit.stat_N'을 만든다
    pub section: String,
}

pub const LOCAL_SUFFIX: &str = "(특정)"; // 무기·방어구 전용 옵션 표기 (영문 Local)

impl StatTables {
    /// 문구 목록으로 사전 하나 (영어 거래소 사전은 로컬 표기가 ' (Local)')
    pub fn build(entries: Vec<(String, String)>, local_suffix: &str) -> StatTables {
        let mut t = StatTables::default();
        t.add_with(entries, local_suffix);
        t.finish();
        t
    }

    fn add(&mut self, entries: Vec<(String, String)>) {
        self.add_with(entries, LOCAL_SUFFIX)
    }

    fn add_with(&mut self, entries: Vec<(String, String)>, local_suffix: &str) {
        for (text, sid) in entries {
            // 여러 줄 문구 중에 줄 끝·앞에 공백이 남은 항목이 있다. 파서는 줄마다 다듬으므로
            // 그대로 두면 영영 못 찾는다 → 다듬은 형태도 넣는다.
            let trimmed: String = text.split('\n').map(str::trim).collect::<Vec<_>>().join("\n");
            let forms: Vec<&str> = if trimmed != text { vec![&text, &trimmed] } else { vec![&text] };
            for form in forms {
                let plain = form.strip_suffix(local_suffix).unwrap_or(form).trim_end();
                self.text_of.entry(sid.clone()).or_insert_with(|| plain.to_string());
                let table = if form.ends_with(local_suffix) { &self.local } else { &self.raw };
                let key = form.strip_suffix(local_suffix).unwrap_or(form);
                if table.get(key).is_some_and(|s| *s != sid) {
                    self.dup.insert(key.to_string());
                }
                if let Some(base) = form.strip_suffix(local_suffix) {
                    self.local.entry(base.to_string()).or_insert_with(|| sid.clone());
                    self.local.entry(norm_nums(base)).or_insert_with(|| sid.clone());
                } else {
                    self.raw.entry(form.to_string()).or_insert_with(|| sid.clone());
                    self.norm.entry(norm_nums(form)).or_insert_with(|| sid.clone());
                }
            }
        }
    }

    /// 부호를 뗀 형태도 찾을 수 있게 넣는다. 단 그 형태가 둘 이상의 스탯을 가리키면
    /// (냉기 저항 +#% / -#%처럼 뜻이 반대인 짝) 넣지 않는다 — 엉뚱한 옵션보다 못 찾는 편이 낫다.
    fn finish(&mut self) {
        for from_local in [false, true] {
            let table = if from_local { &self.local } else { &self.raw };
            let mut buckets: HashMap<String, HashSet<String>> = HashMap::new();
            for (form, sid) in table {
                buckets.entry(loose_nums(form)).or_default().insert(sid.clone());
            }
            let target = if from_local { &mut self.local } else { &mut self.norm };
            for (lk, sids) in buckets {
                if sids.len() == 1 {
                    target.entry(lk).or_insert_with(|| sids.into_iter().next().unwrap());
                }
            }
        }
        let mut buckets: HashMap<String, HashSet<String>> = HashMap::new();
        for (form, sid) in &self.raw {
            buckets.entry(strip_counts(form)).or_default().insert(sid.clone());
        }
        for (k, sids) in buckets {
            if sids.len() == 1 && !k.is_empty() {
                self.nocount.insert(k, sids.into_iter().next().unwrap());
            }
        }
    }
}

/// 영어 거래소 옵션 사전 원문 → 구역별 사전 (로컬 표기 ' (Local)')
pub fn en_tables(raw: &str) -> HashMap<String, StatTables> {
    #[derive(Deserialize)]
    struct Sec {
        #[serde(default)]
        id: String,
        #[serde(default)]
        entries: Vec<Ent>,
    }
    #[derive(Deserialize)]
    struct Ent {
        #[serde(default)]
        id: String,
        #[serde(default)]
        text: String,
    }
    let Ok(secs) = serde_json::from_str::<Vec<Sec>>(raw) else { return HashMap::new() };
    secs.into_iter()
        .filter(|s| !matches!(s.id.as_str(), "pseudo" | "mercenary"))
        .map(|s| {
            let entries =
                s.entries.into_iter().filter(|e| !e.id.is_empty() && !e.text.is_empty()).map(|e| (e.text, e.id)).collect();
            (s.id, StatTables::build(entries, " (Local)"))
        })
        .collect()
}

/// `re.sub(r"\d+(?:\.\d+)?", "#", text)` — 숫자를 #으로 (수치만 다른 문구를 같게)
pub fn norm_nums(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            out.push('#');
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// norm_nums에 더해 수치 앞 부호까지 없앤다: `re.sub(r"[+-]#", "#", ...)`.
/// 사전 표기가 들쭉날쭉해서다 ('모든 주문 스킬 레벨 #' / '… 레벨 +#').
pub fn loose_nums(text: &str) -> String {
    norm_nums(text).replace("+#", "#").replace("-#", "#")
}

/// 수량 표현을 뺀 형태: '지역에 추가 금고 25개 존재' → '지역에 추가 금고 존재'.
/// 숫자 뒤에 붙는 단위('개', '마리')만 숫자째로 뺀다 — '+25%'처럼 단위가 아닌 숫자는 #으로 남긴다.
/// 확률도 같은 식으로 뺀다: 확률이 100%면 게임은 '#%의 확률로'를 빼고 보여 준다
/// ('몬스터가 공격 명중 시 힘줄 절단 유발' ↔ 사전 '몬스터가 공격 명중 시 #%의 확률로 힘줄 절단 유발').
pub fn strip_counts(text: &str) -> String {
    let mut s = loose_nums(text);
    for unit in ["#%의 확률로", "# %의 확률로", "#% 확률로", "#개", "# 개", "#마리", "# 마리"] {
        s = s.replace(unit, "");
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 고유 이름 다리: 묶음마다 고유만 차례로 짝짓는다. 묶음의 고유 수가 다르면(한쪽에만 새 고유) 그 묶음은 건너뛴다.
/// 짝의 베이스가 서로 어긋나면(같은 영어 베이스가 다른 한글 베이스로) 차례가 밀린 것 — 그 묶음은 버린다
fn unique_bridge(ko: &[ItemCat], en: &[ItemCat]) -> HashMap<(String, String), (String, String)> {
    let uniques = |c: &ItemCat| -> Vec<(String, String)> {
        c.entries.iter().filter(|e| e.flags.unique).map(|e| (e.name.clone().unwrap_or_default(), e.type_.clone())).collect()
    };
    let mut out = HashMap::new();
    for k in ko {
        let Some(e) = en.iter().find(|e| e.id == k.id) else { continue };
        let (ku, eu) = (uniques(k), uniques(e));
        if ku.len() != eu.len() {
            continue;
        }
        let mut base: HashMap<&str, &str> = HashMap::new();
        if ku.iter().zip(&eu).any(|(a, b)| *base.entry(b.1.as_str()).or_insert(a.1.as_str()) != a.1) {
            continue;
        }
        out.extend(ku.into_iter().zip(eu));
    }
    out
}

/// 거래소 아이템 목록에서 '장비'인 묶음. 이 베이스를 가진 아이템은 이름이 무엇이든
/// 화폐 교환소 품목이 아니다 (고유 허리띠 '인내'가 점술 카드 '인내'로 넘어가던 문제).
const EQUIP_GROUPS: [&str; 7] = ["accessory", "armour", "weapon", "jewel", "flask", "tincture", "heistequipment"];

impl Defs {
    pub fn load(http: Option<&Http>, cache: &Cache, game: Game, league: Option<&str>) -> Option<Defs> {
        // 정의 파일은 한 번만 읽고 종류별로 나눠 준다 (예전엔 종류마다 파일 전체를 다시 읽었다)
        let gk = game_key(game);
        let mut disk = cache.load_defs(gk);
        let mut take = |kind: &str| disk.remove(&format!("{gk}|{kind}"));
        let (d_static, d_items, d_stats, d_filters, d_en, d_en_items) = (take("static"), take("items"), take("stats"), take("filters"), take(EN_STATS), take(EN_ITEMS));
        let statics_raw = get_def(http, cache, game, "static", league, d_static)?;
        let items_raw = get_def(http, cache, game, "items", league, d_items)?;
        let stats_raw = get_def(http, cache, game, "stats", league, d_stats);
        let filters_raw = get_def(http, cache, game, "filters", league, d_filters);
        let en_raw = get_en_stats(http, cache, game, d_en);
        let en_items_raw = get_en(http, cache, game, "items", d_en_items);

        let cats: Vec<StaticCat> = serde_json::from_str(statics_raw.get()).ok()?;
        let mut statics = Vec::new();
        let mut static_index = HashMap::new();
        for cat in cats {
            for e in cat.entries {
                if e.id.is_empty() || e.text.is_empty() || static_index.contains_key(&e.text) {
                    continue; // 같은 이름은 앞의 것
                }
                static_index.insert(e.text.clone(), statics.len());
                let art = e.image.as_deref().and_then(crate::icons::art_of_image);
                statics.push(StaticItem { name: e.text, id: e.id, cat: cat.id.clone(), art });
            }
        }
        if statics.is_empty() {
            return None; // 빈 표를 굳히지 않는다 — 받은 뒤에도 '화폐 없음'으로 남는다
        }
        let items: Vec<ItemCat> = serde_json::from_str(items_raw.get()).ok()?;
        let equip_types = items
            .iter()
            .filter(|c| EQUIP_GROUPS.contains(&c.id.as_str()))
            .flat_map(|c| c.entries.iter().map(|e| e.type_.clone()))
            .filter(|t| !t.is_empty())
            .collect();
        // 마법 아이템 이름에서 베이스를 뽑을 때: 이름에 들어 있는 가장 긴 베이스
        let mut types: Vec<String> =
            items.iter().flat_map(|c| c.entries.iter().map(|e| e.type_.clone())).filter(|t| !t.is_empty()).collect();
        types.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then(a.cmp(b)));
        types.dedup();

        let mut defs = Defs {
            statics,
            static_index,
            items,
            equip_types,
            types_by_len: types,
            stats: HashMap::new(),
            en_stats: HashMap::new(),
            merc: HashMap::new(),
            categories: Vec::new(),
            category_index: HashMap::new(),
            flags: HashMap::new(),
            map_filters: Vec::new(),
            pseudo_flags: Vec::new(),
            unique_en: HashMap::new(),
        };
        if let Some(raw) = stats_raw {
            defs.load_stats(raw.get());
        }
        if let Some(raw) = filters_raw {
            defs.load_filters(raw.get());
        }
        if let Some(raw) = en_raw {
            defs.en_stats = en_tables(raw.get());
        }
        if let Some(en) = en_items_raw.and_then(|r| serde_json::from_str::<Vec<ItemCat>>(r.get()).ok()) {
            defs.unique_en = unique_bridge(&defs.items, &en);
        }
        Some(defs)
    }

    fn load_stats(&mut self, raw: &str) {
        #[derive(Deserialize)]
        struct Sec {
            #[serde(default)]
            id: String,
            #[serde(default)]
            entries: Vec<Ent>,
        }
        #[derive(Deserialize)]
        struct Ent {
            #[serde(default)]
            id: String,
            #[serde(default)]
            text: String,
        }
        let Ok(secs) = serde_json::from_str::<Vec<Sec>>(raw) else { return };
        let mut pseudo_flags: Vec<(String, (String, String))> = Vec::new();
        for sec in secs {
            if sec.id == "pseudo" {
                // '사냥꾼 아이템' 같은 영향력 표식은 pseudo 스탯으로 검색한다
                for e in &sec.entries {
                    if e.id.starts_with("pseudo.pseudo_has_") && e.id.ends_with("_influence") {
                        let name = e.text.split(" 영향력").next().unwrap_or("").trim();
                        if !name.is_empty() {
                            pseudo_flags.push((format!("{name} 아이템"), ("pseudo".into(), e.id.clone())));
                        }
                    }
                }
                continue;
            }
            if sec.id == "mercenary" {
                for e in sec.entries.into_iter().filter(|e| !e.id.is_empty() && !e.text.is_empty()) {
                    self.merc.entry(e.text).or_default().push(e.id);
                }
                continue;
            }
            // 나머지 구역은 모두 담는다 — 클립보드 꼬리표('(rune)'·'(crafted)' …)가 곧 구역 이름이라
            // 어느 구역이 쓰일지 미리 정하지 않는다 (POE2 'skill'은 '스킬 부여:' 줄)
            let entries: Vec<(String, String)> =
                sec.entries.into_iter().filter(|e| !e.id.is_empty() && !e.text.is_empty()).map(|e| (e.text, e.id)).collect();
            let t = self.stats.entry(sec.id.clone()).or_default();
            t.section = sec.id;
            t.add(entries);
        }
        for t in self.stats.values_mut() {
            t.finish();
        }
        // misc 필터 다음에 pseudo를 덮어쓴다 — 필터를 읽은 뒤에 넣도록 보관
        self.pseudo_flags = pseudo_flags;
    }

    fn load_filters(&mut self, raw: &str) {
        let Ok(groups) = serde_json::from_str::<Value>(raw) else { return };
        for g in groups.as_array().into_iter().flatten() {
            let gid = g["id"].as_str().unwrap_or("");
            for f in g["filters"].as_array().into_iter().flatten() {
                if gid == "map_filters" {
                    if let (Some(fid), Some(text)) = (f["id"].as_str(), f["text"].as_str()) {
                        let tip = f["tip"].as_str().unwrap_or("");
                        self.map_filters.push((fid.to_string(), text.trim().to_string(), tip.trim().to_string()));
                    }
                }
                if gid == "misc_filters" {
                    // '작열의 총주교 아이템' 같은 표식은 misc 필터
                    if let (Some(text), Some(fid)) = (f["text"].as_str(), f["id"].as_str()) {
                        self.flags.insert(text.trim().to_string(), ("misc".into(), fid.to_string()));
                    }
                }
                if gid == "type_filters" && f["id"].as_str() == Some("category") {
                    for o in f["option"]["options"].as_array().into_iter().flatten() {
                        if let (Some(id), Some(text)) = (o["id"].as_str(), o["text"].as_str()) {
                            let flat = text.replace(' ', "");
                            if !self.category_index.contains_key(&flat) {
                                self.category_index.insert(flat.clone(), self.categories.len());
                                self.categories.push((flat, id.to_string(), text.to_string()));
                            }
                        }
                    }
                }
            }
        }
        for (k, v) in std::mem::take(&mut self.pseudo_flags) {
            self.flags.insert(k, v);
        }
    }

    pub fn category_by_flat(&self, flat: &str) -> Option<(&str, &str)> {
        self.category_index.get(flat).map(|&i| (self.categories[i].1.as_str(), self.categories[i].2.as_str()))
    }

    /// misc 필터 id의 이름 ('mutated' → POE1 '삿된 아이템' / POE2 '함양된 바알 고유')
    pub fn misc_text(&self, id: &str) -> Option<&str> {
        self.flags.iter().find(|(_, (k, f))| k == "misc" && f == id).map(|(t, _)| t.as_str())
    }

    pub fn static_of(&self, name: &str) -> Option<&StaticItem> {
        self.static_index.get(name).map(|&i| &self.statics[i])
    }

    /// 베이스가 장비(장신구·방어구·무기·주얼·플라스크)인지.
    /// 고유 지도·성역 유물·고유 조각은 이름이 같아도 진짜 같은 물건이라 교환소로 가는 게 맞다 —
    /// 이들의 베이스는 장비 묶음이 아니어서 여기서 걸리지 않는다.
    /// 이 베이스의 고유 이름들 (거래소 목록 차례). 지금은 안 나오는 유산 전용 항목은 뺀다
    pub fn uniques_of(&self, base: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in self.items.iter().flat_map(|c| &c.entries) {
            if e.flags.unique && e.type_ == base && e.disc.as_deref() != Some("legacy") {
                if let Some(n) = e.name.as_ref().filter(|n| !n.is_empty() && !out.contains(n)) {
                    out.push(n.clone());
                }
            }
        }
        out
    }

    pub fn is_equipment(&self, base_type: &str) -> bool {
        !base_type.is_empty() && self.equip_types.contains(base_type)
    }
}

/// 글로벌 거래소에서 영어 옵션 사전을 실제로 받아 본다 (요청 2번) — 두 번째는 캐시에서.
/// `EN_CACHE=<빈 폴더> cargo test --release en_stats_online -- --ignored --nocapture`
#[cfg(test)]
mod en_online {
    use super::*;

    #[test]
    #[ignore]
    fn en_stats_online() {
        let Ok(dir) = std::env::var("EN_CACHE") else { return };
        let cache = Cache::new(std::path::PathBuf::from(dir));
        let http = Http::new().unwrap();
        for game in [Game::Poe1, Game::Poe2] {
            let t0 = std::time::Instant::now();
            let raw = get_en_stats(Some(&http), &cache, game, None).expect("받기");
            let got = t0.elapsed();
            let t1 = std::time::Instant::now();
            let again = get_en_stats(Some(&http), &cache, game, cache.load_defs(game_key(game)).remove(&format!("{}|{EN_STATS}", game_key(game)))).expect("캐시");
            let tables = en_tables(again.get());
            assert_eq!(raw.get(), again.get());
            let counts: Vec<(String, usize)> =
                ["explicit", "implicit", "fractured", "enchant"].iter().map(|s| (s.to_string(), tables.get(*s).map_or(0, |t| t.text_of.len()))).collect();
            println!(
                "{}: 원문 {:.1}MB, 받기 {:.1}초, 캐시+표 {:.2}초, 스탯 {counts:?}",
                game.label(),
                raw.get().len() as f64 / 1e6,
                got.as_secs_f64(),
                t1.elapsed().as_secs_f64()
            );
            assert!(tables.get("explicit").is_some_and(|t| t.text_of.len() > 1000));
            assert!(!needs_en(&cache, game));
        }
    }

    fn needs_en(cache: &Cache, game: Game) -> bool {
        cache.def_stamps(game_key(game)).get(&format!("{}|{EN_STATS}", game_key(game))).is_none_or(|(ts, _)| now() - ts >= DEFS_TTL)
    }
}

/// 캐시 나누기 점검: 예전 통합 정의·집계 파일이 있는 폴더 복사본에서 게임별로 옮겨 읽는다
/// `SPLIT_DIR=<캐시 복사본> cargo test --release split_defs_digest -- --ignored --nocapture`
#[cfg(test)]
mod split_check {
    use super::*;

    #[test]
    #[ignore]
    fn split_defs_digest() {
        let Ok(dir) = std::env::var("SPLIT_DIR") else { return };
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        for game in [Game::Poe1, Game::Poe2] {
            let t = std::time::Instant::now();
            let d = Defs::load(None, &cache, game, None).expect("정의");
            println!(
                "{}: 정의 읽기 {:.3}초 · 화폐 {} · 옵션 구역 {} · 영어 구역 {} · 예전 정의 파일 남음 {}",
                game.label(), t.elapsed().as_secs_f64(), d.statics.len(), d.stats.len(), d.en_stats.len(),
                cache.path("defs_cache.json").exists()
            );
            let n = cache.load_hours(&format!("{}|", game_key(game))).len();
            println!("  집계 시간대 {n}개 · 예전 집계 파일 남음 {}", cache.path("digest_cache.json").exists());
        }
    }
}

#[cfg(test)]
mod unique_list {
    use super::*;

    /// 베이스의 고유 목록: 다른 베이스·고유 아닌 것·유산 전용은 빼고, 같은 이름은 한 번만
    #[test]
    fn uniques_of_base() {
        let e = |name: &str, base: &str, disc: Option<&str>, unique: bool| ItemEntry {
            type_: base.into(),
            text: None,
            name: Some(name.into()),
            disc: disc.map(str::to_string),
            flags: ItemFlags { unique },
        };
        let entries = vec![
            e("가", "주얼", None, true),
            e("나", "주얼", Some("legacy"), true),
            e("가", "주얼", None, true),
            e("다", "반지", None, true),
            e("", "주얼", None, false),
            e("라", "주얼", None, true),
        ];
        let d = Defs { items: vec![ItemCat { id: "jewel".into(), entries }], ..Default::default() };
        assert_eq!(d.uniques_of("주얼"), ["가", "라"]);
        assert!(d.uniques_of("목걸이").is_empty());
    }
}
