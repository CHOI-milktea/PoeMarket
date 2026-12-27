//! 시세 엔진: 데이터 준비 스레드 + 조회 응답.
//!
//! - 게임이 켜지면 준비 스레드가 그 게임 데이터를 채우고, 집계가 새로 나올 만한 때(정시 3분·33분)
//!   에만 다시 깨어난다. 게임이 꺼지면 데이터를 내려놓고 잠든다 (디스크 캐시는 남는다).
//! - 조회는 준비된 결과(`Prices`)만 읽는다. 통신하지 않으므로 기다리지 않는다.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::cache::Cache;
use crate::config::Config;
use crate::defs::{api_name, game_key, Defs};
use crate::exchange::{Early, Prices, Warm, DIGEST_HOURS};
use crate::item::ParsedItem;
use crate::net::{now, Http, NetError};
use crate::search::{checked_query, query_url, run_search, SearchConfig, SearchResult};
use std::collections::BTreeSet;
use crate::watcher::Game;

/// 자동 선택에서 제외할 리그 (이벤트/영구 리그)
const EXCLUDE: [&str; 9] = ["표준", "스탠다드", "하드코어", "솔로", "무자비", "Standard", "Hardcore", "SSF", "Ruthless"];

/// 조회 결과 (4단계에서 화면에 그린다. 지금은 로그로)
#[derive(Debug)]
pub enum Answer {
    /// 화폐류 시세. lines는 글 한 줄씩(로그·시험), view는 화면용 (띠·그림)
    Price { title: String, status: &'static str, lines: Vec<String>, criteria: Vec<String>, view: PriceView },
    /// 시세 대신 한 줄 안내 (거래 없음 / 준비 실패)
    Notice { title: String, message: String },
    /// 아직 데이터를 준비하는 중
    Preparing,
    /// 중간 결과까지만 받았는데 이 품목은 아직 없다 — '거래 없음'이라 단정하지 않는다
    Receiving { have: usize, total: i64 },
    /// 교환소 품목이 아니다 → 거래소 검색 (3b)
    TradeSearch,
    /// 미확인 고유 → 그 베이스의 고유들 (그림에 마우스를 올리면 이름·poe.ninja 시세)
    Uniques { base: String, picks: Vec<UniquePick> },
}

/// 미확인 고유 창의 한 칸
#[derive(Debug, Clone)]
pub struct UniquePick {
    pub name: String,
    /// 그림이 없으면(게임 데이터를 못 읽음) 이름을 적는다
    pub icon: Option<Arc<crate::icons::IconRef>>,
    pub price: UniquePrice,
}

#[derive(Debug, Clone)]
pub enum UniquePrice {
    Some(Money),
    /// poe.ninja에 그 고유의 값이 없다
    Missing,
    /// 시세를 아직 받는 중 (있는지 없는지 모른다)
    Pending,
}

/// 화폐 수량 하나: '14.5× [그림] 카오스 오브'
#[derive(Debug, Clone)]
pub struct Money {
    pub amount: String,
    /// 품목 id ('chaos') — 그림
    pub cur: String,
    /// 정식 이름 ('카오스 오브'). 비면 그림만
    pub name: String,
}

/// 정보 줄의 값
#[derive(Debug, Clone)]
pub enum InfoVal {
    /// 글 뒤에 ' · 값×그림' (체결: '1시간 전 · 1,240개 · 78,404×카오스')
    TextMoney(String, Money),
    Money(Money),
}

/// 시세 창 (화면용): 제목 품목의 그림, 가격 줄들 ('1× 그림 이름 = 14.5× 그림 이름'), 정보 줄들 (이름표, 값)
#[derive(Debug, Clone, Default)]
pub struct PriceView {
    pub item: Option<String>,
    pub rows: Vec<(Money, Money)>,
    pub info: Vec<(String, InfoVal)>,
    /// 지금 올려놓은 묶음의 값: ('×40', 값) — 보이는 화폐로 1개 이상일 때만
    pub stack: Option<(String, Money)>,
    /// 가격 줄 옆 '≈ 3.46× [카오스]' (chaos_alt)
    pub row_alt: Option<Money>,
    /// 인게임 시세의 시간 이동: (거래가 있던 시간대를 최근부터 센 번호 — 0이 가장 최근, 더 이전 거래가 있는가).
    /// poe.ninja 시세는 None
    pub nav: Option<(usize, bool)>,
    /// 올려놓은 묶음의 개수 — 왼쪽 위 그림에 창고처럼 적는다
    pub count: Option<u32>,
}

struct Wanted {
    game: Option<Game>,
    generation: u64,
    /// 리그를 바꿨다 → 들고 있던 원재료를 버리고 처음부터
    reset: bool,
}

pub struct Engine {
    http: Option<Http>,
    /// 설정 창에서 바꾸면 바로 바뀐다 (set_search_cfg)
    search_cfg: Mutex<SearchConfig>,
    cache: Cache,
    leagues: Mutex<HashMap<Game, String>>, // 설정값 또는 자동 선택된 리그
    league_lists: Mutex<HashMap<Game, Vec<(String, String)>>>, // 고를 수 있는 리그 (한 번만 받는다)
    prices: Mutex<HashMap<Game, Arc<Prices>>>,
    /// 시세보다 먼저 준비되는 거래소 검색 정의 (+ 그 리그). 시세가 준비되기 전에도 장비 검색이 되게.
    defs: Mutex<HashMap<Game, (Arc<Defs>, String)>>,
    wanted: Mutex<Wanted>,
    wake: Condvar,
    /// 켜진 게임에서 알아낸 설치 폴더 (게임 데이터로 화폐거래소 이름 다리를 만든다)
    game_dirs: Mutex<HashMap<Game, std::path::PathBuf>>,
    /// 최근 거래소 검색 결과 (검색 열쇠, 받은 시각, 결과) — 같은 조건을 곧 다시 찾으면 통신 없이 그대로
    recent: Mutex<Vec<(String, std::time::Instant, SearchResult)>>,
}

impl Engine {
    pub fn new(cfg: &Config, cache_dir: std::path::PathBuf, online: bool) -> Arc<Engine> {
        let http = if online { Http::new().map_err(|e| crate::log!("{e}")).ok() } else { None };
        Self::with_http(cfg, cache_dir, http)
    }

    /// 통신 수단을 정해 만든다 (시험은 재생 Http로 — 통신 없이 검색·리그 목록까지 원래 코드로)
    pub fn with_http(cfg: &Config, cache_dir: std::path::PathBuf, http: Option<Http>) -> Arc<Engine> {
        let mut leagues = HashMap::new();
        for (g, k) in [(Game::Poe1, "league_poe1"), (Game::Poe2, "league_poe2")] {
            let l = cfg.str(k);
            if !l.is_empty() {
                leagues.insert(g, l);
            }
        }
        Arc::new(Engine {
            http,
            search_cfg: Mutex::new(search_config(cfg)),
            cache: Cache::new(cache_dir),
            leagues: Mutex::new(leagues),
            league_lists: Mutex::new(HashMap::new()),
            prices: Mutex::new(HashMap::new()),
            defs: Mutex::new(HashMap::new()),
            wanted: Mutex::new(Wanted { game: None, generation: 0, reset: false }),
            wake: Condvar::new(),
            game_dirs: Mutex::new(HashMap::new()),
            recent: Mutex::new(Vec::new()),
        })
    }

    // ---------------- 리그 ----------------

    /// 고를 수 있는 리그 [(id, 표시 이름)]. 실행 중에 바뀌지 않으므로 한 번만 받는다 (통신한다).
    pub fn league_list(&self, game: Game) -> Option<Vec<(String, String)>> {
        if let Some(l) = self.league_lists.lock().unwrap().get(&game) {
            return Some(l.clone());
        }
        let v = self.http.as_ref()?.trade_get(&format!("/api/{}/data/leagues", api_name(game))).ok()?;
        let mut seen: Vec<(String, String)> = Vec::new();
        for lg in v["result"].as_array().into_iter().flatten() {
            let Some(id) = lg["id"].as_str() else { continue };
            if seen.iter().any(|(i, _)| i == id) {
                continue; // POE1은 같은 리그가 realm마다 하나씩 온다
            }
            seen.push((id.to_string(), lg["text"].as_str().unwrap_or(id).to_string()));
        }
        if !seen.is_empty() {
            self.league_lists.lock().unwrap().insert(game, seen.clone());
        }
        Some(seen)
    }

    /// 지금 쓰는 리그 (통신 없이 아는 것만)
    pub fn current_league(&self, game: Game) -> Option<String> {
        self.leagues.lock().unwrap().get(&game).cloned()
    }

    /// 리그를 바꾼다 → 그 게임 데이터를 버리고 새 리그로 다시 준비한다
    /// (전에 보던 리그면 디스크 캐시에서 통신 없이 돌아온다)
    pub fn set_league(&self, game: Game, league: &str) {
        self.leagues.lock().unwrap().insert(game, league.to_string());
        self.prices.lock().unwrap().remove(&game);
        self.defs.lock().unwrap().remove(&game);
        let mut w = self.wanted.lock().unwrap();
        w.reset = true;
        w.generation += 1;
        self.wake.notify_all();
    }

    fn league(&self, game: Game) -> Option<String> {
        if let Some(l) = self.leagues.lock().unwrap().get(&game) {
            return Some(l.clone());
        }
        let seen = self.league_list(game)?;
        let first = seen.first()?.0.clone();
        let pick = seen
            .iter()
            .find(|(id, text)| !EXCLUDE.iter().any(|x| format!("{id}{text}").contains(x)))
            .map(|(id, _)| id.clone())
            .unwrap_or(first);
        self.leagues.lock().unwrap().insert(game, pick.clone());
        Some(pick)
    }

    // ---------------- 준비 스레드 ----------------

    /// 지금 하는 게임을 알린다 (None = 게임 없음 → 데이터를 내려놓는다)
    pub fn set_game(&self, game: Option<Game>) {
        let mut w = self.wanted.lock().unwrap();
        if w.game != game {
            w.game = game;
            w.generation += 1;
            self.wake.notify_all();
        }
    }

    /// 켜진 게임의 설치 폴더를 알린다 (set_game보다 먼저 부르면 첫 준비부터 쓴다)
    /// 바뀌었으면 true
    pub fn set_game_dir(&self, game: Game, dir: std::path::PathBuf) -> bool {
        self.game_dirs.lock().unwrap().insert(game, dir.clone()).as_ref() != Some(&dir)
    }

    pub fn start(self: &Arc<Engine>) {
        let me = self.clone();
        let _ = std::thread::Builder::new().name("warm".into()).spawn(move || {
            crate::util::background_priority();
            me.run()
        });
    }

    /// 다음 확인 시각까지. 인게임 집계는 한 시간에 한 번만 나오므로 정시 3분과 33분에만.
    fn warm_delay() -> f64 {
        let t = now();
        let hour = (t as i64 / 3600 * 3600) as f64;
        let marks = [hour + 180.0, hour + 1980.0, hour + 3600.0 + 180.0];
        let next = marks.iter().copied().filter(|m| *m > t).fold(f64::INFINITY, f64::min);
        (next - t).max(60.0)
    }

