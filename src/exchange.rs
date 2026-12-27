//! 인게임 화폐 교환소 시세, poe.ninja 시세, 교환소 품목 ↔ 이름 잇기.
//!
//! 인게임 데이터는 아이템을 내부 메타데이터 id로만 표기하므로 이름 다리를 놓는다:
//!   한국어 이름 →(한국 static)→ id →(글로벌 static)→ 영문 이름 →(RePoE)→ 메타데이터 id
//! RePoE가 신규 아이템을 아직 모르면 영문 이름과 메타데이터 id의 단어를 대조해 잇는다.
//!
//! 나뉜 일:
//!   `Warm`   — 작업 스레드가 들고 있는 원재료(시간별 집계·대응표). 통신은 여기서만 한다.
//!   `Prices` — 거기서 만든 읽기 전용 결과. 조회 스레드는 이것만 본다 (통신 없음, 잠금 짧음).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::cache::{ordered_map, Cache};
use crate::defs::{game_key, Defs};
use crate::net::{now, quote, Http};
use crate::watcher::Game;

const CX_BASE: &str = "https://web.poecdn.com/api/currency-exchange";
const NINJA_BASE: &str = "https://poe.ninja";
const NINJA_DOCS_URL: &str = "https://poe.ninja/docs/api";
pub const DIGEST_HOURS: i64 = 24; // 인게임 집계를 최대 몇 시간치까지 볼지
const META_TTL: f64 = 7.0 * 24.0 * 3600.0; // 이름↔메타데이터 대응은 거의 안 변한다
const INDEX_TTL: f64 = 1800.0; // poe.ninja 색인
const NINJA_TYPES_TTL: f64 = 24.0 * 3600.0;
// 지나간 시간대 파일은 1년짜리 캐시 헤더를 단 불변 자료라 CDN이 받아 준다. 동시 24개까지
// 눌러 봤지만 429도 제한 헤더도 없었다. 그래도 브라우저가 호스트당 여는 수(6)를 크게 넘길
// 이유가 없어 8개로 묶는다. 한 번이라도 제한을 맞으면 그 뒤로는 하나씩.
const CX_WORKERS: usize = 8;
const CX_MAX_BACKOFF: f64 = 30.0;
const CX_RETRIES: u32 = 2;

/// 교환 타입 고정 목록 (poe.ninja 문서). 문서에서 읽은 목록을 앞에 더해 쓴다 —
/// poe.ninja는 리그 중에도 분류를 새로 만든다 (3.27 Covens의 'Thread').
fn ninja_types_base(game: Game) -> &'static [&'static str] {
    match game {
        Game::Poe1 => &[
            "Currency", "Fragment", "Runegraft", "AllflameEmber", "Tattoo", "Omen", "DjinnCoin", "Ducat",
            "EnshroudingCrystal", "DivinationCard", "Artifact", "Oil", "DeliriumOrb", "Scarab", "Astrolabe",
            "Fossil", "Resonator", "Essence",
        ],
        Game::Poe2 => &[
            "Currency", "Fragments", "Abyss", "UncutGems", "LineageSupportGems", "Essences", "SoulCores",
            "Idols", "Runes", "Ritual", "Expedition", "Delirium", "Breach", "Verisium",
        ],
    }
}

/// poe.ninja 고유 아이템 시세 종류 (창고 매물 시세 stash/current/item/overview — 교환 시세와 주소가 다르다).
/// 2026-12-21 사이트가 부르는 주소로 확인 (POE2 유물은 'UniqueSanctumRelics')
fn ninja_unique_types(game: Game) -> &'static [&'static str] {
    match game {
        Game::Poe1 => &["UniqueWeapon", "UniqueArmour", "UniqueAccessory", "UniqueFlask", "UniqueJewel", "UniqueMap", "UniqueRelic", "UniqueTincture"],
        Game::Poe2 => &[
            "UniqueWeapons", "UniqueArmours", "UniqueAccessories", "UniqueFlasks", "UniqueCharms", "UniqueJewels", "UniqueSanctumRelics",
            "UniqueTablets",
        ],
    }
}

/// poe.ninja 고유 줄의 열쇠: 'u|영어 이름|영어 베이스|링크|변형' (POE1은 링크·변형마다 줄이 따로다)
pub fn ninja_unique_key(name: &str, base: &str, links: Option<u64>, variant: &str) -> String {
    format!("u|{name}|{base}|{}|{variant}", links.map(|l| l.to_string()).unwrap_or_default())
}

fn global_static(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "https://www.pathofexile.com/api/trade/data/static",
        Game::Poe2 => "https://www.pathofexile.com/api/trade2/data/static",
    }
}

fn repoe_base_items(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "https://repoe-fork.github.io/base_items.min.json",
        Game::Poe2 => "https://repoe-fork.github.io/poe2/base_items.min.json",
    }
}

/// 기준 화폐: POE1 카오스, POE2 엑잘
pub fn pivot_id(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "chaos",
        Game::Poe2 => "exalted",
    }
}

pub fn unit_ko(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "카오스",
        Game::Poe2 => "엑잘",
    }
}

// ---------------- 영문 이름 ↔ 메타데이터 id 단어 대조 ----------------
// 'Ritual Thread' ↔ 'Metadata/Items/Threads/ThreadRitual'처럼 순서만 다르고 단어가 같은 경우가
// 많다. 정답을 아는 대응 1,548개로 재 보니 틀린 판정이 0개였다 — 대부분은 단어가 안 맞아
// 판단을 보류하고(카오스 오브 = CurrencyRerollRare), 맞을 때만 잇는다.

const NAME_STOP: [&str; 7] = ["of", "the", "s", "a", "an", "and", "to"];
const META_NOISE: [&str; 7] = ["currency", "item", "items", "fragment", "fragments", "map", "maps"];

/// `re.findall(r"[A-Za-z0-9]+", text.replace("'", ""))` 소문자, 불용어 제외
pub fn name_words(text: &str) -> HashSet<String> {
    text.replace('\'', "")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .filter(|w| !NAME_STOP.contains(&w.as_str()))
        .collect()
}

/// 마지막 경로 조각을 낙타 표기 단어로 쪼갠다:
/// `re.findall(r"[A-Z]+(?=[A-Z][a-z])|[A-Z]?[a-z]+|[A-Z]+|[0-9]+", last)`
pub fn meta_words(meta: &str) -> HashSet<String> {
    let last = meta.rsplit('/').next().unwrap_or(meta);
    let c: Vec<char> = last.chars().collect();
    let mut out = HashSet::new();
    let mut i = 0;
    while i < c.len() {
        let start = i;
        if c[i].is_ascii_uppercase() {
            let mut j = i;
            while j < c.len() && c[j].is_ascii_uppercase() {
                j += 1;
            }
            let run = j - i;
            let lower_next = j < c.len() && c[j].is_ascii_lowercase();
            if run >= 2 && lower_next {
                i = j - 1; // 'XMLParser' → 'XML' + 'Parser'
            } else if run == 1 && lower_next {
                while j < c.len() && c[j].is_ascii_lowercase() {
                    j += 1;
                }
                i = j; // 'Thread'
            } else {
                i = j; // 'XP', 'T'
            }
        } else if c[i].is_ascii_lowercase() {
            while i < c.len() && c[i].is_ascii_lowercase() {
                i += 1;
            }
        } else if c[i].is_ascii_digit() {
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
        } else {
            i += 1;
            continue;
        }
        let w: String = c[start..i].iter().collect::<String>().to_ascii_lowercase();
        if !NAME_STOP.contains(&w.as_str()) {
            out.insert(w);
        }
    }
    out
}

/// 영문 이름과 단어가 같은 메타데이터 id가 딱 하나면 그것. 애매하면 None.
pub fn guess_meta_by_words<'a>(en_name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let want = name_words(en_name);
    if want.is_empty() {
        return None;
    }
    let cands: Vec<(&str, HashSet<String>)> = candidates.into_iter().map(|m| (m, meta_words(m))).collect();
    let exact: Vec<&str> = cands.iter().filter(|(_, w)| *w == want).map(|(m, _)| *m).collect();
    if !exact.is_empty() {
        return if exact.len() == 1 { Some(exact[0]) } else { None };
    }
    let loose: Vec<&str> = cands
        .iter()
        .filter(|(_, w)| want.is_subset(w) && w.difference(&want).all(|x| META_NOISE.contains(&x.as_str())))
        .map(|(m, _)| *m)
        .collect();
    if loose.len() == 1 { Some(loose[0]) } else { None }
}

// ---------------- 마켓 ----------------

/// 메타데이터 id 문자열 ↔ 번호. 시간대마다 되풀이되는 문자열을 하나만 들고 있는다.
#[derive(Clone, Default)]
pub struct Interner {
    names: Vec<String>,
    index: HashMap<String, u32>,
}

impl Interner {
    pub fn id(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let i = self.names.len() as u32;
        self.names.push(s.to_string());
        self.index.insert(s.to_string(), i);
        i
    }
    pub fn get(&self, s: &str) -> Option<u32> {
        self.index.get(s).copied()
    }
    pub fn name(&self, i: u32) -> &str {
        &self.names[i as usize]
    }
}