    fn run(self: Arc<Engine>) {
        let mut warm: Option<Warm> = None;
        loop {
            let (game, generation) = {
                let mut w = self.wanted.lock().unwrap();
                if std::mem::take(&mut w.reset) {
                    warm = None; // 리그를 바꿨다
                }
                (w.game, w.generation)
            };
            match game {
                None => {
                    if let Some(old) = warm.take() {
                        self.prices.lock().unwrap().clear(); // 다 내려놓는다 — 다시 켜면 디스크에서 되살린다
                        self.defs.lock().unwrap().clear();
                        // 작업 상태(집계 시간대·poe.ninja·이름 대응표)를 먼저 풀어야 힙 정리 때 같이 돌려준다
                        let game = old.game;
                        let t = std::time::Instant::now();
                        drop(old);
                        release_game(game);
                        // 쉬는 상태: RAM에 올라와 있던 쪽도 비운다 (작업 관리자 '메모리', 2026-12-15 사용자 요청)
                        crate::util::trim_working_set();
                        let ms = t.elapsed().as_secs_f64() * 1000.0;
                        let (_, commit) = crate::util::memory_mb();
                        let (heap, heap_main) = crate::util::heap_in_use_mb();
                        let own = crate::util::private_ws_mb().unwrap_or(0.0);
                        crate::log!(
                            "시세 데이터를 메모리에서 내렸습니다 (커밋 {commit:.1} MB — 그중 힙에서 쓰는 것 {heap:.1} MB (기본 힙 {heap_main:.1}), 메모리(작업 관리자) {own:.1} MB, 정리 {ms:.0} ms)"
                        );
                    }
                }
                Some(g) => {
                    if let Some(old) = warm.take_if(|w| w.game != g) {
                        // 게임을 바꿨다 → 안 쓰는 쪽은 내린다
                        self.prices.lock().unwrap().clear();
                        self.defs.lock().unwrap().clear();
                        let game = old.game;
                        drop(old);
                        release_game(game);
                    }
                    if warm.is_none() {
                        if let Some(league) = self.league(g) {
                            warm = Some(Warm::new(g, league));
                        }
                    }
                    if let Some(w) = warm.as_mut() {
                        w.game_dir = self.game_dirs.lock().unwrap().get(&g).cloned();
                        let t0 = std::time::Instant::now();
                        let league = w.league.clone();
                        // 다 받기 전에 먼저 내놓는 것: 검색 정의(디스크 → 새로 받으면 바꿔 끼움)와 덜 받은 시세.
                        // 이미 다 받은 시세가 있으면(30분 갱신) 그걸 덜 받은 것으로 바꾸지 않는다
                        let early = |e: Early| match e {
                            Early::Defs(d) => {
                                self.defs.lock().unwrap().insert(g, (d, league.clone()));
                                crate::log!(
                                    "검색 정의 준비: {} {} — 장비 검색 가능 ({:.1}초)",
                                    g.label(),
                                    league,
                                    t0.elapsed().as_secs_f64()
                                );
                            }
                            Early::Prices(p, why) => {
                                let mut map = self.prices.lock().unwrap();
                                if map.get(&g).is_some_and(|old| old.complete) {
                                    return;
                                }
                                // 처음은 디스크에 있던 것으로 먼저 띄우고, 받는 중에 새로 들어오면 중간 갱신
                                let head = match &why {
                                    None => "시세 먼저 띄움 (디스크)".to_string(),
                                    Some(w) => format!("시세 중간 갱신 ({w})"),
                                };
                                crate::log!(
                                    "{head}: {} — 집계 {}시간 · poe.ninja {} ({:.1}초)",
                                    g.label(),
                                    p.window.len(),
                                    if p.has_ninja() { "있음" } else { "없음" },
                                    t0.elapsed().as_secs_f64()
                                );
                                map.insert(g, Arc::new(p));
                            }
                        };
                        if let Some(p) = w.refresh_staged(self.http.as_ref(), &self.cache, early) {
                            crate::log!(
                                "시세 준비: {} {} — 집계 {}시간 · poe.ninja {} ({:.1}초)",
                                g.label(),
                                p.league,
                                p.window.len(),
                                if p.has_ninja() { "있음" } else { "없음" },
                                t0.elapsed().as_secs_f64()
                            );
                            self.prices.lock().unwrap().insert(g, Arc::new(p));
                        } else {
                            crate::log!("시세를 준비하지 못했습니다 ({}) — 다음 확인 때 다시", g.label());
                        }
                    }
                }
            }
            // 갱신 시각까지 또는 게임이 바뀔 때까지 잔다
            let w = self.wanted.lock().unwrap();
            if w.generation == generation {
                let wait = if w.game.is_some() { Duration::from_secs_f64(Self::warm_delay()) } else { Duration::from_secs(86400) };
                let _ = self.wake.wait_timeout_while(w, wait, |w| w.generation == generation);
            }
        }
    }

    /// 시험·비교용: 지금 스레드에서 한 번 준비한다 (온라인이면 통신, 아니면 디스크만)
    #[allow(dead_code)]
    pub fn prepare_now(&self, game: Game) -> Option<Arc<Prices>> {
        let league = self.league(game)?;
        let p = Arc::new(Warm::new(game, league).refresh(self.http.as_ref(), &self.cache)?);
        self.prices.lock().unwrap().insert(game, p.clone());
        Some(p)
    }

    // ---------------- 조회 ----------------

    pub fn prices(&self, game: Game) -> Option<Arc<Prices>> {
        self.prices.lock().unwrap().get(&game).cloned()
    }

    /// 거래소 검색에 쓸 정의·리그 (+ 시세가 준비됐으면 매물 환산용 시세). 시세가 아직이면 먼저 준비된 정의로.
    pub fn search_defs(&self, game: Game) -> Option<(Arc<Defs>, String, Option<Arc<Prices>>)> {
        if let Some(p) = self.prices(game) {
            return Some((p.defs.clone(), p.league.clone(), Some(p)));
        }
        self.defs.lock().unwrap().get(&game).map(|(d, l)| (d.clone(), l.clone(), None))
    }

    /// 화폐류면 시세를 바로 낸다 (거래가 없으면 안내).
    pub fn answer(&self, item: &ParsedItem) -> Answer {
        match self.answer_at(item, 0) {
            Answer::TradeSearch => self.unidentified_uniques(item).unwrap_or(Answer::TradeSearch),
            a => a,
        }
    }

    /// 미확인 고유면 그 베이스의 고유들 (하나뿐이어도). 목록에 없는 베이스면 None → 예전처럼 베이스로 거래소 검색
    fn unidentified_uniques(&self, item: &ParsedItem) -> Option<Answer> {
        if !item.unidentified || item.rarity != "고유" || !item.name.is_empty() {
            return None;
        }
        let (defs, _, prices) = self.search_defs(item.game)?;
        let names = defs.uniques_of(&item.base_type);
        if names.is_empty() {
            return None;
        }
        let wanted = unique_art_hints(&defs, prices.as_deref(), &item.base_type, &names);
        let icons = crate::icons::uniques(item.game, &item.base_type, &wanted);
        let prices = prices.filter(|p| p.ninja_unique_count() > 0);
        let mut it = item.clone();
        let picks = names
            .into_iter()
            .zip(icons)
            .map(|(name, icon)| {
                it.name = name.clone();
                let price = match &prices {
                    Some(p) => ninja_unique(p, &it).map_or(UniquePrice::Missing, UniquePrice::Some),
                    None => UniquePrice::Pending,
                };
                UniquePick { name, icon, price }
            })
            .collect();
        Some(Answer::Uniques { base: item.base_type.clone(), picks })
    }

    /// 시세 창 [◀ 이전 시간]/[다음 시간 ▶]: 거래가 있던 시간대를 최근부터 세어 back번째 시세
    pub fn answer_at(&self, item: &ParsedItem, back: usize) -> Answer {
        let name = item.search_label();
        let ready = self.prices(item.game).filter(|p| p.has_ingame() || p.has_ninja());
        if let Some(p) = ready.as_ref().filter(|p| !p.complete) {
            return self.answer_partial(item, p, back);
        }
        let Some(p) = ready else {
            // 시세는 아직 — 장비이거나 화폐 목록(static)에 없는 물건이면 거래소 검색이라 정의만 있으면 된다.
            // 화폐 목록에 있는 것(화폐·조각·카드…)은 교환소 품목인지 시세를 봐야 알아서 기다린다.
            return match self.search_defs(item.game) {
                Some((d, ..)) if d.is_equipment(&item.base_type) || d.static_of(name).is_none() => Answer::TradeSearch,
                _ => Answer::Preparing,
            };
        };
        // 이름이 카드·젬과 같은 고유 장비 ('인내' 등)는 교환소로 보내지 않는다
        if p.defs.is_equipment(&item.base_type) {
            return Answer::TradeSearch;
        }
        if !p.is_exchangeable(name) {
            // 거래소 화폐 목록(static)엔 없는데 게임 데이터 이름으로 교환소에 나온 품목 — 리그 중간에 추가돼
            // 목록에 아직 없거나, 번역이 한쪽만 먼저 바뀐 것(게임은 한글·목록은 영어, 또는 반대).
            // 일반 거래소에도 정의가 없을 가능성이 크니 인게임 시세를 보여 준다 (poe.ninja는 목록 id가 필요해 없다).
            if p.defs.static_of(name).is_none() && p.seen_on_exchange(name) {
                return self.price_answer(name, item.stack, &p, back).unwrap_or_else(|| Answer::Notice {
                    title: name.to_string(),
                    message: format!("{DIGEST_HOURS}시간 내 거래 없음"),
                });
            }
            return Answer::TradeSearch;
        }
        if let Some(a) = self.price_answer(name, item.stack, &p, back) {
            return a;
        }
        // 묶음은 교환소 품목인데 이 물건은 교환소에 나온 적이 없다 (조각 묶음의 초대 등) → 일반 거래소 검색
        if !p.seen_on_exchange(name) {
            return Answer::TradeSearch;
        }
        Answer::Notice { title: name.to_string(), message: format!("{DIGEST_HOURS}시간 내 거래 없음") }
    }

    /// 인게임 집계 → poe.ninja 순으로 시세가 있으면 그 답. back > 0(지난 시간대)은 인게임만
    fn price_answer(&self, name: &str, stack: Option<u32>, p: &Prices, back: usize) -> Option<Answer> {
        let stack_n = stack.filter(|n| *n > 1); // 1개면 창고처럼 안 적는다
        let item = p.defs.static_of(name).map(|s| s.id.clone());
        if let Some(r) = p.ingame_rate_at(name, back) {
            let mut lines =
                vec![if r.is_pivot { format!("1 신성 = {} {}", fmt(r.avg), r.unit_ko) } else { unit_line(r.avg, r.unit_ko) }];
            // 체결: 몇 시간 전 · 거래 수 · 거래 규모(기준 화폐 환산)
            let traded = format!("{}시간 전 · {}개", r.ago_hours, group(r.volume as f64));
            lines.push(format!("{traded} 체결 · {} {}어치", group(r.value), r.unit_ko));
            let money = Money { amount: group(r.value), cur: crate::exchange::pivot_id(p.game).to_string(), name: String::new() };
            let info = vec![("체결".to_string(), InfoVal::TextMoney(traded, money))];
            let criteria = if r.via_other { vec!["다른 화폐 경유 환산".to_string()] } else { vec![] };
            // 설정 price_main_currency: 가격 줄을 가장 많이 거래된 기본 화폐로 (그 짝의 실제 평균값, 환산 없이) — 카오스 환산도 없다.
            // 끄면 기준 화폐 + 카오스 환산
            let main = self.search_cfg().main_currency;
            let rows = match r.pair.filter(|_| main) {
                Some((id, a)) => price_rows_to(p, name, item.as_deref(), a, id, id),
                None => price_rows(p, name, item.as_deref(), r.avg, r.is_pivot),
            };
            let chaos = chaos_rate(p, Some(r.ago_hours));
            let stack = stack_value(p, item.as_deref(), stack, r.avg, r.is_pivot, chaos);
            let row_alt = if main { None } else { chaos_alt(p, item.as_deref(), r.avg, r.is_pivot, chaos) };
            let view = PriceView { item, rows, info, stack, row_alt, nav: Some((back, r.older)), count: stack_n };
            return Some(Answer::Price { title: name.to_string(), status: "인게임 교환소", lines, criteria, view });
        }
        if back > 0 {
            return None;
        }
        if let Some(r) = p.market_rate(name) {
            let mut lines =
                vec![if r.is_pivot { format!("1 신성 = {} {}", fmt(r.price), r.unit_ko) } else { unit_line(r.price, r.unit_ko) }];
            let mut info = Vec::new();
            if r.volume_value != 0.0 {
                lines.push(format!("거래 규모 {} {}어치", group(r.volume_value.round()), r.primary_ko));
                let m = Money { amount: group(r.volume_value.round()), cur: r.primary_id.to_string(), name: String::new() };
                info.push(("거래 규모".to_string(), InfoVal::Money(m)));
            }
            let rows = price_rows(p, name, item.as_deref(), r.price, r.is_pivot);
            let chaos = chaos_rate(p, None);
            let stack = stack_value(p, item.as_deref(), stack, r.price, r.is_pivot, chaos);
            let row_alt = chaos_alt(p, item.as_deref(), r.price, r.is_pivot, chaos);
            let view = PriceView { item, rows, info, stack, row_alt, nav: None, count: stack_n };
            return Some(Answer::Price { title: name.to_string(), status: "교환 시세(집계)", lines, criteria: vec![], view });
        }
        None
    }

    /// 다 받기 전(중간 결과)의 답. 시세가 있으면 보여 주되 '받는 중'을 붙이고, 없으면 '받는 중'.
    /// 교환소 품목인지(묶음·낱개)는 다 받은 뒤에만 판단한다 — 덜 받은 데이터로 따지면 진짜 교환소
    /// 품목도 '나온 적 없음'으로 보여 일반 거래소 검색으로 잘못 넘어간다.
    fn answer_partial(&self, item: &ParsedItem, p: &Prices, back: usize) -> Answer {
        let name = item.search_label();
        if p.defs.is_equipment(&item.base_type) {
            return Answer::TradeSearch;
        }
        if p.defs.static_of(name).is_none() {
            // 화폐 목록에 없는 물건은 보통 시세와 무관 — 받은 데까지의 교환소 집계에 나온 것만 시세로
            // (아직 안 받은 시간대에만 있는 품목은 거래소 검색으로 간다: 덜 받은 데이터로 '받는 중'을 붙잡지 않는다)
            if p.seen_on_exchange(name) {
                if let Some(Answer::Price { title, status, lines, mut criteria, view }) = self.price_answer(name, item.stack, p, back) {
                    criteria.push(format!("최신 집계 받는 중 ({}/{DIGEST_HOURS}시간)", p.window.len()));
                    return Answer::Price { title, status, lines, criteria, view };
                }
            }
            return Answer::TradeSearch;
        }
        let progress = format!("최신 집계 받는 중 ({}/{DIGEST_HOURS}시간)", p.window.len());
        match self.price_answer(name, item.stack, p, back) {
            Some(Answer::Price { title, status, lines, mut criteria, view }) => {
                criteria.push(progress);
                Answer::Price { title, status, lines, criteria, view }
            }
            _ => Answer::Receiving { have: p.window.len(), total: DIGEST_HOURS },
        }
    }

    /// 설정 창에서 검색 설정을 바꿨다 → 다음 검색부터
    pub fn set_search_cfg(&self, cfg: &Config) {
        *self.search_cfg.lock().unwrap() = search_config(cfg);
    }

    fn search_cfg(&self) -> SearchConfig {
        self.search_cfg.lock().unwrap().clone()
    }

    /// 거래소 검색 (옵션 창에서 고른 것으로). 작업 스레드에서 부른다 (통신한다).
    /// 같은 조건을 REUSE_SECS 안에 다시 찾으면 통신하지 않고 지난 결과를 다시 보여 준다 — 거래소 요청 제한도 아낀다
    pub fn trade_search(&self, item: &ParsedItem, selected: &BTreeSet<String>) -> Result<SearchResult, NetError> {
        let http = self.http.as_ref().ok_or_else(|| NetError::Other("통신할 수 없습니다".into()))?;
        let (defs, league, prices) =
            self.search_defs(item.game).ok_or_else(|| NetError::Other("검색 정의 데이터 준비 중 — 잠시 후 다시".into()))?;
        let sc = self.search_cfg();
        let key = search_key(&defs, item, &league, selected, &sc);
        if let Some(r) = key.as_deref().and_then(|k| self.reuse(k)) {
            return Ok(r);
        }
        let mut r = run_search(http, &defs, prices.as_deref(), item, &league, selected, &sc)?;
        r.ninja = prices.as_deref().and_then(|p| ninja_unique(p, item));
        if let Some(k) = key {
            let mut recent = self.recent.lock().unwrap();
            recent.retain(|(kk, t, _)| *kk != k && t.elapsed().as_secs() < REUSE_SECS);
            recent.push((k, std::time::Instant::now(), r.clone()));
            if recent.len() > REUSE_KEEP {
                recent.remove(0);
            }
        }
        Ok(r)
    }

    /// 시험: 최근 검색을 잊는다 (화면 시험이 배율마다 같은 검색을 해도 매번 첫 검색 화면이 나오게)
    #[cfg(test)]
    pub fn forget_recent_searches(&self) {
        self.recent.lock().unwrap().clear();
    }

    /// 같은 검색을 방금 했으면 그 결과 (몇 초 전인지 덧붙인다)
    fn reuse(&self, key: &str) -> Option<SearchResult> {
        let recent = self.recent.lock().unwrap();
        let (_, t, r) = recent.iter().rev().find(|(k, t, _)| k == key && t.elapsed().as_secs() < REUSE_SECS)?;
        let mut r = r.clone();
        let note = format!("{}초 전에 같은 조건으로 검색한 결과 (통신 없이 다시 보여 줌)", t.elapsed().as_secs());
        r.note = if r.note.is_empty() { note } else { format!("{note} · {}", r.note) };
        crate::log!("  검색 재사용: {}초 전 결과", t.elapsed().as_secs());
        Some(r)
    }

    /// 검색하지 않고 브라우저로 넘길 주소 (용병 그룹이 둘 이상일 때)
    pub fn trade_url(&self, item: &ParsedItem, selected: &BTreeSet<String>) -> Result<String, NetError> {
        let (defs, league, _) =
            self.search_defs(item.game).ok_or_else(|| NetError::Other("검색 정의 데이터 준비 중 — 잠시 후 다시".into()))?;
        let sc = self.search_cfg();
        let (query, info) = checked_query(&defs, item, selected, &sc.status)?;
        if !info.intl_only.is_empty() && !sc.global_site {
            return Err(NetError::Other(format!(
                "카카오 거래소에 아직 없는 옵션이 있어 브라우저로 열 수 없습니다: {}",
                info.intl_only.join(", ")
            )));
        }
        Ok(query_url(item.game, &league, &query, sc.global_site))
    }

    #[allow(dead_code)]
    pub fn game_key(game: Game) -> &'static str {
        game_key(game)
    }
}

/// 같은 조건 검색을 지난 결과로 다시 보여 주는 시간(초)과 기억해 두는 검색 수
const REUSE_SECS: u64 = 60;
const REUSE_KEEP: usize = 8;

/// 검색 열쇠: 게임·리그·쿼리(고른 옵션과 방향이 다 들어 있다)·결과 설정, 그리고 받은 뒤 결과를 고르는 데
/// 쓰는 아이템 이름·희귀도 (희귀도 없는 아이템은 이름으로 매물을 거른다). 쿼리를 못 만들면 None (재사용 안 함)
/// config.json → 검색 설정. 숫자 설정은 없거나 1 미만이면 기본값
pub fn search_config(cfg: &Config) -> SearchConfig {
    let num = |k: &str, d: usize| match cfg.f64(k) {
        v if v >= 1.0 => v as usize,
        _ => d,
    };
    SearchConfig {
        status: Some(cfg.str("search_status")).filter(|s| !s.is_empty()).unwrap_or_else(|| "securable".into()),
        result_count: num("result_count", 10),
        rank: cfg.bool("rank_by_ingame_rate"),
        price_pool: num("price_pool", 10),
        global_site: cfg.str("browser_site") == "global",
        main_currency: cfg.bool("price_main_currency"),
    }
}

/// 같은 검색인지 가리는 열쇠 — 설정도 넣는다 (브라우저 거래소를 바꾸면 결과 창의 주소가 달라진다)
fn search_key(defs: &Defs, item: &ParsedItem, league: &str, selected: &BTreeSet<String>, cfg: &SearchConfig) -> Option<String> {
    let (q, _) = checked_query(defs, item, selected, &cfg.status).ok()?;
    Some(format!(
        "{}|{league}|{}|{}|{}|{}|{}|{}|{q}",
        game_key(item.game),
        item.rarity,
        item.name,
        cfg.result_count,
        cfg.rank,
        cfg.price_pool,
        cfg.global_site
    ))
}

/// 게임 하나의 데이터를 내린 뒤: 그 게임의 옵션 문구 틀(약 19MB)·그림 캐시까지 내리고 힙을 정리한다.
/// (시세·정의는 부르는 쪽이 이미 내렸다. 클립보드 문구는 몇 KB라 남겨 둔다)
fn release_game(game: Game) {
    crate::statdesc::remove(game);
    crate::icons::release(game);
    // 비운 힙 블록을 운영체제에 돌려준다 (안 하면 커밋이 그대로 남아 보인다)
    crate::util::give_back_heap();
}

/// 천 단위 쉼표 (정수 부분)
fn group(x: f64) -> String {
    let neg = x < 0.0;
    let digits = format!("{}", x.abs().round() as u64);
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if neg { format!("-{out}") } else { out }
}