/// 교환소 마켓 한 개(한 시간치) — 24바이트 (메타데이터 id를 번호로 바꿔 문자열을 들고 있지 않는다).
#[derive(Clone, Copy, Debug)]
pub struct Market {
    pub a: u32,
    pub b: u32,
    pub va: u64,
    pub vb: u64,
}

impl Market {
    pub fn has(&self, m: u32) -> bool {
        self.a == m || self.b == m
    }
    pub fn other(&self, m: u32) -> u32 {
        if m == self.a { self.b } else { self.a }
    }
    pub fn volume(&self, m: u32) -> u64 {
        if m == self.a { self.va } else { self.vb }
    }
}

/// 마켓에서 item 1개당 unit 가격 (평균, item 거래량)
fn market_stats(m: &Market, item: u32, unit: u32) -> Option<(f64, u64)> {
    let got = m.volume(item);
    if got == 0 {
        return None;
    }
    let avg = m.volume(unit) as f64 / got as f64;
    if avg == 0.0 { None } else { Some((avg, got)) }
}

/// 메타데이터 id → 기준 화폐 환산 가격. 기준과 직접 짝이 없는 화폐는 이미 값을 아는
/// 화폐를 거쳐 단계적으로 채운다 (거래량 많은 경로 우선).
fn chaos_rates(markets: &[Market], pivot: u32) -> HashMap<u32, f64> {
    let mut rates = HashMap::from([(pivot, 1.0)]);
    let mut ordered: Vec<&Market> = markets.iter().collect();
    ordered.sort_by_key(|m| std::cmp::Reverse(m.va.max(m.vb))); // 안정 정렬
    for _ in 0..3 {
        let mut changed = false;
        for m in &ordered {
            for (x, y) in [(m.a, m.b), (m.b, m.a)] {
                if rates.contains_key(&x) && !rates.contains_key(&y) {
                    if let Some((avg, _)) = market_stats(m, y, x) {
                        rates.insert(y, avg * rates[&x]);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    rates
}

#[derive(Deserialize)]
struct CxFile<'a> {
    #[serde(default, borrow)]
    markets: Vec<CxMarket<'a>>,
}

#[derive(Deserialize)]
struct CxMarket<'a> {
    #[serde(default, borrow)]
    league: Cow<'a, str>,
    #[serde(default, borrow)]
    market_pair: Vec<Cow<'a, str>>,
    #[serde(default, borrow)]
    volume_traded: HashMap<Cow<'a, str>, f64>,
}

enum HourFetch {
    Got(Vec<(String, String, u64, u64)>),
    /// 아직 안 나온 시간대(404)이거나 실패
    Missing,
    /// 요청 제한 — 이만큼 물러난다
    Backoff(f64),
}

// ---------------- 결과 (조회 스레드가 읽는 것) ----------------

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct NinjaLine {
    pub p: Option<f64>,
    #[serde(default)]
    pub v: Option<f64>,
    /// 7일 변동 % (sparkline totalChange)
    pub c: Option<f64>,
    /// 하루 변동 % — sparkline의 하루 단위 점 중 마지막 둘 (예전 캐시엔 없다)
    #[serde(default)]
    pub d: Option<f64>,
    /// 고유 줄의 그림 경로 ('art/2ditems/….dds') — 미확인 고유 창
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i: Option<String>,
}

/// 인게임 교환소에서 체결이 있었던 가장 최근 한 시간의 시세
#[derive(Debug, Clone)]
pub struct IngameRate {
    pub avg: f64,
    /// 그 시간 이 품목 거래 수 — 기본 화폐(엑잘·카오스·신성) 짝과 가격을 낸 짝을 모두 더해
    pub volume: u64,
    /// 그 시간 거래액 (기준 화폐 환산) — volume과 같은 짝들
    pub value: f64,
    pub unit_ko: &'static str,
    pub ago_hours: i64,
    pub via_other: bool, // 기본 화폐(엑잘·카오스·신성) 짝이 없어 다른 화폐 경유로 환산
    pub is_pivot: bool,  // 기준 화폐 자체 (신성 1개당 값으로 본다)
    /// 이보다 앞선 시간대에도 거래가 있다 (시세 창 [◀ 이전 시간])
    pub older: bool,
    /// 가장 많이 거래된 기본 화폐 짝이 기준 화폐가 아니면 (그 화폐 id, 그 짝의 1개 평균값 — 환산 전).
    /// 시세 창이 이 화폐로 보여 준다 (팔 때 무엇으로 팔지 바로 보이게, 2026-12-22 사용자 요청)
    pub pair: Option<(&'static str, f64)>,
}

/// poe.ninja 집계 시세 (인게임 데이터가 없을 때의 대안)
#[derive(Debug, Clone)]
pub struct MarketRate {
    pub price: f64,
    pub unit_ko: &'static str,
    pub is_pivot: bool,
    pub volume_value: f64,
    pub primary_ko: &'static str,
    /// 거래 규모를 세는 화폐 id (POE1 카오스 / POE2 신성)
    pub primary_id: &'static str,
}

pub struct Prices {
    pub game: Game,
    pub league: String,
    pub defs: Arc<Defs>,
    meta: Arc<HashMap<String, Vec<String>>>,
    en: Arc<HashMap<String, String>>,
    intern: Arc<Interner>,
    /// 최신순 (시각, 그 시간 마켓)
    pub window: Vec<(i64, Arc<Vec<Market>>)>,
    present: HashSet<u32>,
    pivot: Option<u32>,
    rates: HashMap<u32, f64>,
    ninja: Arc<HashMap<String, NinjaLine>>,
    exch_cats: HashSet<String>,
    /// 다 받은 결과인가. false면 디스크에 남은 것·최신 1시간치로 먼저 만든 중간 결과 —
    /// 여기 없다고 '거래 없음'이나 '교환소 품목 아님'으로 단정하면 안 된다.
    pub complete: bool,
}

impl Prices {
    /// 이름의 메타데이터 후보 중 실제 마켓에 있는 것 (없으면 None — 마켓이 없으니 값도 없다)
    fn resolve(&self, name: &str) -> Option<u32> {
        let cands = self.meta.get(name)?;
        cands.iter().filter_map(|m| self.intern.get(m)).find(|i| self.present.contains(i))
    }

    /// static id(chaos/divine 등)에 해당하는 메타데이터 번호. static 순서에서 처음 맞는 이름.
    fn pivot_meta(&self, static_id: &str) -> Option<u32> {
        let item = self.defs.statics.iter().find(|s| s.id == static_id && self.meta.contains_key(&s.name))?;
        self.resolve(&item.name)
    }

    pub fn has_ingame(&self) -> bool {
        !self.window.is_empty() && self.pivot.is_some()
    }

    pub fn has_ninja(&self) -> bool {
        !self.ninja.is_empty()
    }

    /// poe.ninja 줄 (교환 시세는 static id, 고유는 ninja_unique_key)
    pub fn ninja_line(&self, key: &str) -> Option<&NinjaLine> {
        self.ninja.get(key)
    }

    pub fn ninja_unique_count(&self) -> usize {
        self.ninja.keys().filter(|k| k.starts_with("u|")).count()
    }

    /// poe.ninja 고유 줄들: 이 영어 이름·베이스의 (링크, 변형, 줄)
    pub fn ninja_uniques(&self, name: &str, base: &str) -> Vec<(Option<u64>, &str, &NinjaLine)> {
        let pre = format!("u|{name}|{base}|");
        self.ninja
            .iter()
            .filter_map(|(k, l)| {
                let (links, variant) = k.strip_prefix(&pre)?.split_once('|')?;
                Some((links.parse().ok(), variant, l))
            })
            .collect()
    }

    /// 인게임 화폐 교환소에서 거래되는 품목인지 (static 카테고리 단위)
    pub fn is_exchangeable(&self, name: &str) -> bool {
        self.defs.static_of(name).is_some_and(|s| self.exch_cats.contains(&s.cat))
    }

    /// 이 품목 자체가 교환소에 나온 적이 있는가 (poe.ninja 교환 시세 또는 인게임 집계 창 안의 체결).
    /// 묶음(카테고리)이 교환소 품목이어도 낱개는 아닌 것이 있다 — '조각' 묶음의 초대('백열하는 초대')는
    /// 교환소에서 거래되지 않고 일반 거래소에서만 팔린다.
    pub fn seen_on_exchange(&self, name: &str) -> bool {
        let in_ninja = self.defs.static_of(name).is_some_and(|s| self.ninja.contains_key(&s.id));
        in_ninja
            || self.meta.get(name).is_some_and(|c| {
                c.iter().any(|m| self.intern.get(m).is_some_and(|i| self.present.contains(&i)))
            })
    }

    /// 대응표에 없는 품목을 즉석에서 잇는다 (단어 대조 → POE1은 시세 역추적). 저장은 안 한다 —
    /// 작업 스레드가 30분마다 전체를 다시 잇는다.
    fn learn(&self, name: &str) -> Option<u32> {
        let known: HashSet<String> = self.meta.values().flatten().cloned().collect();
        let free: Vec<&str> =
            self.present.iter().map(|&i| self.intern.name(i)).filter(|m| !known.contains(*m)).collect();
        if let Some(en) = self.en.get(name) {
            if let Some(m) = guess_meta_by_words(en, free.iter().copied()) {
                return self.intern.get(m);
            }
        }
        if self.game == Game::Poe1 { self.learn_by_price(name, &known) } else { None }
    }

    /// poe.ninja는 거래소 id를 쓰므로 신규 화폐도 값이 있다. 그 값과 일치하는 미상 마켓이
    /// 뚜렷하게 하나뿐일 때만 채택한다.
    ///
    /// 단, 영문 이름과 메타데이터 id가 의미 있는 단어를 하나 이상 공유해야 한다.
    /// 값만 보면 엉뚱한 물건이 걸린다 — 3.27 Covens에서 값만으로 이은 8개가 모두
    /// 틀렸다('Essence of Trickery' → AtlasAllflamePack, 'Soul Core of Finesse' → 점술 카드 등).
    fn learn_by_price(&self, name: &str, known: &HashSet<String>) -> Option<u32> {
        let target = self.ninja.get(&self.defs.static_of(name)?.id)?.p.filter(|p| *p > 0.0)?;
        let words: HashSet<String> =
            name_words(self.en.get(name)?).into_iter().filter(|w| !META_NOISE.contains(&w.as_str())).collect();
        if words.is_empty() {
            return None;
        }
        let (_, markets) = self.window.first()?;
        let mut best: HashMap<u32, (f64, u64)> = HashMap::new(); // 미상 메타 → (가격, 거래량)
        let mut related: HashMap<u32, bool> = HashMap::new(); // 단어를 공유하는가 (메타마다 한 번만 쪼갠다)
        for m in markets.iter() {
            for (x, y) in [(m.a, m.b), (m.b, m.a)] {
                if known.contains(self.intern.name(x)) || !self.rates.contains_key(&y) {
                    continue;
                }
                let ok = *related.entry(x).or_insert_with(|| !meta_words(self.intern.name(x)).is_disjoint(&words));
                if !ok {
                    continue;
                }
                if let Some((avg, vol)) = market_stats(m, x, y) {
                    let cur = best.get(&x);
                    if cur.is_none_or(|c| vol > c.1) {
                        best.insert(x, (avg * self.rates[&y], vol));
                    }
                }
            }
        }
        let mut scored: Vec<(f64, u32)> =
            best.iter().filter(|(_, (p, _))| *p > 0.0).map(|(&m, (p, _))| ((p - target).abs() / target, m)).collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (diff, meta) = *scored.first()?;
        if diff > 0.25 || scored.get(1).is_some_and(|s| s.0 < diff * 2.0) {
            return None; // 멀거나, 2등과 구별이 안 된다
        }
        Some(meta)
    }

    /// 인게임 교환소에서 실제 체결된 시세 (가장 최근 거래 시간). 앱은 ingame_rate_at을 쓰고, 이건 시험용
    #[cfg(test)]
    pub fn ingame_rate(&self, name: &str) -> Option<IngameRate> {
        self.ingame_rate_at(name, 0)
    }

    /// 거래가 있었던 시간대를 최근부터 세어 back번째 (0 = 가장 최근). 거래 없는 시간대는 건너뛴다.
    /// 지난 시간대는 그 시간의 환율로 기준 화폐에 맞춘다 (지금 환율로 바꾸면 그때 값이 아니다).
    pub fn ingame_rate_at(&self, name: &str, back: usize) -> Option<IngameRate> {
        let pivot = self.pivot?;
        let mut meta = match self.meta.get(name).filter(|c| !c.is_empty()) {
            Some(_) => self.resolve(name)?,
            None => self.learn(name)?,
        };
        let is_pivot = meta == pivot;
        if is_pivot {
            // 기준 화폐는 자기 자신과의 시장이 없다 → 신성과의 시장을 대신 본다 (1 신성 = 몇 엑잘)
            meta = self.pivot_meta("divine").filter(|d| *d != pivot)?;
        }
        // 기본 화폐: 기준 화폐 + 엑잘·카오스·신성
        let mut bases: Vec<u32> = ["exalted", "chaos", "divine"].iter().filter_map(|id| self.pivot_meta(id)).collect();
        bases.push(pivot);
        // 기본 화폐 자신(신성·카오스 등)은 기준 화폐와 직접 짝이 우선 — 인게임에서 보는 그 환율이고,
        // 다른 기본 화폐를 거치면 환산이 돌고 돈다
        let is_base = bases.contains(&meta);
        // 거래가 있었던 가장 최근 시간대 하나만 쓴다. 같은 시간대 안에서는 기본 화폐 짝 가운데 이 품목이 가장 많이
        // (개수) 거래된 짝 — POE2는 품목 대부분이 엑잘보다 신성·카오스로 거래돼 엑잘 짝은 얇다(2026-12-06 Forbidden
        // Rites: 주 거래 화폐 신성 60% · 엑잘 27% · 카오스 13%). 개수로 고르므로 '3개 ↔ 신성 814개' 같은 터무니없는
        // 고가 거래에 끌리지 않는다. 기본 화폐 짝이 없으면 환율을 아는 상대 중 거래량 최대.
        let t = now();
        let mut skip = back;
        let mut found: Option<IngameRate> = None;
        for (ts, mkts) in &self.window {
            let mut best: Option<((f64, u64), u32)> = None;
            let mut best_base: Option<((f64, u64), u32)> = None;
            let mut direct = None;
            for m in mkts.iter() {
                if !m.has(meta) {
                    continue;
                }
                let other = m.other(meta);
                if !self.rates.contains_key(&other) {
                    continue;
                }
                let Some(stats) = market_stats(m, meta, other) else { continue };
                if other == pivot {
                    direct = Some((stats, other));
                }
                let slot = if bases.contains(&other) { &mut best_base } else { &mut best };
                if slot.is_none_or(|b| stats.1 > b.0 .1) {
                    *slot = Some((stats, other));
                }
            }
            let pick = if is_base { direct.or(best_base) } else { best_base };
            let Some(((avg, _), other)) = pick.or(best) else { continue };
            if let Some(f) = found.as_mut() {
                f.older = true; // 고른 시간대보다 앞에도 거래가 있다
                break;
            }
            if skip > 0 {
                skip -= 1;
                continue;
            }
            // 환율: 가장 최근 시간대는 들고 있는 것, 지난 시간대는 그 시간 것 (그때 없던 화폐는 지금 것)
            let hour_rates;
            let rates = if back == 0 {
                &self.rates
            } else {
                hour_rates = chaos_rates(mkts, pivot);
                &hour_rates
            };
            let rate = |o: u32| rates.get(&o).or_else(|| self.rates.get(&o)).copied();
            // 거래 규모: 같은 시간대에 기본 화폐와 가격을 낸 짝에서 오간 걸 모두 더한다.
            // 상대 쪽 수 × 그 화폐 환율로 재서 기준 화폐 환산
            let (mut vol, mut value) = (0u64, 0.0);
            for m in mkts.iter().filter(|m| m.has(meta)) {
                let o = m.other(meta);
                if o == meta || !(o == other || bases.contains(&o)) {
                    continue;
                }
                let (Some(r), g) = (rate(o), m.volume(meta)) else { continue };
                if g > 0 && m.volume(o) > 0 {
                    vol += g;
                    value += m.volume(o) as f64 * r;
                }
            }
            let pair = ["exalted", "chaos", "divine"]
                .into_iter()
                .find(|id| other != pivot && self.pivot_meta(id) == Some(other))
                .filter(|_| !is_pivot && avg > 0.0)
                .map(|id| (id, avg));
            found = Some(IngameRate {
                pair,
                avg: avg * rate(other)?,
                volume: vol,
                value,
                unit_ko: unit_ko(self.game),
                ago_hours: (((t - *ts as f64) / 3600.0) as i64).max(1),
                via_other: !bases.contains(&other),
                is_pivot,
                older: false,
            });
        }
        found
    }

    /// poe.ninja 집계 시세. POE1 카오스 기준 / POE2 엑잘 기준. 기준 화폐 자체는 신성 환율로.
    pub fn market_rate(&self, name: &str) -> Option<MarketRate> {
        let static_id = &self.defs.static_of(name)?.id;
        let (primary_ko, unit, primary_id) = match self.game {
            Game::Poe1 => ("카오스", "카오스", "chaos"),
            Game::Poe2 => ("신성", "엑잘", "divine"),
        };
        let p = |id: &str| self.ninja.get(id).and_then(|l| l.p).filter(|p| *p != 0.0);
        let line_of = |id: &str| self.ninja.get(id);
        if static_id == pivot_id(self.game) {
            let divine = line_of("divine")?;
            let mut price = p("divine")?; // POE1: 신성의 카오스 가격
            if self.game == Game::Poe2 {
                price = 1.0 / p("exalted")?; // POE2 primary는 신성 → 엑잘 기준
            }
            return Some(MarketRate {
                price,
                unit_ko: unit,
                is_pivot: true,
                volume_value: divine.v.unwrap_or(0.0),
                primary_ko,
                primary_id,
            });
        }
        let line = line_of(static_id)?;
        let mut price = p(static_id)?;
        if self.game == Game::Poe2 {
            price /= p("exalted")?;
        }
        Some(MarketRate {
            price,
            unit_ko: unit,
            is_pivot: false,
            volume_value: line.v.unwrap_or(0.0),
            primary_ko,
            primary_id,
        })
    }

    /// 거래소 화폐 static id 하나가 기준 화폐 몇 개인지 (매물 정렬용, 3b)
    #[allow(dead_code)]
    pub fn pivot_price(&self, static_id: &str) -> Option<f64> {
        if static_id == pivot_id(self.game) {
            return self.pivot.map(|_| 1.0);
        }
        let meta = self.pivot_meta(static_id)?;
        self.rates.get(&meta).copied()
    }
}

// ---------------- 작업 스레드 쪽 (통신·원재료) ----------------

/// refresh_staged가 다 받기 전에 먼저 내놓는 것
pub enum Early {
    /// 검색 정의 (디스크에서 읽었거나 새로 받았다) — 장비 검색은 이것만 있으면 된다
    Defs(Arc<Defs>),
    /// 덜 받은 시세 (complete=false). 둘째 것은 다시 내놓은 까닭 — None이면 디스크로 처음 띄운 것,
    /// Some이면 받는 중에 새로 들어온 것 ('poe.ninja 새로 받음, 교환소 최신 집계' …)
    Prices(Prices, Option<String>),
}

pub struct Warm {
    pub game: Game,
    pub league: String,
    pub defs: Option<Arc<Defs>>,
    meta: Option<Arc<HashMap<String, Vec<String>>>>,
    en: Arc<HashMap<String, String>>,
    intern: Interner,
    hours: HashMap<i64, Arc<Vec<Market>>>,
    disk_loaded: bool,
    cx_serial: bool, // 한 번이라도 제한을 맞으면 그 뒤로는 순차로
    cx_until: f64,
    ninja: Arc<HashMap<String, NinjaLine>>,
    ninja_at: f64,
    ninja_types: Option<Vec<String>>,
    /// 켜진 게임의 설치 폴더 (게임 데이터로 이름 다리를 만든다)
    pub game_dir: Option<std::path::PathBuf>,
    /// 이름 다리를 게임 데이터에서 가져왔다 (그러면 영문 다리·단어/시세 짐작을 안 쓴다)
    client: bool,
    /// 게임 데이터 파일 (화폐 그림을 꺼낼 때)
    ggpk: Option<std::path::PathBuf>,
    /// 그림 표·파일 확인을 마친 정의 (정의 주소, ggpk를 알았는지) — 같은 정의면 시세를 갱신해도 다시 하지 않는다
    icons_for: Option<(usize, bool)>,
}

impl Warm {
    pub fn new(game: Game, league: String) -> Warm {
        Warm {
            game,
            league,
            defs: None,
            meta: None,
            en: Arc::new(HashMap::new()),
            intern: Interner::default(),
            hours: HashMap::new(),
            disk_loaded: false,
            cx_serial: false,
            cx_until: 0.0,
            ninja: Arc::new(HashMap::new()),
            ninja_at: 0.0,
            ninja_types: None,
            game_dir: None,
            client: false,
            ggpk: None,
            icons_for: None,
        }
    }

    fn key(&self) -> String {
        format!("{}|{}", game_key(self.game), self.league)
    }

    /// 데이터를 채우고 결과를 만든다. http가 None이면 디스크만 쓴다 (시험·비교용).
    /// 거래소 검색 정의만 먼저 (디스크 캐시라 금방). 장비 검색은 이것만 있으면 된다 —
    /// 시세 집계(수 초 걸리는 통신)를 기다릴 필요가 없다.
    #[allow(dead_code)] // 시험에서 쓴다 (실행 중엔 refresh_staged가 디스크 → 새로 받기 순으로)
    pub fn load_defs(&mut self, http: Option<&Http>, cache: &Cache) -> Option<Arc<Defs>> {
        if self.defs.is_none() {
            self.defs = Defs::load(http, cache, self.game, Some(&self.league)).map(Arc::new);
        }
        self.defs.clone()
    }

    pub fn refresh(&mut self, http: Option<&Http>, cache: &Cache) -> Option<Prices> {
        self.refresh_staged(http, cache, |_| {})
    }

    /// refresh와 같되, 다 받기 전에 중간 결과를 `early`로 먼저 내놓는다:
    /// ① 디스크에 남은 정의·집계·poe.ninja로 (통신 없이 즉시, 낡았어도)
    /// ② 그 뒤 세 갈래를 동시에 받는다 — 검색 정의(카카오 거래소, 하루 지났을 때만) ·
    ///    poe.ninja(다른 서버라 요청 제한을 같이 쓰지 않는다, 4종류씩 동시) · 교환소 집계(이 스레드,
    ///    최신 1~3시간 먼저 → 나머지). 갈래가 끝날 때마다 중간 결과를 다시 내놓는다.
    /// 전체 시간이 '셋을 더한 값'에서 '가장 오래 걸리는 하나'로 준다.
    pub fn refresh_staged(&mut self, http: Option<&Http>, cache: &Cache, mut early: impl FnMut(Early)) -> Option<Prices> {
        // 정의: 디스크부터 (기한 무시). 하루 지났으면 새로 받는 건 아래 갈래에서
        if self.defs.is_none() {
            self.defs = Defs::load(None, cache, self.game, Some(&self.league)).map(Arc::new);
            if let Some(d) = &self.defs {
                early(Early::Defs(d.clone()));
            }
        }
        let defs_stale = http.is_some() && (self.defs.is_none() || crate::defs::needs_refresh(cache, self.game, Some(&self.league)));
        self.load_client(cache);
        if let (Some(d), true) = (self.defs.clone(), self.meta.is_none()) {
            self.load_meta(http, cache, &d);
        }
        let Some(http) = http else {
            // 오프라인(시험·비교): 디스크만
            self.refresh_hours(None, cache);
            self.refresh_ninja(None, cache);
            return self.finish(false, cache);
        };
        // ① 통신 없이: 디스크의 시간별 집계와 poe.ninja (낡았어도 화면에 'N시간 전'으로 나온다)
        self.load_hours_disk(cache);
        let ninja_fresh = self.ninja_disk_fresh(cache);
        if !ninja_fresh {
            self.ninja_from_disk(cache);
        }
        self.publish_partial(&mut early, None);
        // ② 세 갈래 동시에
        let (game, league) = (self.game, self.league.clone());
        let saved_types = self.ninja_types.clone();
        std::thread::scope(|sc| {
            let league = &league;
            let mut defs_lane = defs_stale.then(|| sc.spawn(move || Defs::load(Some(http), cache, game, Some(league)).map(Arc::new)));
            let mut ninja_lane = (!ninja_fresh).then(|| {
                sc.spawn(move || {
                    let saved = saved_types.or_else(|| ninja_types_load(Some(http), cache, game));
                    let types = ninja_types_merged(game, &saved);
                    let (lines, complete) = fetch_ninja_lines(http, game, league, &types);
                    (saved, lines, complete)
                })
            });
            // 교환소 집계: 최신 먼저. 새로 들어온 것은 까닭(why)으로 모아 중간 결과와 함께 내놓는다
            let mut why: Vec<String> = Vec::new();
            if self.fetch_newest(http, cache) {
                why.push("교환소 최신 집계".into());
            }
            for round in 0..2 {
                // 끝난 갈래는 받아 넣는다 (두 번째 바퀴에서는 끝날 때까지 기다린다)
                if defs_lane.as_ref().is_some_and(|h| round == 1 || h.is_finished()) {
                    if let Some(Some(d)) = defs_lane.take().and_then(|h| h.join().ok()) {
                        crate::log!("  검색 정의 새로 받음");
                        if self.meta.is_none() {
                            self.load_meta(Some(http), cache, &d);
                        }
                        self.defs = Some(d.clone());
                        early(Early::Defs(d));
                        why.push("검색 정의 새로 받음".into());
                    }
                }
                if ninja_lane.as_ref().is_some_and(|h| round == 1 || h.is_finished()) {
                    if let Some((saved, lines, complete)) = ninja_lane.take().and_then(|h| h.join().ok()) {
                        if saved.is_some() {
                            self.ninja_types = saved;
                        }
                        if self.apply_ninja(cache, lines, complete) {
                            why.push("poe.ninja 새로 받음".into());
                        }
                    }
                }
                if !why.is_empty() {
                    self.publish_partial(&mut early, Some(std::mem::take(&mut why).join(", ")));
                }
                if round == 0 {
                    // 나머지 시간대 (요청 제한을 지키며 8개씩)
                    let before = self.window().len();
                    self.refresh_hours(Some(http), cache);
                    let after = self.window().len();
                    if after != before {
                        why.push(format!("교환소 시간대 {}개 더", after.saturating_sub(before)));
                    }
                }
            }
        });
        self.finish(true, cache)
    }

    /// 다 받은 뒤: 창 정리 → 이름 다리 학습 → 결과 (complete)
    fn finish(&mut self, online: bool, cache: &Cache) -> Option<Prices> {
        let defs = self.defs.clone()?;
        // 품목 그림: 표를 채우고, 없는 그림만 게임 데이터에서 꺼낸다 (시험·오프라인에선 꺼내지 않는다).
        // 정의가 바뀌었을 때만 (새로 받은 정의 = 새 Arc) — 시세 갱신마다 파일 1,158개를 확인하지 않게
        let ggpk = if online { self.ggpk.as_deref() } else { None };
        let mark = (Arc::as_ptr(&defs) as usize, ggpk.is_some());
        if self.icons_for != Some(mark) {
            crate::icons::setup(self.game, &defs, ggpk);
            self.icons_for = Some(mark);
        }
        let window = self.window();
        // 창 밖으로 밀려난 시간대는 버린다
        let keep: HashSet<i64> = window.iter().map(|(t, _)| *t).collect();
        let oldest = now() as i64 - 30 * 3600;
        self.hours.retain(|t, v| keep.contains(t) || (v.is_empty() && *t >= oldest));
        if !self.client {
            self.learn_all(cache, &window, online);
        }
        let defs2 = defs.clone();
        let prices = self.build(defs, window.clone());
        // POE1: 단어로도 못 이은 품목은 poe.ninja 값과 맞는 미상 마켓으로 잇는다.
        // static 순서대로 누적한다 — 한 번 쓴 id는 다음 품목 후보에서 빠진다.
        if self.game == Game::Poe1 && !self.client && self.learn_by_price_all(&prices, cache, online) {
            let mut p = self.build(defs2, window);
            p.complete = true;
            return Some(p);
        }
        let mut prices = prices;
        prices.complete = true;
        Some(prices)
    }

    // ----- 이름 다리 -----

    /// 게임 데이터(Content.ggpk)의 한글 베이스 표로 잇는다: 캐시 먼저, ggpk가 바뀌었을 때(패치)만 다시 뽑는다.
    /// 못 읽으면 아무것도 안 한다 → 아래 load_meta(영문 다리)가 대신한다.
    fn load_client(&mut self, cache: &Cache) {
        use crate::client::{lookup, rebuild, Lookup};
        if self.client {
            return;
        }
        let data = match lookup(cache, self.game, self.game_dir.as_deref()) {
            Lookup::Fresh(d, ggpk) => {
                self.ggpk = ggpk;
                Some(d)
            }
            Lookup::Stale { cached, ggpk } => {
                let d = rebuild(cache, self.game, &ggpk).or(cached);
                self.ggpk = Some(ggpk);
                d
            }
            Lookup::Missing => None,
        };
        match data {
            Some(d) => {
                // 검색 파서용: 클립보드 문구(기본값에 더하기)와 옵션 문구 틀. 없으면 기존 문구·대조 그대로
                if !d.labels.is_empty() || !d.classes.is_empty() {
                    let mut l = crate::labels::Labels::with_client(&d.labels);
                    l.item_classes = d.classes.clone();
                    let added = l.added();
                    if !added.is_empty() {
                        crate::log!("  클립보드 문구: 게임 원문 {}개 더함 ({added:?})", added.len());
                    }
                    crate::labels::install(self.game, l);
                }
                if !d.stats.is_empty() {
                    let sd = crate::statdesc::StatDesc::new(d.stats);
                    crate::log!("  옵션 문구 틀: 게임 데이터 ({}개)", sd.len());
                    crate::statdesc::install(self.game, sd);
                }
                crate::log!("  이름 다리: 게임 데이터 ({}개)", d.names.len());
                self.meta = Some(Arc::new(d.names));
                self.en = Arc::new(HashMap::new());
                self.client = true;
            }
            None => crate::log!("  이름 다리: 게임 데이터를 못 찾아 거래소 영문 이름으로 잇습니다"),
        }
    }

    fn load_meta(&mut self, http: Option<&Http>, cache: &Cache, defs: &Defs) {
        let gk = game_key(self.game);
        let ttl = http.map(|_| META_TTL);
        let as_map = |v: Value| -> Option<HashMap<String, Vec<String>>> {
            let m: HashMap<String, Vec<String>> = serde_json::from_value(v).ok()?;
            if m.is_empty() { None } else { Some(m) }
        };
        let en: Option<HashMap<String, String>> =
            cache.load("meta_cache.json", &format!("{gk}|en"), "data", ttl).and_then(|v| serde_json::from_value(v).ok());
        let en_of = |en_by_id: &HashMap<String, String>| -> HashMap<String, String> {
            defs.statics.iter().filter_map(|s| en_by_id.get(&s.id).map(|e| (s.name.clone(), e.clone()))).collect()
        };
        if let Some(m) = cache.load("meta_cache.json", gk, "data", ttl).and_then(as_map) {
            self.meta = Some(Arc::new(m));
            let en = match (en.filter(|e| !e.is_empty()), http) {
                (Some(e), _) => e,
                // 대응표는 있는데 영문 이름이 없다 → 단어 대조에 쓰도록 받아 둔다
                (None, Some(h)) => {
                    let e = en_of(&Self::fetch_en_by_id(h, self.game));
                    if !e.is_empty() {
                        cache.save("meta_cache.json", &format!("{gk}|en"), "data", json!(e));
                    }
                    e
                }
                (None, None) => HashMap::new(),
            };
            self.en = Arc::new(en);
            return;
        }
        let Some(http) = http else { return };
        // 새로 만든다: id → 영문 이름 (글로벌 거래소는 한국과 같은 id를 쓴다)
        let en_by_id = Self::fetch_en_by_id(http, self.game);
        // 영문 이름 → 메타데이터 id (같은 이름은 후보로 모두, 파일 순서대로)
        #[derive(Deserialize)]
        struct Base {
            #[serde(default)]
            name: Option<String>,
        }
        let mut metas_by_en: HashMap<String, Vec<String>> = HashMap::new();
        if let Some(rows) = http
            .get(repoe_base_items(self.game), 40)
            .ok()
            .filter(|r| r.status == 200)
            .and_then(|r| ordered_map::<Base>(&r.body))
        {
            for (meta, info) in rows {
                if let Some(n) = info.name.filter(|n| !n.is_empty()) {
                    metas_by_en.entry(n).or_default().push(meta);
                }
            }
        }
        if en_by_id.is_empty() {
            return; // 실패한 빈 결과는 굳히지 않는다 — 통신이 돌아오면 다시 만든다
        }
        let en_by_kr = en_of(&en_by_id);
        if !en_by_kr.is_empty() {
            cache.save("meta_cache.json", &format!("{gk}|en"), "data", json!(en_by_kr));
        }
        let mut mapping: HashMap<String, Vec<String>> = HashMap::new();
        for s in &defs.statics {
            if let Some(c) = en_by_id.get(&s.id).and_then(|e| metas_by_en.get(e)) {
                mapping.insert(s.name.clone(), c.clone());
            }
        }
        self.en = Arc::new(en_by_kr);
        if !mapping.is_empty() {
            cache.save("meta_cache.json", gk, "data", json!(mapping));
            self.meta = Some(Arc::new(mapping));
        }
    }

    fn fetch_en_by_id(http: &Http, game: Game) -> HashMap<String, String> {
        let mut en_by_id: HashMap<String, String> = HashMap::new();
        if let Some(v) = http.get(global_static(game), 15).ok().filter(|r| r.status == 200).and_then(|r| r.json()) {
            for cat in v["result"].as_array().into_iter().flatten() {
                for e in cat["entries"].as_array().into_iter().flatten() {
                    if let (Some(id), Some(t)) = (e["id"].as_str(), e["text"].as_str()) {
                        en_by_id.entry(id.to_string()).or_insert_with(|| t.to_string());
                    }
                }
            }
        }
        en_by_id
    }

    /// 대응표(RePoE)에 없는 교환소 품목을 영문 이름 단어 대조로 잇는다.
    /// 집계에 있지만 아직 아무 이름에도 안 이어진 id 중에서, 단어가 같은 것이 딱 하나일 때만.
    fn learn_all(&mut self, cache: &Cache, window: &[(i64, Arc<Vec<Market>>)], save: bool) {
        let (Some(meta), Some(defs)) = (self.meta.clone(), self.defs.clone()) else { return };
        if self.en.is_empty() || window.is_empty() {
            return;
        }
        let present: HashSet<u32> = window.iter().flat_map(|(_, ms)| ms.iter().flat_map(|m| [m.a, m.b])).collect();
        let known: HashSet<&str> = meta.values().flatten().map(String::as_str).collect();
        let mut free: Vec<&str> =
            present.iter().map(|&i| self.intern.name(i)).filter(|m| !known.contains(m)).collect();
        if free.is_empty() {
            return;
        }
        free.sort(); // 집합 순서에 결과가 흔들리지 않게
        let mut learned: Vec<(String, String)> = Vec::new();
        for s in &defs.statics {
            if meta.get(&s.name).is_some_and(|c| !c.is_empty()) || learned.iter().any(|(n, _)| *n == s.name) {
                continue;
            }
            let Some(en) = self.en.get(&s.name) else { continue };
            if let Some(m) = guess_meta_by_words(en, free.iter().copied()) {
                let m = m.to_string();
                free.retain(|f| *f != m); // 한 id를 두 이름에 주지 않는다
                learned.push((s.name.clone(), m));
            }
        }
        if learned.is_empty() {
            return;
        }
        let mut updated = (*meta).clone();
        for (name, m) in learned {
            crate::log!("  이름 다리 추가(단어 대조): {name} → {m}");
            updated.insert(name, vec![m]);
        }
        if save {
            cache.save("meta_cache.json", game_key(self.game), "data", json!(updated));
        }
        self.meta = Some(Arc::new(updated));
    }

    fn learn_by_price_all(&mut self, prices: &Prices, cache: &Cache, save: bool) -> bool {
        let Some(meta) = self.meta.clone() else { return false };
        let mut known: HashSet<String> = meta.values().flatten().cloned().collect();
        let mut updated = (*meta).clone();
        let mut learned = 0;
        for s in &prices.defs.statics {
            if updated.get(&s.name).is_some_and(|c| !c.is_empty()) {
                continue;
            }
            if let Some(m) = prices.learn_by_price(&s.name, &known) {
                let m = self.intern.name(m).to_string();
                crate::log!("  이름 다리 추가(시세 대조): {} → {m}", s.name);
                known.insert(m.clone());
                updated.insert(s.name.clone(), vec![m]);
                learned += 1;
            }
        }
        if learned == 0 {
            return false;
        }
        if save {
            cache.save("meta_cache.json", game_key(self.game), "data", json!(updated));
        }
        self.meta = Some(Arc::new(updated));
        true
    }

    // ----- 시간별 집계 -----

    fn fetch_hour(http: &Http, game: Game, league: &str, ts: i64) -> HourFetch {
        let realm = if game == Game::Poe1 { "" } else { "poe2/" };
        let Ok(resp) = http.get(&format!("{CX_BASE}/{realm}{ts}"), 15) else { return HourFetch::Missing };
        if resp.status == 429 || resp.status == 503 {
            return HourFetch::Backoff(resp.retry_after.unwrap_or(5.0).clamp(1.0, CX_MAX_BACKOFF));
        }
        if resp.status != 200 {
            return HourFetch::Missing; // 아직 안 나온 시간대(404)
        }
        let Ok(file) = serde_json::from_slice::<CxFile>(&resp.body) else { return HourFetch::Missing };
        let mut rows = Vec::new();
        for m in file.markets.iter().filter(|m| m.league == league) {
            let mut pair: Vec<&str> = Vec::new();
            for p in &m.market_pair {
                if !pair.contains(&p.as_ref()) {
                    pair.push(p.as_ref());
                }
            }
            if pair.len() != 2 {
                continue;
            }
            let vol = |k: &str| m.volume_traded.get(k).copied().unwrap_or(0.0) as u64;
            rows.push((pair[0].to_string(), pair[1].to_string(), vol(pair[0]), vol(pair[1])));
        }
        HourFetch::Got(rows)
    }

    /// 여러 시간대를 CX_WORKERS개씩 동시에 받는다. 제한(429·503)이 한 번이라도 오면 순차로.
    fn fetch_hours(&mut self, http: &Http, tss: Vec<i64>) -> bool {
        let mut todo = tss;
        let mut tries: HashMap<i64, u32> = HashMap::new();
        let mut got_any = false;
        while !todo.is_empty() {
            let wait = self.cx_until - now();
            if wait > 0.0 {
                std::thread::sleep(std::time::Duration::from_secs_f64(wait.min(CX_MAX_BACKOFF)));
            }
            let width = if self.cx_serial { 1 } else { CX_WORKERS };
            let batch: Vec<i64> = todo.drain(..width.min(todo.len())).collect();
            let (game, league) = (self.game, self.league.clone());
            let results: Vec<(i64, HourFetch)> = std::thread::scope(|s| {
                let handles: Vec<_> = batch
                    .iter()
                    .map(|&ts| {
                        let league = league.as_str();
                        s.spawn(move || (ts, Self::fetch_hour(http, game, league, ts)))
                    })
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok()).collect()
            });
            for (ts, r) in results {
                match r {
                    HourFetch::Backoff(b) => {
                        if !self.cx_serial {
                            crate::log!("교환소 집계 요청이 제한됐습니다 → 순차 요청으로 전환");
                        }
                        self.cx_serial = true;
                        self.cx_until = self.cx_until.max(now() + b);
                        let n = tries.entry(ts).or_insert(0);
                        *n += 1;
                        if *n <= CX_RETRIES {
                            todo.push(ts);
                        }
                    }
                    HourFetch::Got(rows) => {
                        let ms: Vec<Market> = rows
                            .iter()
                            .map(|(a, b, va, vb)| Market { a: self.intern.id(a), b: self.intern.id(b), va: *va, vb: *vb })
                            .collect();
                        self.hours.insert(ts, Arc::new(ms));
                        got_any = true;
                    }
                    HourFetch::Missing => {}
                }
            }
        }
        got_any
    }

    /// 중간 결과를 만들어 내놓는다 (내놓을 게 없으면 그냥 둔다)
    fn publish_partial(&self, early: &mut impl FnMut(Early), why: Option<String>) {
        let Some(defs) = self.defs.clone() else { return }; // 정의가 없으면 아직 아무것도 못 그린다
        let window = self.window();
        if window.is_empty() && self.ninja.is_empty() {
            return;
        }
        early(Early::Prices(self.build(defs, window), why));
    }

    /// 기한 안의 poe.ninja가 (메모리나 디스크에) 있으면 true — 새로 받을 필요 없다
    fn ninja_disk_fresh(&mut self, cache: &Cache) -> bool {
        if !self.ninja.is_empty() && now() - self.ninja_at < INDEX_TTL {
            return true;
        }
        if let Some(lines) = cache
            .load("ninja_cache.json", &self.key(), "lines", Some(INDEX_TTL))
            .and_then(|v| serde_json::from_value::<HashMap<String, NinjaLine>>(v).ok())
            // 고유 시세가 없는 예전 캐시는 낡은 것으로 (고유 시세를 넣기 전에 받은 것)
            .filter(|l| !l.is_empty() && l.keys().any(|k| k.starts_with("u|")))
        {
            self.ninja = Arc::new(lines);
            self.ninja_at = now();
            return true;
        }
        false
    }

    /// 받은 poe.ninja 줄을 넣는다. 다 받았으면 디스크에 남긴다. 넣었으면 true.
    fn apply_ninja(&mut self, cache: &Cache, lines: HashMap<String, NinjaLine>, complete: bool) -> bool {
        if lines.is_empty() {
            return false; // 통째로 비었으면 굳히지 않는다 → 다음에 다시
        }
        if complete {
            cache.save("ninja_cache.json", &self.key(), "lines", json!(lines));
            self.ninja_at = now();
        } else {
            self.ninja_at = now() - INDEX_TTL + 120.0; // 일부 실패 → 2분 뒤 다시
        }
        self.ninja = Arc::new(lines);
        true
    }

    /// 디스크에 남은 시간별 집계 (한 번만)
    fn load_hours_disk(&mut self, cache: &Cache) {
        let prefix = format!("{}|", self.key());
        if self.disk_loaded {
            return;
        }
        self.disk_loaded = true;
        for (k, rows) in cache.load_hours(&prefix) {
            if let Ok(ts) = k[prefix.len()..].parse::<i64>() {
                let ms = rows
                    .iter()
                    .map(|(a, b, va, vb)| Market { a: self.intern.id(a), b: self.intern.id(b), va: *va as u64, vb: *vb as u64 })
                    .collect();
                self.hours.entry(ts).or_insert_with(|| Arc::new(ms));
            }
        }
    }

    /// 최신 집계(1~3시간 전 중 나와 있는 것)만 받는다. 받았으면 디스크에도 남기고 true.
    fn fetch_newest(&mut self, http: &Http, cache: &Cache) -> bool {
        let now_hour = (now() as i64) / 3600 * 3600;
        let first: Vec<i64> = (1..=3).map(|b| now_hour - b * 3600).filter(|t| !self.hours.contains_key(t)).collect();
        if first.is_empty() || !self.fetch_hours(http, first) {
            return false;
        }
        self.save_hours(cache);
        true
    }

    fn save_hours(&self, cache: &Cache) {
        let prefix = format!("{}|", self.key());
        let window = self.window();
        let rows: Vec<(String, Vec<(&str, &str, u64, u64)>)> = window
            .iter()
            .map(|(ts, ms)| (format!("{prefix}{ts}"), ms.iter().map(|m| (self.intern.name(m.a), self.intern.name(m.b), m.va, m.vb)).collect()))
            .collect();
        cache.save_hours(&prefix, &rows);
    }

    /// poe.ninja 디스크 캐시를 기한과 상관없이 (중간 결과용). 받은 시각은 0으로 둬서
    /// 뒤의 refresh_ninja가 기한을 따져 다시 받게 한다.
    fn ninja_from_disk(&mut self, cache: &Cache) {
        if !self.ninja.is_empty() {
            return;
        }
        if let Some(lines) = cache
            .load("ninja_cache.json", &self.key(), "lines", None)
            .and_then(|v| serde_json::from_value::<HashMap<String, NinjaLine>>(v).ok())
            .filter(|l| !l.is_empty())
        {
            self.ninja = Arc::new(lines);
            self.ninja_at = 0.0;
        }
    }

    fn refresh_hours(&mut self, http: Option<&Http>, cache: &Cache) {
        self.load_hours_disk(cache);
        let Some(http) = http else { return };
        let now_hour = (now() as i64) / 3600 * 3600;
        let hour = |back: i64| now_hour - back * 3600;
        // 최신 집계는 1~3시간 전 사이에 나타난다 — 어디서 시작하는지 먼저 찾는다
        let first: Vec<i64> = (1..=3).map(hour).filter(|t| !self.hours.contains_key(t)).collect();
        let mut fetched = self.fetch_hours(http, first);
        let start = (1..=3).find(|b| self.hours.contains_key(&hour(*b))).unwrap_or(1);
        let rest: Vec<i64> =
            (start..start + DIGEST_HOURS).map(hour).filter(|t| !self.hours.contains_key(t)).collect();
        fetched |= self.fetch_hours(http, rest);
        if fetched {
            self.save_hours(cache);
        }
    }

    /// 최신순으로 세운 창. 안 나온 시간대는 건너뛰고, 받았는데 이 리그 거래가 없으면 끊는다.
    fn window(&self) -> Vec<(i64, Arc<Vec<Market>>)> {
        let now_hour = (now() as i64) / 3600 * 3600;
        let hour = |back: i64| now_hour - back * 3600;
        let start = (1..=3).find(|b| self.hours.contains_key(&hour(*b))).unwrap_or(1);
        let mut out = Vec::new();
        for b in 1..start + DIGEST_HOURS {
            let Some(ms) = self.hours.get(&hour(b)) else { continue };
            if !ms.is_empty() {
                out.push((hour(b), ms.clone()));
            } else if !out.is_empty() {
                break;
            }
            if out.len() as i64 >= DIGEST_HOURS {
                break;
            }
        }
        out
    }

    // ----- poe.ninja -----

    /// 오프라인(시험·비교)용: 디스크의 poe.ninja만. 온라인은 refresh_staged의 poe.ninja 갈래가 받는다.
    fn refresh_ninja(&mut self, http: Option<&Http>, cache: &Cache) {
        if http.is_none() && self.ninja.is_empty() {
            self.ninja_from_disk(cache);
        }
    }

    // ----- 결과 만들기 -----

    fn build(&self, defs: Arc<Defs>, window: Vec<(i64, Arc<Vec<Market>>)>) -> Prices {
        let meta = self.meta.clone().unwrap_or_default();
        let intern = Arc::new(self.intern.clone());
        let present: HashSet<u32> = window.iter().flat_map(|(_, ms)| ms.iter().flat_map(|m| [m.a, m.b])).collect();
        let mut prices = Prices {
            game: self.game,
            league: self.league.clone(),
            defs,
            meta,
            en: self.en.clone(),
            intern,
            window,
            present,
            pivot: None,
            rates: HashMap::new(),
            ninja: self.ninja.clone(),
            exch_cats: HashSet::new(),
            complete: false,
        };
        prices.pivot = prices.pivot_meta(pivot_id(self.game));
        if let (Some(p), Some((_, newest))) = (prices.pivot, prices.window.first()) {
            prices.rates = chaos_rates(newest, p);
        }
        // 교환소 품목이 하나라도 있는 static 카테고리 — poe.ninja 색인과 인게임 집계 양쪽에서
        let mut cats: HashSet<String> =
            prices.defs.statics.iter().filter(|s| prices.ninja.contains_key(&s.id)).map(|s| s.cat.clone()).collect();
        for s in &prices.defs.statics {
            let on_market = prices.meta.get(&s.name).is_some_and(|c| {
                c.iter().any(|m| prices.intern.get(m).is_some_and(|i| prices.present.contains(&i)))
            });
            if on_market {
                cats.insert(s.cat.clone());
            }
        }
        prices.exch_cats = cats;
        prices
    }
}

/// poe.ninja 교환 시세 종류 목록 (디스크 → 없으면 문서 페이지). 작업 갈래 스레드에서 부른다.
fn ninja_types_load(http: Option<&Http>, cache: &Cache, game: Game) -> Option<Vec<String>> {
    let gk = game_key(game);
    let cached: Option<Vec<String>> = cache
        .load("ninja_types_cache.json", gk, "data", http.map(|_| NINJA_TYPES_TTL))
        .and_then(|v| serde_json::from_value(v).ok())
        .filter(|v: &Vec<String>| !v.is_empty());
    match (cached, http) {
        (Some(c), _) => Some(c),
        (None, Some(h)) => {
            let docs = h.get(NINJA_DOCS_URL, 15).ok().filter(|r| r.status == 200).map(|r| ninja_types_from_docs(&r.text()));
            let mine = docs.and_then(|d| d.into_iter().find(|(g, _)| g == gk).map(|(_, t)| t));
            if let Some(t) = &mine {
                cache.save("ninja_types_cache.json", gk, "data", json!(t));
            }
            mine
        }
        _ => None,
    }
}

/// 받은 종류 목록 + 늘 받는 기본 종류 (겹치는 것 빼고)
fn ninja_types_merged(game: Game, saved: &Option<Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in saved.iter().flatten().map(String::as_str).chain(ninja_types_base(game).iter().copied()) {
        if !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// poe.ninja 동시 요청 수 (카카오와 다른 서버라 교환소 요청 제한과 무관 — 그래도 점잖게)
const NINJA_WORKERS: usize = 4;

/// poe.ninja 교환 시세를 종류마다 받는다 (NINJA_WORKERS개씩 동시). → (static id → 줄, 전부 받았나)
/// 고유 아이템 시세도 같이 받는다 ('u|…' 열쇠, ninja_unique_key)
fn fetch_ninja_lines(http: &Http, game: Game, league: &str, types: &[String]) -> (HashMap<String, NinjaLine>, bool) {
    let prefix = game_key(game);
    let mut lines: HashMap<String, NinjaLine> = HashMap::new();
    let mut complete = true;
    // (주소, 고유인가): 교환 시세 종류 다음에 고유
    let urls: Vec<(String, bool)> = types
        .iter()
        .map(|t| (format!("{NINJA_BASE}/{prefix}/api/economy/exchange/current/overview?league={}&type={t}", quote(league)), false))
        .chain(ninja_unique_types(game).iter().map(|t| (format!("{NINJA_BASE}/{prefix}/api/economy/stash/current/item/overview?league={}&type={t}", quote(league)), true)))
        .collect();
    for batch in urls.chunks(NINJA_WORKERS) {
        let got: Vec<(Option<Value>, bool)> = std::thread::scope(|s| {
            let hs: Vec<_> = batch
                .iter()
                .map(|(url, unique)| (s.spawn(move || http.get(url, 15).ok().filter(|r| r.status == 200).and_then(|r| r.json())), *unique))
                .collect();
            hs.into_iter().map(|(h, u)| (h.join().ok().flatten(), u)).collect()
        });
        // 종류 순서대로 넣는다 (같은 id가 여러 종류에 있으면 앞의 것 — 차례로 받던 때와 같게)
        for (v, unique) in got {
            let Some(v) = v else {
                complete = false;
                continue;
            };
            if unique {
                // POE2 primaryValue(신성) · POE1 chaosValue(카오스) — 교환 시세 줄의 p와 같은 단위.
                // 환산 환율도 이 응답의 것으로 ('rate|stash|화폐' = 그 화폐 1개의 값) — poe.ninja 화면과 같은 값이 나오게
                // (교환 시세 줄로 바꾸면 영웅적인 비극 7.0이 7.9 카오스로 달라졌다)
                let rate = |r: f64| NinjaLine { p: Some(r), v: None, c: None, d: None, i: None };
                for (id, r) in v["core"]["rates"].as_object().into_iter().flatten() {
                    if let Some(r) = r.as_f64().filter(|r| *r > 0.0) {
                        lines.entry(format!("rate|stash|{id}")).or_insert_with(|| rate(1.0 / r));
                    }
                }
                for line in v["lines"].as_array().into_iter().flatten() {
                    if let (Some(c), Some(d)) = (line["chaosValue"].as_f64(), line["divineValue"].as_f64().filter(|d| *d > 0.0)) {
                        lines.entry("rate|stash|divine".into()).or_insert_with(|| rate(c / d));
                    }
                    let (Some(name), Some(base)) = (line["name"].as_str(), line["baseType"].as_str()) else { continue };
                    let key = ninja_unique_key(name, base, line["links"].as_u64(), line["variant"].as_str().unwrap_or(""));
                    lines.entry(key).or_insert_with(|| NinjaLine {
                        p: line["primaryValue"].as_f64().or_else(|| line["chaosValue"].as_f64()),
                        v: line["listingCount"].as_f64(),
                        c: line["sparkLine"]["totalChange"].as_f64(),
                        d: day_change(&line["sparkLine"]["data"]),
                        i: line["icon"].as_str().and_then(crate::icons::art_of_image),
                    });
                }
                continue;
            }
            let rows = v["lines"].as_array().into_iter().flatten().chain(v["core"]["lines"].as_array().into_iter().flatten());
            for line in rows {
                if let Some(id) = line["id"].as_str() {
                    lines.entry(id.to_string()).or_insert_with(|| NinjaLine {
                        p: line["primaryValue"].as_f64(),
                        v: Some(line["volumePrimaryValue"].as_f64().unwrap_or(0.0)),
                        c: line["sparkline"]["totalChange"].as_f64(),
                        d: day_change(&line["sparkline"]["data"]),
                        i: None,
                    });
                }
            }
        }
    }
    (lines, complete)
}

/// poe.ninja sparkline(7일 전 대비 누적 %, 하루 한 점) → 마지막 하루 변동 %
fn day_change(data: &Value) -> Option<f64> {
    let d: Vec<f64> = data.as_array()?.iter().filter_map(Value::as_f64).collect();
    let (a, b) = (*d.last()?, *d.get(d.len().checked_sub(2)?)?);
    let prev = 1.0 + b / 100.0;
    (prev > 0.0).then(|| ((1.0 + a / 100.0) / prev - 1.0) * 100.0)
}

/// poe.ninja 문서 페이지에서 '교환 시세'(exchange/current/overview) 절의 게임별 분류 표만 읽는다.
/// 같은 페이지의 창고 시세(stash) 표는 다른 API용이라 섞으면 안 된다.
pub fn ninja_types_from_docs(html: &str) -> Vec<(String, Vec<String>)> {
    let Some(start) = html.find("/exchange/current/overview") else { return Vec::new() };
    let end = html[start..].find("/stash/").map(|e| start + e).unwrap_or(html.len());
    let section = &html[start..end];
    // re.split(r">\s*PoE\s*([12])\s*<", section): '>' 공백 'PoE' 공백 숫자 공백 '<'
    let mut heads: Vec<(usize, usize, char)> = Vec::new(); // (머리 시작, 머리 끝, 게임 숫자)
    let b = section.as_bytes();
    for (i, _) in section.match_indices('>') {
        let mut j = i + 1;
        let skip_ws = |j: &mut usize| {
            while *j < b.len() && (b[*j] as char).is_ascii_whitespace() {
                *j += 1;
            }
        };
        skip_ws(&mut j);
        if !section[j..].starts_with("PoE") {
            continue;
        }
        j += 3;
        skip_ws(&mut j);
        if j >= b.len() || !(b[j] == b'1' || b[j] == b'2') {
            continue;
        }
        let digit = b[j] as char;
        j += 1;
        skip_ws(&mut j);
        if j < b.len() && b[j] == b'<' {
            heads.push((i, j + 1, digit));
        }
    }
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (k, &(_, body_start, digit)) in heads.iter().enumerate() {
        let body_end = heads.get(k + 1).map(|h| h.0).unwrap_or(section.len());
        let body = &section[body_start..body_end];
        // re.findall(r"<code[^>]*>([A-Z][A-Za-z]+)</code>")
        let mut types: Vec<String> = Vec::new();
        let mut rest = body;
        while let Some(p) = rest.find("<code") {
            rest = &rest[p + 5..];
            let Some(gt) = rest.find('>') else { break };
            let inner = &rest[gt + 1..];
            if let Some(close) = inner.find("</code>") {
                let word = &inner[..close];
                let ok = word.len() >= 2
                    && word.starts_with(|c: char| c.is_ascii_uppercase())
                    && word.chars().all(|c| c.is_ascii_alphabetic());
                if ok && !types.iter().any(|t| t == word) {
                    types.push(word.to_string());
                }
            }
            rest = inner;
        }
        if types.len() >= 5 {
            // 표 하나가 통째로 잡혔을 때만 믿는다. 같은 게임이 두 번 나오면 뒤의 것
            let g = format!("poe{digit}");
            out.retain(|(x, _)| *x != g);
            out.push((g, types));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 게임 데이터 다리 vs 영문 다리: 값이 나오는 품목 수와 관측기 시세.
    /// CACHE_DIR은 복사본으로 (게임 데이터 캐시 client_cache_*.json을 쓴다).
    /// `CACHE_DIR=… cargo test --release client_bridge -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn client_bridge() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        for (game, league, gdir) in [
            (Game::Poe1, "Covens", r"D:\Daum Games\Path of Exile"),
            (Game::Poe2, "Runes of Aldur", r"D:\Daum Games\Path of Exile2"),
        ] {
            // ONLINE=1 → 그 게임 집계를 먼저 받아 둔다 (디스크 집계가 24시간보다 오래됐을 때)
            if std::env::var("ONLINE").is_ok_and(|v| v.contains(&game.code().to_string())) {
                let mut w = Warm::new(game, league.into());
                w.game_dir = Some(gdir.into());
                w.refresh(Some(&Http::new().unwrap()), &cache).expect("받기");
            }
            // 기존 다리: 게임 데이터 캐시를 잠시 치운다 (남아 있으면 그 ggpk 경로로 게임 데이터를 쓴다)
            let name = crate::client::file_name(game);
            let (cc, bak) = (cache.path(&name), cache.path(&format!("{name}.bak")));
            let moved = std::fs::rename(&cc, &bak).is_ok();
            let mut old = Warm::new(game, league.into());
            let po = old.refresh(None, &cache).expect("기존");
            if moved {
                std::fs::rename(&bak, &cc).unwrap();
            }
            let mut new = Warm::new(game, league.into());
            new.game_dir = Some(gdir.into());
            let t0 = std::time::Instant::now();
            let pn = new.refresh(None, &cache).expect("새것");
            println!("== {} (새 다리로 준비 {:.2}초)", game.label(), t0.elapsed().as_secs_f64());
            let names: Vec<String> = pn.defs.statics.iter().map(|s| s.name.clone()).collect();
            let has = |p: &Prices, n: &str| p.ingame_rate(n).is_some();
            let (a, b) = (names.iter().filter(|n| has(&po, n)).count(), names.iter().filter(|n| has(&pn, n)).count());
            println!("  인게임 시세 나오는 품목: 기존 {a} → 게임 데이터 {b}");
            for n in names.iter().filter(|n| n.contains("관측기")) {
                let f = |p: &Prices| p.ingame_rate(n).map(|r| format!("{:.2}", r.avg)).unwrap_or("-".into());
                println!("  {n}: 기존 {:?} {} / 새 {:?} {}", po.meta.get(n), f(&po), pn.meta.get(n), f(&pn));
            }
            let mut diff = 0;
            for n in &names {
                let (x, y) = (po.ingame_rate(n).map(|r| r.avg), pn.ingame_rate(n).map(|r| r.avg));
                if x.is_some() && y.is_some() && (x.unwrap() - y.unwrap()).abs() > 1e-9 {
                    diff += 1;
                    if diff <= 8 {
                        println!("  값 다름: {n}: 기존 {:.2} → {:.2}", x.unwrap(), y.unwrap());
                    }
                }
                if x.is_some() && y.is_none() {
                    println!("  기존에만 있음: {n}");
                }
            }
            let gained: Vec<&String> = names.iter().filter(|n| !has(&po, n) && has(&pn, n)).collect();
            println!("  값 다름 {diff}개, 새로 생김 {}개: {:?}", gained.len(), &gained[..gained.len().min(10)]);
            assert!(b >= a);
        }
    }

    #[test]
    fn meta_word_split() {
        let w = |m: &str| {
            let mut v: Vec<String> = meta_words(m).into_iter().collect();
            v.sort();
            v
        };
        assert_eq!(w("Metadata/Items/Threads/ThreadRitual"), ["ritual", "thread"]);
        assert_eq!(w("Metadata/Items/Currency/CurrencyRerollRare"), ["currency", "rare", "reroll"]);
        assert_eq!(w("A/XMLParser2"), ["2", "parser", "xml"]);
        assert_eq!(w("A/MapsT16"), ["16", "maps", "t"]);
    }

    #[test]
    fn guess_by_words() {
        let cands = [
            "Metadata/Items/Threads/ThreadRitual",
            "Metadata/Items/Threads/ThreadBreach",
            "Metadata/Items/Currency/CurrencyRitualStone",
            "Metadata/Items/Currency/CurrencyRitualSplinter",
            "Metadata/Items/Currency/CurrencyRerollRare",
        ];
        let g = |n: &str| guess_meta_by_words(n, cands.iter().copied());
        assert_eq!(g("Ritual Thread"), Some("Metadata/Items/Threads/ThreadRitual"));
        assert_eq!(g("Ritual Splinter"), Some("Metadata/Items/Currency/CurrencyRitualSplinter"));
        assert_eq!(g("Chaos Orb"), None); // 단어가 안 맞으면 손대지 않는다
        assert_eq!(g("Ritual"), None); // 후보가 여럿이면 보류
    }

    #[test]
    fn ninja_docs() {
        // '교환 시세' 표만, 창고 시세 표는 섞지 않는다
        let code = |t: &str| format!("<td><code class=\"x\">{t}</code></td>");
        let row = |ts: &[&str]| ts.iter().map(|t| code(t)).collect::<String>();
        let html = format!(
            "<p>/poe1/api/economy/exchange/current/overview</p><h4>Accepted type values</h4><h5>PoE 1</h5>{}<h5>PoE 2</h5>{}<p>/poe1/api/economy/stash/current/item/overview</p><h5>PoE 1</h5>{}",
            row(&["Currency", "Fragment", "Oil", "Scarab", "Thread"]),
            row(&["Currency", "Runes", "Ritual", "Breach", "Abyss"]),
            row(&["UniqueWeapon", "Map", "Beast", "Vial", "Flask"])
        );
        let got = ninja_types_from_docs(&html);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "poe1");
        assert_eq!(got[0].1, ["Currency", "Fragment", "Oil", "Scarab", "Thread"]);
        assert_eq!(got[1].1, ["Currency", "Runes", "Ritual", "Breach", "Abyss"]);
    }

    #[test]
    fn rates_through_other_currency() {
        // 0=카오스(기준) 1=신성 2=무언가: 2는 신성과만 짝 → 신성을 거쳐 환산
        let ms = [
            Market { a: 1, b: 0, va: 10, vb: 2000 }, // 신성 1 = 200 카오스
            Market { a: 2, b: 1, va: 50, vb: 1 },    // 무언가 1 = 0.02 신성
        ];
        let r = chaos_rates(&ms, 0);
        assert!((r[&1] - 200.0).abs() < 1e-9);
        assert!((r[&2] - 4.0).abs() < 1e-9);
    }

}