/// 수 표시: 정수면 쉼표, 1 이상이면 소수 둘째 자리, 1 미만은 유효숫자 3개
pub fn fmt(x: f64) -> String {
    if x == x.trunc() || x >= 1000.0 {
        return group(x.round());
    }
    if x >= 1.0 {
        let s = format!("{:.2}", x);
        let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
        return format!("{}.{frac}", group(int.parse::<f64>().unwrap_or(0.0)));
    }
    // '{:.3g}': 유효숫자 3개, 뒤 0 제거
    if x <= 0.0 {
        return format!("{x}");
    }
    let exp = x.log10().floor() as i32;
    let decimals = (2 - exp).max(0) as usize;
    let s = format!("{:.*}", decimals, x);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

/// 정의의 정식 이름 ('카오스 오브'). 모르면 짧은 이름
fn full_name(p: &Prices, id: &str, short: &str) -> String {
    p.defs.statics.iter().find(|s| s.id == id).map_or_else(|| short.to_string(), |s| s.name.clone())
}

/// 값을 매기는 화폐: 보통은 기준 화폐(POE1 카오스 / POE2 엑잘), 기준 화폐 자체는 신성으로.
/// (기준 화폐면 들어온 가격이 '신성 1개 = 기준 화폐 몇 개'라 뒤집는다) → (화폐 id, 짧은 이름, 1개 값)
fn target(p: &Prices, price: f64, is_pivot: bool) -> (&'static str, &'static str, f64) {
    if is_pivot {
        ("divine", "신성", if price > 0.0 { 1.0 / price } else { 0.0 })
    } else {
        (crate::exchange::pivot_id(p.game), crate::exchange::unit_ko(p.game), price)
    }
}

/// 시세 창의 가격 줄 하나 — 늘 조회한 품목이 왼쪽: '1× [그림] 엑잘티드 오브 = 1.08× [그림] 카오스 오브'.
/// 1개가 기준 화폐 1개보다 싸면 '8.66× 연금술의 오브 = 1× 카오스 오브'만 (작은 소수보다 읽기 쉽다).
/// 기준 화폐 자체는 신성으로: '180.35× 카오스 오브 = 1× 신성한 오브'
fn price_rows(p: &Prices, name: &str, item: Option<&str>, price: f64, is_pivot: bool) -> Vec<(Money, Money)> {
    let (tid, tshort, per) = target(p, price, is_pivot);
    price_rows_to(p, name, item, per, tid, tshort)
}

/// price_rows의 몸통: 1개 = per× tid (tshort는 정의에 없을 때의 이름)
fn price_rows_to(p: &Prices, name: &str, item: Option<&str>, per: f64, tid: &str, tshort: &str) -> Vec<(Money, Money)> {
    let to = |amount: String| Money { amount, cur: tid.to_string(), name: full_name(p, tid, tshort) };
    let me = |amount: String| Money { amount, cur: item.unwrap_or_default().to_string(), name: name.to_string() };
    if per > 0.0 && per < 1.0 {
        vec![(me(fmt(1.0 / per)), to("1".into()))]
    } else {
        vec![(me("1".into()), to(fmt(per)))]
    }
}

/// POE2 카오스 1개 = 엑잘 몇 개 — '카오스 오브'를 조회하면 보이는 그 시세.
/// 인게임 시세면 같은 시간대(ago_hours), 아니면 가장 최근. POE1은 None (카오스가 기준 화폐)
fn chaos_rate(p: &Prices, ago_hours: Option<i64>) -> Option<f64> {
    if p.game != Game::Poe2 {
        return None;
    }
    let chaos_name = full_name(p, "chaos", "카오스 오브");
    let at = |back: usize| p.ingame_rate_at(&chaos_name, back).filter(|r| !r.is_pivot && !r.via_other && r.avg > 0.0);
    let same_hour = ago_hours.and_then(|h| {
        (0..DIGEST_HOURS as usize).map_while(&at).find(|r| r.ago_hours >= h).filter(|r| r.ago_hours == h)
    });
    same_hour.or_else(|| at(0)).map(|r| r.avg).or_else(|| p.pivot_price("chaos")).filter(|r| *r > 0.0)
}

/// POE2 가격 줄 옆 카오스 환산: '1× 기회의 오브 = 22.64× [엑잘]  ≈ 3.46× [카오스]' (2026-12-16 사용자 요청).
/// 엑잘·카오스 자체, 신성으로 매긴 줄(엑잘 자체)은 없다
fn chaos_alt(p: &Prices, item: Option<&str>, price: f64, is_pivot: bool, chaos: Option<f64>) -> Option<Money> {
    if p.game != Game::Poe2 || is_pivot || matches!(item, Some("chaos" | "exalted")) || price <= 0.0 {
        return None;
    }
    let chaos = chaos?;
    // price_rows와 같은 줄: 1 엑잘보다 싸면 오른쪽이 '1× 엑잘'
    let right_ex = if price < 1.0 { 1.0 } else { price };
    Some(Money { amount: fmt(right_ex / chaos), cur: "chaos".into(), name: String::new() })
}

/// 신성 1개 = 기준 화폐 몇 개 (인게임 환율 → 없으면 poe.ninja)
fn divine_rate(p: &Prices) -> Option<f64> {
    p.pivot_price("divine")
        .or_else(|| p.defs.statics.iter().find(|s| s.id == "divine").and_then(|s| p.market_rate(&s.name)).map(|r| r.price))
        .filter(|r| *r > 0.0)
}

/// 올려놓은 묶음의 값: '×40' → 43.2× 카오스. 신성 1개 이상이면 신성으로 (7,214 카오스 → 40 신성).
/// POE2는 엑잘 → 카오스 1개 이상이면 카오스 → 신성 1개 이상이면 신성 (chaos = 카오스 1개의 엑잘 값, 2026-12-16 사용자 요청).
/// 기준 화폐 자체는 늘 신성으로, 신성 자체는 기준 화폐로 (신성을 신성으로 세면 개수와 같아 쓸모없다).
/// 보이는 화폐로 1개가 안 되면 안 보인다 (연금 5개 0.58 카오스, 카오스 1개 0.0055 신성)
fn stack_value(p: &Prices, item: Option<&str>, stack: Option<u32>, price: f64, is_pivot: bool, chaos: Option<f64>) -> Option<(String, Money)> {
    let n = stack.filter(|n| *n > 0)? as f64;
    let (tid, _, per) = target(p, price, is_pivot);
    let total = per * n;
    let (amount, cur) = match (divine_rate(p), chaos) {
        (Some(d), _) if !is_pivot && item != Some("divine") && total >= d => (total / d, "divine"),
        (_, Some(c)) if !is_pivot && item != Some("chaos") && total >= c => (total / c, "chaos"),
        _ => (total, tid),
    };
    if amount < 1.0 {
        return None;
    }
    Some((format!("×{}", group(n)), Money { amount: fmt(amount), cur: cur.to_string(), name: String::new() }))
}

/// 고유 이름마다 poe.ninja가 알려 주는 그림 경로 — 게임의 보관함 표보다 먼저 쓴다
/// (서판·유물은 그 표에 없고, 베이스마다 그림이 다른 고유 '장대한 파장'도 여기 것이 맞다)
fn unique_art_hints(defs: &Defs, prices: Option<&Prices>, base: &str, names: &[String]) -> Vec<(String, Option<String>)> {
    let art = |n: &String| {
        let (en, en_base) = defs.unique_en.get(&(n.clone(), base.to_string()))?;
        prices?.ninja_uniques(en, en_base).into_iter().find_map(|l| l.2.i.clone())
    };
    names.iter().map(|n| (n.clone(), art(n))).collect()
}

/// 고유 아이템의 poe.ninja 시세 (국제 서버 매물 기준, 옵션 수치는 보지 않는 고유당 값 하나).
/// 화폐는 묶음 값과 같은 차례: POE2 엑잘 → 카오스 1개 이상이면 카오스 → 신성 1개 이상이면 신성, POE1 카오스 → 신성.
/// 환율은 poe.ninja 고유 시세 응답의 것 (poe.ninja 화면과 같은 값). POE1은 링크(5·6링크면 그 줄, 아니면 링크 없는 줄)를 맞추고,
/// 변형이 여럿이면 매물이 가장 많은 줄
pub fn ninja_unique(p: &Prices, item: &ParsedItem) -> Option<Money> {
    if item.rarity != "고유" || item.name.is_empty() {
        return None;
    }
    let (en_name, en_base) = p.defs.unique_en.get(&(item.name.clone(), item.base_type.clone()))?;
    let want_links = (item.max_links >= 5).then_some(item.max_links as u64);
    let line = p
        .ninja_uniques(en_name, en_base)
        .into_iter()
        .filter(|(links, _, l)| *links == want_links && l.p.is_some_and(|v| v > 0.0))
        .max_by(|a, b| a.2.v.unwrap_or(0.0).total_cmp(&b.2.v.unwrap_or(0.0)))?
        .2;
    let v = line.p?;
    // 고유 시세 응답의 환율 → 없으면 교환 시세 줄
    let rate = |id: &str| [format!("rate|stash|{id}"), id.to_string()].iter().find_map(|k| p.ninja_line(k).and_then(|l| l.p)).filter(|r| *r > 0.0);
    let (amount, cur) = match p.game {
        // POE2 값은 신성 단위, 엑잘·카오스 줄의 p는 그 1개의 신성 값
        Game::Poe2 => match (rate("chaos"), rate("exalted")) {
            _ if v >= 1.0 => (v, "divine"),
            (Some(c), _) if v >= c => (v / c, "chaos"),
            (_, Some(e)) => (v / e, "exalted"),
            _ => (v, "divine"),
        },
        // POE1 값은 카오스 단위, 신성 줄의 p는 신성 1개의 카오스 값
        Game::Poe1 => match rate("divine") {
            Some(d) if v >= d => (v / d, "divine"),
            _ => (v, "chaos"),
        },
    };
    Some(Money { amount: fmt(amount), cur: cur.to_string(), name: String::new() })
}

/// 1개당 가격. 1 기준화폐보다 싸면 '몇 개 = 1 카오스'도 (줄을 바꿔서)
fn unit_line(price: f64, unit: &str) -> String {
    let mut text = format!("1개 = {} {unit}", fmt(price));
    if price > 0.0 && price < 1.0 {
        text += &format!("\n{}개 = 1 {unit}", fmt(1.0 / price));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_format() {
        assert_eq!(fmt(3.0), "3");
        assert_eq!(fmt(1234.5), "1,235");
        assert_eq!(fmt(12.345), "12.35");
        assert_eq!(fmt(1234.0), "1,234");
        assert_eq!(fmt(0.5), "0.5");
        assert_eq!(fmt(0.012345), "0.0123");
        assert_eq!(fmt(0.1), "0.1");
        assert_eq!(group(1234567.0), "1,234,567");
    }

    /// 비교용 출력: CACHE_DIR의 캐시만으로 모든 static 품목의 시세를 계산해
    /// CACHE_DIR/rust_prices.json에 쓴다. 통신하지 않는다 (고치기 전후를 맞대어 볼 때).
    /// `cargo test --profile fast dump_prices -- --ignored`
    #[test]
    #[ignore]
    fn dump_prices() {
        use serde_json::json;
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        let mut out = serde_json::Map::new();
        for (g, var) in [(Game::Poe1, "LEAGUE_POE1"), (Game::Poe2, "LEAGUE_POE2")] {
            let Ok(league) = std::env::var(var) else { continue };
            eng.leagues.lock().unwrap().insert(g, league);
            let Some(p) = eng.prepare_now(g) else { continue };
            let mut rows = serde_json::Map::new();
            for s in &p.defs.statics {
                let ig = p.ingame_rate(&s.name).map(|r| json!([r.avg, r.volume, r.ago_hours, r.via_other, r.is_pivot]));
                let mk = p.market_rate(&s.name).map(|r| json!([r.price, r.is_pivot, r.volume_value]));
                rows.insert(s.name.clone(), json!({"ingame": ig, "market": mk, "exch": p.is_exchangeable(&s.name),
                                                   "pivot_price": p.pivot_price(&s.id)}));
            }
            out.insert(game_key(g).to_string(), serde_json::Value::Object(rows));
        }
        std::fs::write(std::path::Path::new(&dir).join("rust_prices.json"),
                       serde_json::to_string(&serde_json::Value::Object(out)).unwrap()).unwrap();
    }

    /// 시세가 준비되기 전(검색 정의만 있을 때): 장비·용병 소환장은 바로 거래소 검색, 화폐는 기다린다.
    /// `CACHE_DIR=캐시 폴더 cargo test --release answer_before_prices -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn answer_before_prices() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        let parse = |t: &str| crate::item::parse(t, Game::Poe1).unwrap();
        let helm = parse("아이템 종류: 투구\n아이템 희귀도: 희귀\n시험\n죄인 삼각모\n--------\n아이템 레벨: 84");
        let ring = parse("아이템 종류: 반지\n아이템 희귀도: 마법\n민첩한 금 반지\n--------\n아이템 레벨: 80");
        let warrant = parse("아이템 종류: 지도 조각\n아이템 희귀도: 일반\n용병 소환장\n--------\n빌드: 역학술사\n용병 레벨: 83");
        let orb = parse("아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n신성한 오브\n--------\n중첩 개수: 1/10");
        let kind = |a: Answer| match a {
            Answer::TradeSearch => "거래소 검색",
            Answer::Uniques { .. } => "미확인 고유",
            Answer::Preparing => "준비 중",
            _ => "시세",
        };
        // 아무것도 없을 때: 전부 준비 중
        assert_eq!(kind(eng.answer(&helm)), "준비 중");
        // 검색 정의만 먼저 (실행 중엔 준비 스레드가 시세 집계 전에 넣는다)
        let mut w = Warm::new(Game::Poe1, "Covens".into());
        let t0 = std::time::Instant::now();
        let d = w.load_defs(None, &eng.cache).expect("정의");
        println!("검색 정의 읽기 {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        eng.defs.lock().unwrap().insert(Game::Poe1, (d, "Covens".into()));
        for (name, it, want) in [("투구", &helm, "거래소 검색"), ("반지", &ring, "거래소 검색"), ("용병 소환장", &warrant, "거래소 검색"), ("신성한 오브", &orb, "준비 중")] {
            let got = kind(eng.answer(it));
            println!("  {name}: {got}");
            assert_eq!(got, want, "{name}");
        }
        assert!(eng.search_defs(Game::Poe1).is_some_and(|s| s.2.is_none()));
    }

    /// 실제 통신으로 단계별 시각을 잰다 (CACHE_DIR은 복사본을 줄 것 — 받은 것을 저장한다).
    /// `CACHE_DIR=… cargo test --release staged_online -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn staged_online() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        let http = Http::new().unwrap();
        let mut w = Warm::new(Game::Poe1, std::env::var("LEAGUE_POE1").unwrap_or_else(|_| "Covens".into()));
        let t0 = std::time::Instant::now();
        println!("정의 새로 받아야 함: {}", crate::defs::needs_refresh(&cache, Game::Poe1, Some(&w.league)));
        let p = w.refresh_staged(Some(&http), &cache, |e| match e {
            Early::Defs(_) => println!("{:>5.1}초 검색 정의 내놓음", t0.elapsed().as_secs_f64()),
            Early::Prices(p, why) => println!(
                "{:>5.1}초 중간 결과 ({}): 집계 {}시간 · poe.ninja {} · 신성한 오브 {}",
                t0.elapsed().as_secs_f64(),
                why.as_deref().unwrap_or("디스크"),
                p.window.len(),
                if p.has_ninja() { "있음" } else { "없음" },
                p.market_rate("신성한 오브").is_some() || p.ingame_rate("신성한 오브").is_some()
            ),
        });
        let p = p.expect("시세");
        println!("{:>5.1}초 다 받음: 집계 {}시간 · poe.ninja {}", t0.elapsed().as_secs_f64(), p.window.len(), p.has_ninja());
    }

    /// 다 받기 전(중간 결과)일 때: 시세 있는 화폐는 시세 + '받는 중', 없는 품목은 '받는 중'
    /// (거래 없음·일반 검색으로 단정하지 않는다), 장비는 그대로 검색.
    #[test]
    #[ignore]
    fn answer_partial_prices() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        let mut w = Warm::new(Game::Poe1, "Covens".into());
        let mut p = w.refresh(None, &eng.cache).expect("시세");
        assert!(p.complete, "다 받은 결과는 complete");
        p.complete = false; // 중간 결과인 척
        eng.prices.lock().unwrap().insert(Game::Poe1, Arc::new(p));
        let show = |text: &str| match eng.answer(&crate::item::parse(text, Game::Poe1).unwrap()) {
            Answer::TradeSearch => "거래소 검색".to_string(),
            Answer::Uniques { .. } => "미확인 고유".to_string(),
            Answer::Preparing => "준비 중".to_string(),
            Answer::Price { status, criteria, .. } => format!("시세 ({status}) {criteria:?}"),
            Answer::Notice { message, .. } => format!("안내: {message}"),
            Answer::Receiving { have, total } => format!("받는 중 {have}/{total}"),
        };
        let cases = [
            ("신성한 오브", "아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n신성한 오브\n--------\n중첩 개수: 1/10", "시세"),
            ("백열하는 초대", "아이템 종류: 기타 지도 아이템\n아이템 희귀도: 일반\n백열하는 초대\n--------\n아이템 레벨: 83", "받는 중"),
            ("투구", "아이템 종류: 투구\n아이템 희귀도: 희귀\n시험\n죄인 삼각모\n--------\n아이템 레벨: 84", "거래소 검색"),
        ];
        for (name, text, want) in cases {
            let got = show(text);
            println!("  {name}: {got}");
            assert!(got.starts_with(want), "{name}: {got}");
        }
        assert!(show(cases[0].1).contains("최신 집계 받는 중"));
    }

    /// 시세 창에 나갈 글 (24시간 변동 확인용). 디스크 캐시만 — 실행 중인 앱의 캐시를 복사해 쓴다.
    /// `CACHE_DIR=… LEAGUE_POE1=… LEAGUE_POE2=… cargo test --release print_price_lines -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_price_lines() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        // NOW=유닉스 초: 캐시가 지난 것이면 그때를 '지금'으로
        if let Some(t) = std::env::var("NOW").ok().and_then(|v| v.parse::<f64>().ok()) {
            crate::net::NOW_SHIFT.store((t - now()) as i64, std::sync::atomic::Ordering::Relaxed);
        }
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        for (g, var, names) in [
            (Game::Poe1, "LEAGUE_POE1", ["신성한 오브", "카오스 오브", "연금술의 오브", "엑잘티드 오브", "제왕의 오브"]),
            (Game::Poe2, "LEAGUE_POE2", ["신성한 오브", "카오스 오브", "엑잘티드 오브", "연금술의 오브", "제왕의 오브"]),
        ] {
            let Ok(league) = std::env::var(var) else { continue };
            eng.leagues.lock().unwrap().insert(g, league.clone());
            let Some(p) = eng.prepare_now(g) else { continue };
            println!("\n{} {league}: 창 {}시간", g.label(), p.window.len());
            // NAMES=이름,이름,… 이면 그 품목들로
            let custom: Vec<String> = std::env::var("NAMES").map(|v| v.split(',').map(|x| x.trim().to_string()).collect()).unwrap_or_default();
            let names: Vec<&str> = if custom.is_empty() { names.to_vec() } else { custom.iter().map(|x| x.as_str()).collect() };
            // BACKS=0,1,2 이면 거래가 있던 시간대를 거슬러 (시세 창 [◀ 이전 시간])
            let backs: Vec<usize> = std::env::var("BACKS").map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_else(|_| vec![0]);
            for n in names {
                for &back in &backs {
                    match eng.price_answer(n, Some(40), &p, back) {
                        Some(Answer::Price { status, lines, view, .. }) => {
                            let rows: Vec<String> = view.rows.iter().map(|(a, b)| format!("{}× {} = {}× {}", a.amount, a.name, b.amount, b.name)).collect();
                            println!("  {n} [{back}] ({status}): {lines:?} 띠 {rows:?} 40개 묶음 {:?} 이동 {:?}", view.stack.map(|(_, m)| format!("{}× {}", m.amount, m.cur)), view.nav);
                        }
                        _ => println!("  {n} [{back}]: 시세 없음"),
                    }
                }
            }
        }
    }

    /// 묶음은 교환소 품목인데 낱개는 교환소에 안 나오는 것(초대)은 일반 거래소 검색으로.
    /// 디스크 캐시만으로 시세를 준비한다. `CACHE_DIR=… cargo test --release answer_exchange_items -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn answer_exchange_items() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        eng.leagues.lock().unwrap().insert(Game::Poe1, "Covens".into());
        eng.prepare_now(Game::Poe1).expect("시세");
        let kind = |text: &str| match eng.answer(&crate::item::parse(text, Game::Poe1).unwrap()) {
            Answer::TradeSearch => "거래소 검색".to_string(),
            Answer::Uniques { .. } => "미확인 고유".to_string(),
            Answer::Preparing => "준비 중".to_string(),
            Answer::Price { status, .. } => format!("시세 ({status})"),
            Answer::Notice { message, .. } => format!("안내: {message}"),
            Answer::Receiving { have, total } => format!("받는 중 {have}/{total}"),
        };
        for (name, class) in [
            ("백열하는 초대", "기타 지도 아이템"),
            ("극성의 초대", "기타 지도 아이템"),
            ("신성한 오브", "스택 가능 화폐"),
            ("기억의 조각: 공포", "지도 조각"),
            ("공허의 조각", "지도 조각"),
            ("메릭의 두카트", "스택 가능 화폐"),
            ("심장의 투영", "점술 카드"),
        ] {
            let got = kind(&format!("아이템 종류: {class}\n아이템 희귀도: 일반\n{name}\n--------\n아이템 레벨: 83"));
            println!("  {name}: {got}");
        }
        let inv = kind("아이템 종류: 기타 지도 아이템\n아이템 희귀도: 일반\n백열하는 초대\n--------\n아이템 레벨: 83");
        assert_eq!(inv, "거래소 검색");
        // 화폐 목록엔 없고 게임 데이터 이름으로만 교환소에 나온 품목 → 인게임 시세 (CACHE_DIR에 게임 데이터 캐시가 있을 때)
        let ducat = kind("아이템 종류: 스택 가능 화폐
아이템 희귀도: 화폐
메릭의 두카트
--------
중첩 개수: 1/20");
        println!("  메릭의 두카트(희귀도 화폐): {ducat}");
        if eng.cache.path(&crate::client::file_name(Game::Poe1)).exists() {
            assert_eq!(ducat, "시세 (인게임 교환소)");
        }
        // 교환소 품목이 아닌 게임 데이터 이름(스킬 젬)은 그대로 거래소 검색
        let gem = kind("아이템 종류: 스킬 젬
아이템 희귀도: 젬
화염구
--------
레벨: 20");
        println!("  화염구(스킬 젬): {gem}");
        assert_eq!(gem, "거래소 검색");
        // 이번 규칙으로 '거래 없음' 안내 → 거래소 검색으로 바뀌는 품목 전부
        let p = eng.prices(Game::Poe1).unwrap();
        let changed: Vec<String> = p
            .defs
            .statics
            .iter()
            .filter(|s| p.is_exchangeable(&s.name) && p.ingame_rate(&s.name).is_none() && p.market_rate(&s.name).is_none())
            .filter(|s| !p.seen_on_exchange(&s.name))
            .map(|s| format!("{} [{}]", s.name, s.cat))
            .collect();
        println!("거래 없음 → 거래소 검색으로 바뀌는 품목 {}개:", changed.len());
        for c in &changed {
            println!("    {c}");
        }
    }
}

/// 메모리가 어디서 남는지 단계별로 잰다 (화면 없음, 통신은 작은 페이지 하나).
/// `CACHE_DIR=캐시 폴더 cargo test --release memory_breakdown -- --ignored --nocapture`
#[cfg(test)]
mod memory_test {
    use super::*;
    use crate::util::memory_mb;

    fn snap(label: &str) -> f64 {
        let (ws, commit) = memory_mb();
        println!("{label:<34} 작업 집합 {ws:6.1} MB · 커밋 {commit:6.1} MB");
        commit
    }

    #[test]
    #[ignore]
    fn memory_breakdown() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let base = snap("시작");
        // 1) HTTPS 한 번: TLS(SChannel)·소켓·DNS DLL이 올라오고 연결이 풀에 남는다
        let http = Http::new().unwrap();
        let r = http.get("https://poe.ninja/docs/api", 15).map(|r| r.status);
        println!("   (통신 결과 {r:?})");
        let after_net = snap("HTTPS 한 번 뒤");
        drop(http);
        let after_drop_http = snap("통신 객체 버린 뒤");
        // 2) 시세 데이터 준비 (디스크 캐시만) → 버리기
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        let mut w = Warm::new(Game::Poe1, "Covens".into());
        let p = w.refresh(None, &cache);
        let loaded = snap("시세·정의 데이터 준비 뒤");
        drop(p);
        drop(w);
        let released = snap("데이터 버린 뒤");
        println!("\n통신 때문에 남은 것: {:+.1} MB (통신 객체를 버려도 {:+.1} MB)", after_net - base, after_drop_http - base);
        println!("데이터: 올릴 때 {:+.1} MB → 버린 뒤에도 남은 것 {:+.1} MB", loaded - after_drop_http, released - after_drop_http);
        // 게임을 껐다 켜기를 되풀이해도 늘지 않는지 (새는 게 아닌지)
        for n in 1..=5 {
            let mut w = Warm::new(Game::Poe1, "Covens".into());
            let p = w.refresh(None, &cache);
            drop(p);
            drop(w);
            snap(&format!("올렸다 버리기 {n}번째 뒤"));
        }
    }
}

/// 실제 통신을 넣고 데이터를 올렸다 버리기를 되풀이하며 남는 메모리를 잰다.
/// `CACHE_DIR=캐시 폴더(복사본) cargo test --release memory_online -- --ignored --nocapture`
#[cfg(test)]
mod memory_online_test {
    use super::*;
    use crate::util::memory_mb;

    fn snap(label: &str) -> f64 {
        let (ws, commit) = memory_mb();
        println!("{label:<30} 작업 집합 {ws:6.1} MB · 커밋 {commit:6.1} MB");
        commit
    }

    #[test]
    #[ignore]
    fn memory_online() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        snap("시작");
        let http = Http::new().unwrap();
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        for n in 1..=3 {
            let mut w = Warm::new(Game::Poe1, "Covens".into());
            let p = w.refresh(Some(&http), &cache);
            snap(&format!("{n}번째 준비 뒤 (통신)"));
            drop(p);
            drop(w);
            snap(&format!("{n}번째 버린 뒤"));
        }
        drop(http);
        snap("통신 객체까지 버린 뒤");
        unsafe {
            use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
            HeapCompact(GetProcessHeap(), 0);
        }
        snap("힙 정리(HeapCompact) 뒤");
    }
}

/// ShellExecute(브라우저·로그 열기)가 올리는 셸 DLL이 메모리를 얼마나 잡는지 (화면에 아무것도 안 뜨게
/// 없는 파일을 오류 창 없이 열어 본다).
#[cfg(test)]
mod shell_memory_test {
    use crate::util::{memory_mb, wide};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW};

    #[test]
    #[ignore]
    fn shell_memory() {
        let before = memory_mb().1;
        let file = wide(r"C:\없는\파일_poemarket_시험.txt");
        let verb = wide("open");
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_FLAG_NO_UI;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            let ok = ShellExecuteExW(&mut info);
            println!("ShellExecuteEx 결과 {ok} (없는 파일이라 실패가 정상)");
        }
        let after = memory_mb().1;
        println!("셸 함수 한 번: 커밋 {before:.1} → {after:.1} MB ({:+.1})", after - before);
    }
}

/// ShellExecute가 실제로 무언가를 실행할 때(성공 경로) 잡는 메모리 — 숨긴 cmd를 바로 끝낸다.
#[cfg(test)]
mod shell_success_memory_test {
    use crate::util::{memory_mb, wide};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    #[test]
    #[ignore]
    fn shell_success_memory() {
        let before = memory_mb().1;
        let (verb, file, args) = (wide("open"), wide("cmd.exe"), wide("/c exit"));
        for _ in 0..3 {
            unsafe {
                let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
                info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
                info.fMask = SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC;
                info.lpVerb = verb.as_ptr();
                info.lpFile = file.as_ptr();
                info.lpParameters = args.as_ptr();
                info.nShow = SW_HIDE;
                let ok = ShellExecuteExW(&mut info);
                println!("ShellExecuteEx 결과 {ok} · 커밋 {:.1} MB", memory_mb().1);
            }
        }
        println!("셸 실행(성공 경로): 커밋 {before:.1} → {:.1} MB", memory_mb().1);
        // 같은 일을 셸 없이 (CreateProcess) — 비교용
        let b2 = memory_mb().1;
        let _ = std::process::Command::new("cmd.exe").args(["/c", "exit"]).status();
        println!("셸 없이 프로세스 실행: {:+.1} MB", memory_mb().1 - b2);
    }
}

/// 메모리를 조각별로: 정의 · 게임 데이터(이름·문구·옵션 문구 틀) · 시세 전체 · 그림.
/// `CACHE_DIR=캐시 폴더(복사본) cargo test --profile fast memory_parts -- --ignored --nocapture`
#[cfg(test)]
mod memory_parts_test {
    use super::*;
    use crate::util::memory_mb;

    fn snap(label: &str, prev: &mut f64) {
        let (ws, commit) = memory_mb();
        println!("{label:<36} 커밋 {commit:6.1} MB ({:+6.1}) · 작업 집합 {ws:6.1} MB", commit - *prev);
        *prev = commit;
    }

    #[test]
    #[ignore]
    fn memory_parts() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        if let Some(t) = std::env::var("NOW").ok().and_then(|v| v.parse::<f64>().ok()) {
            crate::net::NOW_SHIFT.store((t - now()) as i64, std::sync::atomic::Ordering::Relaxed);
        }
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        let mut m = memory_mb().1;
        snap("시작", &mut m);
        for game in [Game::Poe1, Game::Poe2] {
            let league = if game == Game::Poe1 { "Covens" } else { "Forbidden Rites" };
            println!("--- {}", game.label());
            let defs = crate::defs::Defs::load(None, &cache, game, Some(league));
            snap("검색 정의 (스탯 사전·영어 사전 포함)", &mut m);
            let data = match crate::client::lookup(&cache, game, None) {
                crate::client::Lookup::Fresh(d, _) => Some(d),
                crate::client::Lookup::Stale { cached, .. } => cached,
                crate::client::Lookup::Missing => None,
            };
            snap("게임 데이터 캐시 (이름·문구·옵션 틀 원문)", &mut m);
            if let Some(d) = data {
                let (n, s) = (d.names.len(), d.stats.len());
                let sd = crate::statdesc::StatDesc::new(d.stats);
                snap(&format!("옵션 문구 틀 색인 ({s}문장)"), &mut m);
                drop(sd);
                println!("   (이름 {n}개)");
            }
            drop(defs);
            snap("정의·게임 데이터 버린 뒤", &mut m);
            let mut w = Warm::new(game, league.into());
            let p = w.refresh(None, &cache);
            snap("시세 전체 준비 (정의+게임 데이터+집계+ninja)", &mut m);
            if let Some(p) = &p {
                println!("   (집계 창 {}시간)", p.window.len());
            }
            drop(p);
            drop(w);
            snap("시세 버린 뒤", &mut m);
            release_game(game);
            snap("옵션 문구 틀·그림까지 내린 뒤", &mut m);
            assert!(crate::statdesc::get(game).is_none(), "내린 게임의 문구 틀은 없다");
            // 다시 켜면 디스크 캐시에서 되살린다
            let mut w = Warm::new(game, league.into());
            let p = w.refresh(None, &cache);
            assert!(p.is_some() && crate::statdesc::get(game).is_some(), "다시 켜면 문구 틀이 돌아온다");
            drop(p);
            drop(w);
            release_game(game);
        }
    }
}

/// 검색 정의 안에서 무엇이 메모리를 쓰는지 (문자열 바이트 + 표 칸 어림)
/// `CACHE_DIR=… cargo test --profile fast defs_size -- --ignored --nocapture`
#[cfg(test)]
mod defs_size_test {
    use super::*;
    use std::collections::HashMap as M;

    fn map_bytes(m: &M<String, String>) -> usize {
        // 문자열 두 개(머리 24바이트씩 + 내용) + 해시 표 칸(키·값 48 + 제어 1)·여유(÷0.875)
        m.iter().map(|(k, v)| k.capacity() + v.capacity()).sum::<usize>() + m.capacity() * 49
    }

    #[test]
    #[ignore]
    fn defs_size() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cache = Cache::new(std::path::PathBuf::from(&dir));
        for (game, league) in [(Game::Poe1, "Covens"), (Game::Poe2, "Forbidden Rites")] {
            let d = crate::defs::Defs::load(None, &cache, game, Some(league)).unwrap();
            println!("--- {}", game.label());
            let mut total = 0;
            for (label, tabs) in [("한국 사전", &d.stats), ("영어 사전", &d.en_stats)] {
                let mut rows: Vec<(String, usize, usize)> = tabs
                    .iter()
                    .map(|(sec, t)| {
                        let b = map_bytes(&t.raw) + map_bytes(&t.norm) + map_bytes(&t.local) + map_bytes(&t.nocount) + map_bytes(&t.text_of)
                            + t.dup.iter().map(|s| s.capacity() + 25).sum::<usize>();
                        (sec.clone(), t.raw.len(), b)
                    })
                    .collect();
                rows.sort_by(|a, b| b.2.cmp(&a.2));
                let sum: usize = rows.iter().map(|r| r.2).sum();
                total += sum;
                println!("{label}: {:.1} MB", sum as f64 / 1048576.0);
                for (sec, n, b) in rows.iter().take(8) {
                    println!("   {sec:<12} 문구 {n:>5} · {:.2} MB", *b as f64 / 1048576.0);
                }
            }
            let items: usize = d.items.iter().map(|c| c.entries.iter().map(|e| e.type_.capacity() + e.text.as_ref().map_or(0, |s| s.capacity()) + e.name.as_ref().map_or(0, |s| s.capacity()) + 120).sum::<usize>()).sum();
            let statics: usize = d.statics.iter().map(|s| s.name.capacity() + s.id.capacity() + s.cat.capacity() + s.art.as_ref().map_or(0, |a| a.capacity()) + 100).sum();
            println!("품목 목록 {:.2} MB · 화폐 목록 {:.2} MB · 사전 합계 {:.1} MB", items as f64 / 1048576.0, statics as f64 / 1048576.0, total as f64 / 1048576.0);
        }
    }
}


/// 디스크에서 읽을 때 vs 메모리에 들고 있을 때: 시세 데이터 올리기·조회, 시세 창 띄우기(배치+그리기).
/// 그림은 ICON_SRC(실행 폴더의 icons)를 시험 실행 파일 옆으로 복사해 쓴다.
/// `CACHE_DIR=… ICON_SRC=…/dist/PoeMarket/icons NOW=… cargo test --release disk_vs_memory -- --ignored --nocapture`
#[cfg(test)]
mod disk_vs_memory_test {
    use super::*;
    use std::time::Instant;

    fn ms(t: Instant) -> f64 {
        t.elapsed().as_secs_f64() * 1000.0
    }

    fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
        let _ = std::fs::create_dir_all(to);
        for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                copy_dir(&p, &to.join(e.file_name()));
            } else if !to.join(e.file_name()).exists() {
                let _ = std::fs::copy(&p, to.join(e.file_name()));
            }
        }
    }

    #[test]
    #[ignore]
    fn disk_vs_memory() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        if let Some(t) = std::env::var("NOW").ok().and_then(|v| v.parse::<f64>().ok()) {
            crate::net::NOW_SHIFT.store((t - now()) as i64, std::sync::atomic::Ordering::Relaxed);
        }
        if let Ok(src) = std::env::var("ICON_SRC") {
            copy_dir(std::path::Path::new(&src), &crate::util::app_dir().join("icons"));
        }
        let game = Game::Poe1;
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        eng.leagues.lock().unwrap().insert(game, "Covens".into());
        let item = crate::item::parse("아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n엑잘티드 오브\n--------\n중첩 개수: 40/40", game).unwrap();

        println!("== 시세 데이터");
        let t = Instant::now();
        let p = eng.prepare_now(game).expect("시세");
        let disk_load = ms(t);
        println!("디스크에서 올리기 (정의·게임 데이터·옵션 문구 틀·집계·ninja): {disk_load:8.1} ms");
        crate::icons::setup(game, &p.defs, None);
        let t = Instant::now();
        for _ in 0..200 {
            let _ = eng.answer(&item);
        }
        println!("메모리에 있을 때 시세 조회 한 번:                          {:8.3} ms", ms(t) / 200.0);

        println!("== 시세 창 (엑잘 40개: 제목 그림 + 가격 띠 그림 2 + 묶음 값 그림)");
        assert!(crate::overlay::Overlay::create(1.0));
        let show = || -> f64 {
            let Answer::Price { title, status, criteria, view, .. } = eng.answer(&item) else { panic!("시세 아님") };
            let t = Instant::now();
            crate::overlay::with(|o| {
                o.show_price((300, 300), game, &title, "Covens", status, &criteria, &view);
                o.hide();
            });
            ms(t)
        };
        let paint = || crate::overlay::with(|o| o.bench_paint(30)).unwrap();
        let cold = show();
        let cold_paint = paint();
        let warm: f64 = (0..20).map(|_| show()).sum::<f64>() / 20.0;
        let warm_paint = paint();
        println!("그림을 디스크에서 처음 읽을 때 — 띄우기 {cold:6.2} ms · 그리기 {cold_paint:6.2} ms");
        println!("그림을 메모리에 들고 있을 때  — 띄우기 {warm:6.2} ms · 그리기 {warm_paint:6.2} ms");

        println!("== 게임을 껐다 켠 경우 (내린 뒤 다시 올리기)");
        eng.prices.lock().unwrap().clear();
        eng.defs.lock().unwrap().clear();
        drop(p);
        release_game(game);
        let t = Instant::now();
        let p = eng.prepare_now(game).expect("시세");
        println!("다시 올리기: {:8.1} ms", ms(t));
        crate::icons::setup(game, &p.defs, None);
        let again = show();
        println!("다시 올린 뒤 첫 시세 창 띄우기 (그림 다시 읽음): {again:6.2} ms");
    }
}

/// 같은 조건 검색 재사용: 실제 거래소에 한 번 검색하고, 곧바로 같은 조건으로 다시 → 통신 없이 지난 결과.
/// `CACHE_DIR=… cargo test --profile fast search_reuse -- --ignored --nocapture` (거래소 요청 2번)
#[cfg(test)]
mod search_reuse_test {
    use super::*;

    #[test]
    #[ignore]
    fn search_reuse() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), true);
        let game = Game::Poe1;
        let defs = Arc::new(crate::defs::Defs::load(None, &eng.cache, game, Some("Covens")).expect("정의"));
        let league = eng.league_list(game).and_then(|l| l.into_iter().map(|(id, _)| id).find(|id| !id.contains("Standard") && !id.starts_with("HC"))).expect("리그");
        eng.defs.lock().unwrap().insert(game, (defs, league.clone()));
        let item = crate::item::parse(
            "아이템 종류: 투구\n아이템 희귀도: 고유\n깊은 심연\n에조미어 기병 투구\n--------\n아이템 레벨: 84\n--------\n{ 고유 속성 부여 }\n모든 능력치 +23(20-25)\n{ 고유 속성 부여 }\n받는 물리 피해 45(40-50)% 증가",
            game,
        )
        .unwrap();
        let selected: BTreeSet<String> = ["mod:1".to_string()].into_iter().collect();
        let t = std::time::Instant::now();
        let a = eng.trade_search(&item, &selected).expect("첫 검색");
        let first = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let b = eng.trade_search(&item, &selected).expect("다시 검색");
        let again = t.elapsed().as_secs_f64() * 1000.0;
        println!("{league}: 첫 검색 {first:.0} ms (매물 {}개) → 같은 조건 다시 {again:.2} ms", a.total);
        println!("다시 한 결과의 안내: {}", b.note);
        assert_eq!(a.total, b.total);
        assert!(b.note.contains("통신 없이"));
        // 조건이 다르면 재사용하지 않는다 (열쇠만 비교 — 통신은 하지 않는다)
        let other: BTreeSet<String> = ["mod:0".to_string()].into_iter().collect();
        let sc = eng.search_cfg();
        let k1 = search_key(&eng.defs.lock().unwrap()[&game].0, &item, &league, &selected, &sc);
        let k2 = search_key(&eng.defs.lock().unwrap()[&game].0, &item, &league, &other, &sc);
        assert!(k1.is_some() && k1 != k2);
    }
}

/// 붙여 넣은 아이템 글 그대로 시세 답을 본다 (ITEM_TEXT 파일). 묶음 값 확인용.
/// `CACHE_DIR=… ITEM_TEXT=… NOW=… cargo test --profile fast answer_from_text -- --ignored --nocapture`
#[cfg(test)]
mod answer_from_text_test {
    use super::*;

    #[test]
    #[ignore]
    fn answer_from_text() {
        let (Ok(dir), Ok(path)) = (std::env::var("CACHE_DIR"), std::env::var("ITEM_TEXT")) else { return };
        if let Some(t) = std::env::var("NOW").ok().and_then(|v| v.parse::<f64>().ok()) {
            crate::net::NOW_SHIFT.store((t - now()) as i64, std::sync::atomic::Ordering::Relaxed);
        }
        let text = std::fs::read_to_string(path).unwrap();
        let cfg = Config::load();
        let eng = Engine::new(&cfg, std::path::PathBuf::from(&dir), false);
        for (game, league) in [(Game::Poe1, "Covens"), (Game::Poe2, "Forbidden Rites")] {
            eng.leagues.lock().unwrap().insert(game, league.into());
            let it = crate::item::parse(&text, game).unwrap();
            println!("--- {} : 이름 {:?} · 희귀도 {:?} · 묶음 {:?}", game.label(), it.name, it.rarity, it.stack);
            if eng.prepare_now(game).is_none() {
                println!("   시세 준비 실패");
                continue;
            }
            match eng.answer(&it) {
                Answer::Price { lines, view, .. } => {
                    println!("   {lines:?}");
                    println!("   띠 {:?}", view.rows.iter().map(|(a, b)| format!("{}× {} = {}× {}", a.amount, a.name, b.amount, b.name)).collect::<Vec<_>>());
                    println!("   오른쪽 위 묶음 값: {:?}", view.stack.map(|(n, m)| format!("{n} → {}× {}", m.amount, m.cur)));
                }
                other => println!("   시세 아님: {other:?}"),
            }
        }
    }
}

/// 게임을 끄면 메모리를 돌려주고, 다시 켜면 똑같이 동작하는가 (실제 앱처럼 작업 스레드로 켰다 끈다).
/// - 끌 때마다: 커밋 메모리가 IDLE_MAX_MB 아래 (처음 켰을 때 3.5 MB · 고치기 전 6–45 MB, 2026-12-15)
/// - 켤 때마다: 화폐 시세 답과 장비 검색 조건이 처음과 같다
/// `CACHE_DIR=… [ONLINE=1] [GAME_DIR=…] [NOW=…] cargo test --profile fast idle_memory -- --ignored --nocapture`
/// (ONLINE이면 화폐 교환소 집계·poe.ninja만 받는다 — 거래소 검색은 하지 않는다. CACHE_DIR은 사본을 쓸 것)
#[cfg(test)]
mod idle_memory_test {
    use super::*;

    const IDLE_MAX_MB: f64 = 10.0;

    /// (커밋 MB, 힙에서 실제로 쓰는 MB)
    fn usage() -> (f64, f64) {
        (crate::util::memory_mb().1, crate::util::heap_in_use_mb().0)
    }

    #[test]
    #[ignore]
    fn idle_memory() {
        let Ok(dir) = std::env::var("CACHE_DIR") else { return };
        if let Some(t) = std::env::var("NOW").ok().and_then(|v| v.parse::<f64>().ok()) {
            crate::net::NOW_SHIFT.store((t - now()) as i64, std::sync::atomic::Ordering::Relaxed);
        }
        let game = Game::Poe2;
        let cfg = Config::load();
        // SEARCH면 거래소 검색도 한다 — 통신 대신 재생 응답 (매물 10개)
        let search = std::env::var("SEARCH").is_ok();
        let eng = if search {
            let replay: crate::net::Replay = std::sync::Arc::new(|method: &str, url: &str, _body: Option<&serde_json::Value>| {
                let json = |v: serde_json::Value| Some((200u16, v.to_string().into_bytes()));
                if method == "POST" && url.contains("/search/") {
                    let ids: Vec<String> = (0..10).map(|i| format!("m{i}")).collect();
                    return json(serde_json::json!({"id": "memtest", "result": ids, "total": 10}));
                }
                if method == "GET" && url.contains("/fetch/") {
                    let n = url.split("/fetch/").nth(1)?.split('?').next()?.split(',').count();
                    let row = serde_json::json!({
                        "listing": {"price": {"amount": 3.0, "currency": "exalted"}, "indexed": "2026-12-14T00:00:00Z"},
                        "item": {"typeLine": "자수정 반지", "name": "재앙 고리", "rarity": "Rare", "frameType": 2, "ilvl": 80,
                                 "explicitMods": ["생명력 최대치 +60", "화염 저항 +35%"], "implicitMods": ["카오스 저항 +9%"]},
                    });
                    return json(serde_json::json!({"result": vec![row; n]}));
                }
                None
            });
            Engine::with_http(&cfg, std::path::PathBuf::from(&dir), Some(crate::net::Http::replay(replay)))
        } else {
            Engine::new(&cfg, std::path::PathBuf::from(&dir), std::env::var("ONLINE").is_ok())
        };
        eng.leagues.lock().unwrap().insert(game, "Conquerors of Wraeclast".into());
        if let Ok(gd) = std::env::var("GAME_DIR") {
            eng.set_game_dir(game, std::path::PathBuf::from(gd));
        }
        let currency = |name: &str| {
            crate::item::parse(&format!("아이템 종류: 중첩 가능 화폐\n아이템 희귀도: 화폐\n{name}\n--------\n중첩 개수: 1/20"), game).unwrap()
        };
        let coins = [currency("카오스 오브"), currency("신성한 오브"), currency("기회의 오브")];
        let ring = crate::item::parse(
            "아이템 종류: 반지\n아이템 희귀도: 희귀\n재앙 고리\n자수정 반지\n--------\n아이템 레벨: 80\n--------\n{ 접두어 속성 부여 \"번쩍이는\" (등급: 3) }\n생명력 최대치 +60(55-69)\n{ 접미어 속성 부여 \"- 불꽃\" (등급: 4) }\n화염 저항 +35(31-35)%",
            game,
        )
        .unwrap();
        // 켠 상태에서 본 것: 화폐 시세 답 (글로) + 장비 검색 조건
        let snapshot = || -> Vec<String> {
            let mut out: Vec<String> = coins.iter().map(|c| format!("{:?}", eng.answer(c))).collect();
            let (defs, _, _) = eng.search_defs(game).expect("검색 정의");
            let sel = crate::search::default_selection(&defs, &ring).into_iter().chain(["mod:0".into(), "mod:1".into()]).collect();
            let (q, info) = crate::search::build_query(&defs, &ring, &sel, "securable", crate::search::Variant::Auto);
            out.push(format!("{q} {:?}", info.criteria));
            out
        };
        let (c0, _) = usage();
        println!("시작: 커밋 {c0:.1} MB");
        eng.start();
        let mut first: Option<Vec<String>> = None;
        for round in 0..3 {
            eng.set_game(Some(game));
            let t = std::time::Instant::now();
            while eng.prices(game).is_none_or(|p| !p.complete) {
                assert!(t.elapsed().as_secs() < 120, "시세 준비가 2분 넘게 걸림");
                std::thread::sleep(Duration::from_millis(50));
            }
            let ready = t.elapsed().as_secs_f64();
            let (c, b) = usage();
            let snap = snapshot();
            for line in &snap {
                assert!(!line.starts_with("Notice") && !line.starts_with("Preparing"), "시세 답이 없음: {line}");
            }
            match &first {
                None => first = Some(snap),
                Some(f) => {
                    for (a, b) in f.iter().zip(&snap) {
                        assert_eq!(a, b, "다시 켠 뒤 답이 달라짐 ({round}번째)");
                    }
                }
            }
            if search {
                let (defs, _, _) = eng.search_defs(game).expect("검색 정의");
                let sel: BTreeSet<String> = crate::search::default_selection(&defs, &ring).into_iter().chain(["mod:0".into(), "mod:1".into()]).collect();
                let r = eng.trade_search(&ring, &sel).expect("검색");
                assert_eq!(r.listings.len(), 10);
                let (c, b) = usage();
                println!("{round}: 검색 — 매물 {}개, 커밋 {c:.1} MB (힙 사용 {b:.1} MB)", r.listings.len());
            }
            println!("{round}: 켬 — 준비 {ready:.1}초, 커밋 {c:.1} MB (힙 사용 {b:.1} MB), 답 {}개 처음과 같음", first.as_ref().unwrap().len());
            eng.set_game(None);
            let t = std::time::Instant::now();
            while eng.prices(game).is_some() || eng.defs.lock().unwrap().contains_key(&game) {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(300)); // 작업 스레드가 정리를 마칠 때까지
            let (c, b) = usage();
            let ws = crate::util::memory_mb().0;
            let own = crate::util::private_ws_mb().expect("전용 작업 집합");
            println!(
                "{round}: 끔 — 커밋 {c:.1} MB (힙 사용 {b:.1} MB), 메모리(작업 관리자) {own:.1} MB · 작업 집합 {ws:.1} MB, 내리기까지 {:.0} ms",
                t.elapsed().as_secs_f64() * 1000.0
            );
            assert!(c < IDLE_MAX_MB, "끈 뒤 커밋 {c:.1} MB ≥ {IDLE_MAX_MB} MB");
        }
        // 반환 함수 자체에 드는 시간 (쉬는 중에 한 번 더)
        let t = std::time::Instant::now();
        crate::util::give_back_heap();
        println!("메모리 반환 한 번: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
    }

    /// 시세를 받는 도중에 게임을 끄면: 받던 것이 끝난 뒤 내려놓는가, 얼마나 걸리는가
    /// `QUIT_CACHE_DIR=빈 폴더 cargo test --profile fast quit_while_refreshing -- --ignored --nocapture` (온라인 — 집계·poe.ninja만)
    #[test]
    #[ignore]
    fn quit_while_refreshing() {
        let Ok(dir) = std::env::var("QUIT_CACHE_DIR") else { return };
        crate::util::log_init(); // 작업 스레드가 무엇을 했는지: 시험 실행 파일 옆 poemarket.log
        let game = Game::Poe2;
        let eng = Engine::new(&Config::load(), std::path::PathBuf::from(&dir), true);
        eng.leagues.lock().unwrap().insert(game, "Conquerors of Wraeclast".into());
        eng.start();
        let t0 = std::time::Instant::now();
        eng.set_game(Some(game));
        std::thread::sleep(Duration::from_millis(500));
        let (c, b) = usage();
        println!("0.5초: 받는 중 — 커밋 {c:.1} MB (힙 사용 {b:.1} MB), 시세 {}", eng.prices(game).is_some());
        eng.set_game(None);
        // 끈 뒤 흐름: 시세·정의를 들고 있는지와 커밋을 2초마다 (작업 스레드는 받던 것을 끝낸 뒤 내려놓는다)
        let t = std::time::Instant::now();
        let mut held_until = 0.0;
        let secs: u64 = std::env::var("QUIT_WATCH_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
        while t.elapsed().as_secs() < secs {
            let holds = eng.prices(game).is_some() || eng.defs.lock().unwrap().contains_key(&game);
            if holds {
                held_until = t.elapsed().as_secs_f64();
            }
            let (c, b) = usage();
            println!("끈 뒤 {:4.1}초: 시세·정의 {} — 커밋 {c:5.1} MB (힙 사용 {b:5.1} MB)", t.elapsed().as_secs_f64(), if holds { "들고 있음" } else { "없음" });
            std::thread::sleep(Duration::from_secs(2));
        }
        let (c, b) = usage();
        println!(
            "마지막 (켠 지 {:.0}초): 커밋 {c:.1} MB (힙 사용 {b:.1} MB), 끈 뒤 시세·정의를 마지막으로 들고 있던 때 {held_until:.1}초 — 로그 {}",
            t0.elapsed().as_secs_f64(),
            crate::util::log_path().display()
        );
        assert!(c < IDLE_MAX_MB);
    }

}

/// 고유 poe.ninja 시세 (온라인 — poe.ninja·GGG 국제 서버만, 카카오에는 요청하지 않는다. 정의가 낡았으면 멈춘다).
/// `NINJA_CACHE_DIR=<캐시 사본> GAME=poe2|poe1 LEAGUE=… ITEMS=a.txt;b.txt cargo test --profile fast ninja_unique_live -- --ignored --nocapture`
#[cfg(test)]
mod ninja_live {
    use super::*;

    #[test]
    #[ignore]
    fn ninja_unique_live() {
        let Ok(dir) = std::env::var("NINJA_CACHE_DIR") else { return };
        let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
        let league = std::env::var("LEAGUE").unwrap_or_else(|_| "Conquerors of Wraeclast".into());
        let cache = Cache::new(std::path::PathBuf::from(dir));
        let http = Http::new().unwrap();
        // 영어 목록은 없을 때만 받는다 — 새것만 받으면 한글 목록과 시점이 달라 이름 다리가 끊긴다
        if Defs::load(None, &cache, game, None).is_none_or(|d| d.unique_en.is_empty()) {
            crate::defs::get_en(Some(&http), &cache, game, "items", None).expect("영어 아이템 목록");
        }
        assert!(!crate::defs::needs_refresh(&cache, game, Some(&league)), "정의가 낡아 카카오에 요청하게 된다 — 멈춤");
        let t0 = std::time::Instant::now();
        let p = Warm::new(game, league).refresh(Some(&http), &cache).expect("시세");
        println!("받기 {:.1}초, 고유 다리 {}개, poe.ninja 고유 줄 {}개", t0.elapsed().as_secs_f64(), p.defs.unique_en.len(), p.ninja_unique_count());
        // GGPK=<Content.ggpk> ICONS_DIR=<사본 폴더>: 모든 베이스의 고유 그림을 꺼내 보고 빠진 것을 적는다
        if let (Ok(g), Ok(_)) = (std::env::var("GGPK"), std::env::var("ICONS_DIR")) {
            crate::icons::set_ggpk(game, std::path::Path::new(&g));
            let mut bases: Vec<&String> = p.defs.unique_en.keys().map(|k| &k.1).collect();
            bases.sort();
            bases.dedup();
            let (mut n, mut none) = (0, Vec::new());
            for b in bases {
                let names = p.defs.uniques_of(b);
                let icons = crate::icons::uniques(game, b, &unique_art_hints(&p.defs, Some(&p), b, &names));
                n += names.len();
                none.extend(names.iter().zip(icons).filter(|x| x.1.is_none()).map(|x| format!("{} ({b})", x.0)));
            }
            println!("고유 {n}개 중 그림 없음 {}개: {none:?}", none.len());
        }
        for f in std::env::var("ITEMS").unwrap_or_default().split(';').filter(|f| !f.is_empty()) {
            let text = std::fs::read_to_string(f).unwrap();
            let it = crate::item::parse(&text, game).unwrap();
            let en = p.defs.unique_en.get(&(it.name.clone(), it.base_type.clone()));
            println!("{} / {} → {en:?} → {:?}", it.name, it.base_type, ninja_unique(&p, &it).map(|m| format!("{}× {}", m.amount, m.cur)));
        }
    }
}
