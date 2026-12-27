//! POE 한국 서버 시세검색.
//!
//! 1단계: 상주 뼈대. 트레이 아이콘, 중복 실행 방지, 게임 켜짐·꺼짐 감지,
//! 게임 중에만 켜는 마우스 입력 감시(Raw Input), 로그.
//! 2단계: 보조 버튼 → 커서 아래 아이템 복사 → 파싱.
//! 3a단계: 게임이 켜지면 시세를 준비하고, 화폐류는 인게임 교환소·poe.ninja 시세를 낸다.
//! 3b단계: 장비는 거래소를 검색하고 인게임 시세로 다시 정렬한다.
//! 4단계(지금): 오버레이 화면 — 시세 창, 검색 옵션 창, 매물 목록, 설정 창, 글자 크기.
//!
//! 구조: 숨은 창 하나 + 메시지 루프 하나(메인 스레드)가 모든 이벤트를 받는다.
//!   트레이 클릭 · 셸 훅(게임 켜짐) · 게임 종료 알림 · 마우스 조합 · 안전망 타이머
//! 이벤트가 없으면 메인 스레드는 GetMessage 안에서 잠들어 있다 — 주기적으로 깨어나는 것은
//! 10초 안전망 타이머 하나뿐이다. 작업 스레드는 결과를 PostMessage로 보내 메인 스레드를 깨운다
//! (대기열을 주기적으로 들여다볼 필요가 없다).
#![windows_subsystem = "windows"]

mod cache;
mod client;
mod clip;
mod config;
mod defs;
mod dwtext;
mod engine;
mod exchange;
mod icons;
mod item;
mod labels;
mod optdirs;
mod pseudo;
mod mouse;
mod net;
mod overlay;
mod search;
mod statdesc;
mod tray;
mod update;
mod util;
mod watcher;

use std::cell::RefCell;
use std::collections::HashSet;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, PostMessageW, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, MessageBoxW, PostQuitMessage, RegisterClassW, RegisterShellHookWindow,
    RegisterWindowMessageW, SetTimer, TranslateMessage, MB_ICONERROR, MB_ICONINFORMATION, MB_SETFOREGROUND,
    MB_TOPMOST, MSG, MSGFLT_ALLOW, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

use crate::config::Config;
use crate::net::NetError;
use crate::util::{app_dir, log_path, memory_mb, wide, window_title};
use crate::watcher::Game;

pub const WM_APP_TRAY: u32 = WM_APP + 1; // 트레이 아이콘 클릭
pub const WM_APP_GAME_EXIT: u32 = WM_APP + 2; // wparam = pid, lparam = Game::code
pub const WM_APP_SEARCH: u32 = WM_APP + 3; // 보조 버튼 단독
pub const WM_APP_FONT: u32 = WM_APP + 4; // 보조 버튼 + 휠 (wparam 1 = 위)
pub const WM_APP_LEAGUE: u32 = WM_APP + 5; // 보조 버튼 + 휠 클릭
pub const WM_APP_ITEM: u32 = WM_APP + 6; // 작업 스레드가 일을 마쳤다 (ITEMS에 결과)
pub const WM_APP_UI: u32 = WM_APP + 7; // 오버레이에서 버튼을 눌렀다 (overlay::take_actions)
pub const WM_APP_UPDATED: u32 = WM_APP + 8; // 새 버전을 설치했다 → 새 exe를 띄우고 종료 (update.rs)
pub const WM_APP_UPDATE_OFF: u32 = WM_APP + 9; // 켤 때 묻는 업데이트에 '아니요' → 켤 때 확인을 끈다 (update.rs)

static MAIN: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());

/// 메인 창 (오버레이가 버튼 처리를 맡길 곳)
pub fn main_window() -> Option<HWND> {
    let h = MAIN.load(Ordering::Relaxed);
    (!h.is_null()).then_some(h)
}

// 숨은 창 이름과 중복 실행 방지 뮤텍스 이름
const CLASS_NAME: &str = "PoeMarketTray";
const MUTEX_NAME: &str = "PoeMarket.SingleInstance";
const TIMER_SAFETY: usize = 1;
const SAFETY_MS: u32 = 10_000;

struct MsgIds {
    shell: u32,
    taskbar_created: u32,
}
static IDS: OnceLock<MsgIds> = OnceLock::new();

/// 작업 스레드 → 메인 스레드. 결과를 넣고 WM_APP_ITEM으로 깨운다.
enum Lookup {
    /// 커서 아래 아이템 (읽은 자리의 커서 위치와 함께)
    Item(Box<item::ParsedItem>, engine::Answer, (i32, i32)),
    /// 복사는 됐는데 아이템 글이 아니다
    NotItem,
    /// 빈 공간이거나 게임이 앞에 없다
    Nothing,
    /// 옵션 창 [검색]의 결과 (seq가 지금 것과 다르면 버린다 — 더 새로운 조회가 시작됐다)
    Searched(u64, Result<search::SearchResult, String>),
    /// 고른 옵션 중 거래소 옵션과 대조하지 못한 것 — 검색·열기를 하지 않았다
    Unmatched(u64, Vec<String>),
    /// 옵션 창 [브라우저에서 열기]에 쓸 주소가 나왔다 → 메인 스레드에서 창을 닫고 연다
    OpenQueryUrl(u64, String),
    /// 설정 창 (게임을 알면 그 게임의 리그 목록·지금 리그도)
    Settings(Option<Game>, (i32, i32), Option<Vec<(String, String)>>, String),
    /// 시세 창 [◀ 이전 시간]/[다음 시간 ▶]의 결과 — 떠 있는 시세 창 자리에서 바꾼다 (seq가 지금 것이어야)
    PriceHour(u64, Box<item::ParsedItem>, engine::Answer),
}
static ITEMS: OnceLock<Mutex<Sender<Lookup>>> = OnceLock::new();
static ENGINE: OnceLock<Arc<engine::Engine>> = OnceLock::new();
/// 조회가 진행 중인가 — 연타해도 복사를 겹쳐 보내지 않는다
static BUSY: AtomicBool = AtomicBool::new(false);
/// 조회 순번 — 결과가 도착했을 때 아직 최신인지 판단한다 (응답 순서는 보장되지 않는다)
static SEQ: AtomicU64 = AtomicU64::new(0);

struct State {
    cfg: Config,
    game: Option<Game>,
    watched: HashSet<u32>, // 종료를 기다리는 중인 게임 프로세스
    mouse_ok: bool,        // 시작할 때 마우스 입력 감시가 켜졌는가 (안 켜지면 다시 시도하지 않는다)
    items: Receiver<Lookup>,
    started: Instant,
    /// 옵션 창에 떠 있는 아이템 ([검색]을 누르면 이걸로 찾는다)
    current: Option<Box<item::ParsedItem>>,
    /// 설정 창의 리그 줄이 어느 게임 것인가 ([적용] 때 쓴다)
    settings_game: Option<Game>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// 상태를 잠깐 빌려 쓴다. 안에서 메시지를 돌리는 함수(메뉴·메시지 상자)를 부르면 안 된다 —
/// 그 사이 wndproc이 다시 불려 이중으로 빌리게 된다.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn message_box(text: &str, flags: u32) {
    let (t, c) = (wide(text), wide("POE 시세검색"));
    unsafe { MessageBoxW(null_mut(), t.as_ptr(), c.as_ptr(), flags | MB_TOPMOST | MB_SETFOREGROUND) };
}

fn single_instance() -> bool {
    // 시험 전용: 사용자가 켜 둔 것과 별개로 하나 더 띄워 화면을 시험할 때 (평소엔 없는 변수)
    if std::env::var_os("POEMARKET_TEST_SECOND_INSTANCE").is_some() {
        return true;
    }
    let name = wide(MUTEX_NAME);
    // 핸들은 일부러 닫지 않는다 — 프로세스가 끝나면 Windows가 풀어 준다
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if !handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        message_box(
            "이미 실행 중입니다.\n작업 표시줄 오른쪽 알림 영역의 아이콘을 확인해 주세요.",
            MB_ICONINFORMATION,
        );
        return false;
    }
    true
}

// ---------------- 게임 켜짐·꺼짐 ----------------

fn report(main: HWND, game_hwnd: HWND, game: Game) {
    let pid = watcher::pid_of(game_hwnd);
    with(|s| {
        // 처음 보는 게임 프로세스 → 설치 폴더 (시세 준비보다 먼저 알려야 첫 준비부터 쓴다)
        if pid != 0 && !s.watched.contains(&pid) {
            if let (Some(e), Some(dir)) = (ENGINE.get(), client::game_dir_of_pid(pid)) {
                let shown = dir.display().to_string();
                if e.set_game_dir(game, dir) {
                    log!("게임 폴더: {shown}");
                }
            }
        }
        if s.game != Some(game) {
            log!("게임 감지: {} — 시세를 준비합니다", game.label());
            s.game = Some(game);
            if let Some(e) = ENGINE.get() {
                e.set_game(Some(game));
            }
        }
        if pid != 0 && !s.watched.contains(&pid) && watcher::watch_exit(pid, game, main) {
            s.watched.insert(pid);
        }
        if s.mouse_ok && !mouse::start(main) {
            log!("마우스 입력 감시를 다시 켜지 못했습니다");
        }
    });
}

fn on_game_exit(main: HWND, pid: u32, game: Game) {
    let quit = with(|s| {
        s.watched.remove(&pid);
        if s.game != Some(game) {
            return false; // 둘 다 켜 둔 경우 안 쓰던 쪽이 꺼진 것
        }
        if s.cfg.bool("exit_with_game") {
            log!("게임이 종료되어 함께 종료합니다");
            return true;
        }
        log!("게임 종료: {} — 쉬는 상태로 (마우스 입력 감시 끔, 시세 데이터 내림)", game.label());
        s.game = None;
        if let Some(e) = ENGINE.get() {
            e.set_game(None);
        }
        mouse::stop();
        false
    })
    .unwrap_or(false);
    if quit {
        unsafe { DestroyWindow(main) };
        return;
    }
    check(main); // 다른 게임이 남아 있으면 그쪽으로
}

fn check(main: HWND) {
    if let Some((h, g)) = watcher::look() {
        report(main, h, g);
    }
}

fn on_shell(main: HWND, wparam: WPARAM, lparam: LPARAM) {
    // 창 생김(1) / 앞으로 나옴(4, 전체 화면은 0x8004) / 제목 바뀜(6) / 창 바뀜(13)
    let code = wparam & 0x7FFF;
    if matches!(code, 1 | 4 | 6 | 13) && lparam != 0 {
        let hwnd = lparam as HWND;
        if let Some(g) = watcher::game_of_title(&window_title(hwnd)) {
            report(main, hwnd, g);
        }
    }
}

// ---------------- 아이템 조회 ----------------

fn send(r: Lookup, target: isize) {
    if let Some(tx) = ITEMS.get() {
        let _ = tx.lock().unwrap().send(r);
    }
    unsafe { PostMessageW(target as HWND, WM_APP_ITEM, 0, 0) };
}

fn cursor() -> (i32, i32) {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    (pt.x, pt.y)
}

/// 보조 버튼을 눌렀다 → 작업 스레드에서 복사·파싱 (메인 스레드는 창·알림 처리를 해야 하니 막지 않는다)
fn start_lookup(main: HWND) {
    let Some(game) = with(|s| s.game).flatten() else { return };
    if overlay::with(|o| o.modal).unwrap_or(false) {
        return; // 설정 창이 떠 있는 동안은 조회하지 않는다
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return; // 이미 조회 중
    }
    let target = main as isize;
    let pos = cursor();
    overlay::remember_game_cursor(); // 지금 커서는 게임 위 — 결과 창 위에서도 같은 커서로
    let spawned = std::thread::Builder::new().name("lookup".into()).spawn(move || {
        let started = Instant::now();
        let result = match clip::item_under_cursor() {
            None => Lookup::Nothing,
            Some(text) => match item::parse(&text, game) {
                Ok(it) => {
                    let answer = ENGINE.get().map(|e| e.answer(&it)).unwrap_or(engine::Answer::Preparing);
                    Lookup::Item(Box::new(it), answer, pos)
                }
                Err(_) => Lookup::NotItem,
            },
        };
        log!("  (조회 {} ms)", started.elapsed().as_millis());
        BUSY.store(false, Ordering::Release);
        send(result, target);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::Release);
    }
}

/// 옵션 창 [검색] → 작업 스레드에서 거래소 검색
fn start_search(main: HWND, selected: std::collections::BTreeSet<String>) {
    let Some(it) = with(|s| s.current.clone()).flatten() else { return };
    let seq = SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let target = main as isize;
    let _ = std::thread::Builder::new().name("search".into()).spawn(move || {
        let r = match ENGINE.get() {
            Some(e) => e.trade_search(&it, &selected),
            None => Err(NetError::Other("준비되지 않았습니다".into())),
        };
        let msg = match r {
            Err(NetError::Unmatched(v)) => Lookup::Unmatched(seq, v),
            r => Lookup::Searched(seq, r.map_err(|e| e.to_string())),
        };
        send(msg, target);
    });
}

/// 옵션 창 [브라우저에서 열기] (용병 그룹 둘 이상) → 검색하지 않고 쿼리째 거래소 페이지로
fn start_open_query(main: HWND, selected: std::collections::BTreeSet<String>) {
    let Some(it) = with(|s| s.current.clone()).flatten() else { return };
    let seq = SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let target = main as isize;
    let _ = std::thread::Builder::new().name("open-query".into()).spawn(move || {
        let msg = match ENGINE.get().map(|e| e.trade_url(&it, &selected)) {
            Some(Ok(url)) => Lookup::OpenQueryUrl(seq, url),
            Some(Err(NetError::Unmatched(v))) => Lookup::Unmatched(seq, v),
            Some(Err(e)) => Lookup::Searched(seq, Err(e.to_string())),
            None => return,
        };
        send(msg, target);
    });
}

/// 시세 창 [◀ 이전 시간]/[다음 시간 ▶] → 작업 스레드에서 그 시간 시세 (시세를 받는 중이면 잠깐 기다릴 수 있다)
fn start_price_hour(main: HWND, back: usize) {
    let Some(it) = with(|s| s.current.clone()).flatten() else { return };
    let seq = SEQ.load(Ordering::Acquire);
    let target = main as isize;
    let _ = std::thread::Builder::new().name("price-hour".into()).spawn(move || {
        let Some(e) = ENGINE.get() else { return };
        let answer = e.answer_at(&it, back);
        send(Lookup::PriceHour(seq, it, answer), target);
    });
}

/// 보조 버튼 + 휠 클릭 → 설정 창 (리그 목록은 작업 스레드에서 받는다)
fn start_settings(main: HWND) {
    let Some(game) = watcher::foreground_game().map(|(_, g)| g) else { return };
    let target = main as isize;
    let pos = cursor();
    overlay::remember_game_cursor(); // 시세·옵션 창처럼 창 위에서도 게임 커서로 (없으면 기본 화살표)
    let _ = std::thread::Builder::new().name("settings".into()).spawn(move || {
        let Some(e) = ENGINE.get() else { return };
        let list = e.league_list(game);
        let current = e.current_league(game).unwrap_or_default();
        send(Lookup::Settings(Some(game), pos, list, current), target);
    });
}

/// 설정 창에 보여 줄 지금 값. game이 없으면 리그 줄을 빼고, 목록을 못 받았으면 안내만
pub(crate) fn settings_view(cfg: &Config, game: Option<Game>, list: Option<Vec<(String, String)>>, league: String) -> overlay::SettingsView {
    let sc = engine::search_config(cfg);
    let button = cfg.str("mouse_button");
    let league_note = match (game, &list) {
        (None, _) => None,
        (Some(_), Some(l)) if !l.is_empty() => None,
        (Some(_), _) => Some("리그 목록을 받지 못했습니다 — 잠시 후 다시 열어 주세요".into()),
    };
    overlay::SettingsView {
        game_label: game.map(|g| g.label().to_string()).unwrap_or_default(),
        leagues: if game.is_some() { list.unwrap_or_default() } else { Vec::new() },
        league,
        league_note,
        mouse_button: if button.eq_ignore_ascii_case("mouse5") { "mouse5".into() } else { "mouse4".into() },
        search_on_press: cfg.bool("search_on_press"),
        main_currency: sc.main_currency,
        button_label: mouse::button_label(&button).trim_start_matches("마우스 ").to_string(),
        search_status: sc.status,
        result_count: sc.result_count,
        rank: sc.rank,
        browser_site: if sc.global_site { "global".into() } else { "kakao".into() },
        exit_with_game: cfg.bool("exit_with_game"),
        startup_notification: cfg.bool("startup_notification"),
        update_check: cfg.bool("update_check"),
        copy_key_gap_ms: cfg.f64("copy_key_gap_ms").clamp(0.0, clip::KEY_GAP_MAX as f64) as i32,
        font_scale: match cfg.f64("font_scale") {
            s if s > 0.0 => s,
            _ => 1.0,
        },
    }
}

/// 설정 창 [적용] — 바뀐 것만 config.json에 쓰고 바로 반영한다
fn apply_settings(keys: &std::collections::BTreeSet<String>) {
    let radio = |name: &str| {
        let head = format!("set:{name}=");
        keys.iter().find_map(|k| k.strip_prefix(head.as_str()).map(str::to_string))
    };
    let check = |name: &str| keys.contains(&format!("set:{name}"));
    let mut changed: Vec<String> = Vec::new();
    with(|s| {
        let mut put = |key: &str, v: serde_json::Value, shown: String| {
            let same = match &v {
                serde_json::Value::Bool(b) => s.cfg.bool(key) == *b,
                serde_json::Value::Number(n) => n.as_f64() == Some(s.cfg.f64(key)),
                serde_json::Value::String(t) => s.cfg.str(key) == *t,
                _ => false,
            };
            if !same {
                s.cfg.set(key, v);
                changed.push(shown);
            }
        };
        for name in ["mouse_button", "search_status", "browser_site"] {
            if let Some(v) = radio(name) {
                put(name, serde_json::json!(v), format!("{name} = {v}"));
            }
        }
        if let Some(n) = radio("result_count").and_then(|v| v.parse::<u64>().ok()) {
            put("result_count", serde_json::json!(n), format!("result_count = {n}"));
        }
        if let Some(n) = radio("copy_key_gap_ms").and_then(|v| v.parse::<u64>().ok()) {
            put("copy_key_gap_ms", serde_json::json!(n), format!("copy_key_gap_ms = {n}"));
        }
        for name in ["search_on_press", "price_main_currency", "rank_by_ingame_rate", "exit_with_game", "startup_notification", "update_check"] {
            let on = check(name);
            put(name, serde_json::json!(on), format!("{name} = {on}"));
        }
        mouse::set_button(&s.cfg.str("mouse_button"));
        mouse::set_on_press(s.cfg.bool("search_on_press"));
        clip::set_nudge(s.cfg.bool("controller_copy"));
        clip::set_key_gap(s.cfg.f64("copy_key_gap_ms"));
        if let Some(e) = ENGINE.get() {
            e.set_search_cfg(&s.cfg);
        }
    });
    if !changed.is_empty() {
        log!("설정 변경: {}", changed.join(", "));
    }
    // 리그 (설정 창을 연 게임의 것)
    let league = keys.iter().find_map(|k| k.strip_prefix("league:")).unwrap_or("");
    let Some(game) = with(|s| s.settings_game).flatten() else { return };
    let now = ENGINE.get().and_then(|e| e.current_league(game)).unwrap_or_default();
    if league.is_empty() || league == now {
        return;
    }
    log!("리그 변경: {league} — 시세를 다시 받는 중");
    if let Some(e) = ENGINE.get() {
        e.set_league(game, league);
    }
    let key = if game == Game::Poe1 { "league_poe1" } else { "league_poe2" };
    with(|s| s.cfg.set(key, serde_json::json!(league)));
}

/// 검색 결과 → 결과 창 (실패면 오류를 옵션 창 자리에)
fn show_searched(r: Result<search::SearchResult, String>) {
    match r {
        Ok(r) => {
            log!("  검색: {} · 매물 {}개", r.label, r.total);
            overlay::with(|o| o.show_results(&r));
        }
        Err(e) => {
            log!("  검색 실패: {e}");
            overlay::with(|o| o.show_error(&e, None));
        }
    }
}

fn show_answer(it: Box<item::ParsedItem>, answer: engine::Answer, pos: (i32, i32)) {
    let league = ENGINE.get().and_then(|e| e.current_league(it.game)).unwrap_or_default();
    let label = it.search_label().to_string();
    let color = overlay::title_color(&it.rarity); // 고유 아이템은 이름을 고유 색으로
    overlay::with(|o| o.set_title_color(color));
    match answer {
        engine::Answer::Price { title, status, criteria, view, .. } => {
            let game = it.game;
            overlay::with(|o| o.show_price(pos, game, &title, &league, status, &criteria, &view));
            with(|s| s.current = Some(it)); // [◀ 이전 시간]이 이 아이템으로 다시 찾는다
        }
        engine::Answer::Notice { title, message } => {
            overlay::with(|o| o.show_notice(pos, &title, &league, &message));
        }
        engine::Answer::Uniques { base, picks } => {
            log!("  미확인 고유: {base} — 고유 {}개 (그림 {}개)", picks.len(), picks.iter().filter(|p| p.icon.is_some()).count());
            overlay::with(|o| o.show_uniques(pos, it.game, &base, picks));
            with(|s| s.current = Some(it)); // 그림을 누르면 이 아이템으로 찾는다
        }
        engine::Answer::Receiving { have, total } => {
            let msg = format!("시세 받는 중 ({have}/{total}시간) — 잠시 후 다시 눌러 주세요");
            overlay::with(|o| o.show_loading(pos, &label, &msg));
        }
        engine::Answer::Preparing => {
            overlay::with(|o| o.show_loading(pos, &label, "시세 데이터 준비 중 — 잠시 후 다시 눌러 주세요"));
        }
        engine::Answer::TradeSearch => {
            let Some((defs, ..)) = ENGINE.get().and_then(|e| e.search_defs(it.game)) else {
                overlay::with(|o| o.show_loading(pos, &label, "검색 정의 데이터 준비 중 — 잠시 후 다시 눌러 주세요"));
                return;
            };
            let d = &*defs;
            let scope = search::scope_options(d, &it);
            let mut opts = search::available_options(&it);
            if !scope.is_empty() {
                opts.retain(|o| o.0 != "base"); // 범위 줄에 '베이스'가 들어간다
            }
            opts.extend(search::quality_options(&it)); // 20퀄 넘는 장비: 퀄리티 N%+ (아이템 레벨 옆)
            opts.extend(search::defence_options(&it)); // 방어구: 방어도·회피·에너지 보호막 (20퀄 기준)
            opts.extend(search::map_reward_options(d, &it)); // 경로석: 보상 합계 (무리 규모·경로석 출현 확률 …)
            let title = search::options_title(d, &it);
            // 무기 DPS 보기: 고른 피해 유형은 게임마다 기억 (보기 전용이라 고유 무기도 같이 — 검색 조건과는 따로다)
            let dps = search::dps_view(&it).map(|v| {
                let key = defs::game_key(it.game);
                let saved = with(|s| s.cfg.f64(&format!("dps_types_{key}"))).unwrap_or(0.0) as u8 & search::DMG_ALL;
                (v, if saved == 0 { search::DMG_ALL } else { saved }, Some(key.to_string()))
            });
            let radio = search::dps_options(&it);
            let mods = search::mod_options(d, &it);
            let conds = search::mod_conditions(d, &it);
            let unknown: Vec<&str> = mods.iter().filter(|m| m.3 == "unknown").map(|m| m.1.as_str()).collect();
            if !unknown.is_empty() {
                log!("  분류 못 한 옵션 줄 (검색 안 함): {unknown:?}");
            }
            let merc = search::merc_group_keys(&it);
            let blocked = search::unsearchable_keys(d, &it, &mods);
            if !blocked.is_empty() {
                log!("  거래소 검색 불가 옵션 (고를 수 없게): {}개", blocked.len());
            }
            // 고유: poe.ninja 시세 (시세가 준비됐을 때만 — 검색 전에도 보이게, 2026-12-21 사용자 요청)
            let ninja = ENGINE.get().and_then(|e| e.prices(it.game)).and_then(|p| engine::ninja_unique(&p, &it)).map(|m| (it.game, m));
            overlay::with(|o| o.show_options(pos, &title, dps, &scope, &opts, &radio, &mods, &merc, &conds, &blocked, ninja));
            with(|s| s.current = Some(it));
        }
    }
}

fn on_items() {
    let got: Vec<Lookup> = with(|s| s.items.try_iter().collect()).unwrap_or_default();
    for r in got {
        match r {
            Lookup::Item(it, answer, pos) => {
                log!("아이템: {}", item::summary(&it));
                if overlay::with(|o| o.modal).unwrap_or(false) {
                    continue; // 누를 때 조회 → 곧바로 휠 클릭으로 설정 창을 열었다: 설정 창을 덮지 않는다
                }
                SEQ.fetch_add(1, Ordering::AcqRel); // 새 조회 — 진행 중이던 검색 결과는 버린다
                show_answer(it, answer, pos);
            }
            Lookup::NotItem => log!("아이템 글이 아닙니다"),
            Lookup::Nothing => {}
            Lookup::Searched(seq, r) => {
                if seq != SEQ.load(Ordering::Acquire) {
                    continue; // 더 새로운 조회가 시작됐다
                }
                show_searched(r);
            }
            Lookup::Unmatched(seq, v) => {
                if seq != SEQ.load(Ordering::Acquire) {
                    continue;
                }
                log!("  검색 안 함 — 거래소 옵션과 대조하지 못함: {}", v.join(" / "));
                let pos = cursor();
                overlay::with(|o| o.show_unmatched(&v, pos));
            }
            Lookup::OpenQueryUrl(seq, url) => {
                if seq != SEQ.load(Ordering::Acquire) {
                    continue;
                }
                // 기존 [브라우저에서 열기]와 같은 순서·같은 스레드: 창을 닫고 메인 스레드에서 연다.
                // 작업 스레드에서 열면 '앞으로 나와도 된다' 허락(AllowSetForegroundWindow)이 안 통해 브라우저가 뒤에 깔린다.
                overlay::with(|o| o.hide());
                log!("브라우저로 열기 (쿼리째, {}자): {url}", url.len());
                tray::open_str(&url);
            }
            Lookup::PriceHour(seq, it, answer) => {
                if seq != SEQ.load(Ordering::Acquire) {
                    continue; // 그사이 다른 아이템을 조회했다
                }
                if let engine::Answer::Price { title, status, criteria, view, .. } = answer {
                    log!("  시세 시간 이동: {}번째 이전 거래 시간", view.nav.map_or(0, |n| n.0));
                    let league = ENGINE.get().and_then(|e| e.current_league(it.game)).unwrap_or_default();
                    overlay::with(|o| o.reshow_price(it.game, &title, &league, status, &criteria, &view));
                }
            }
            Lookup::Settings(game, pos, list, current) => {
                let view = with(|s| {
                    s.settings_game = game;
                    settings_view(&s.cfg, game, list, current)
                });
                if let Some(view) = view {
                    overlay::with(|o| o.show_settings(pos, &view));
                }
            }
        }
    }
}

/// 오버레이에서 누른 버튼
fn on_ui(main: HWND) {
    let actions = overlay::with(|o| o.take_actions()).unwrap_or_default();
    for a in actions {
        match a {
            overlay::Action::Search(sel) => start_search(main, sel),
            overlay::Action::SearchUnique(name) => {
                let Some(it) = with(|s| s.current.clone()).flatten() else { continue };
                let Some((defs, ..)) = ENGINE.get().and_then(|e| e.search_defs(it.game)) else { continue };
                log!("미확인 고유 검색: {name}");
                let (it, on) = search::unidentified_pick(&defs, &it, &name);
                with(|s| s.current = Some(Box::new(it)));
                start_search(main, on);
            }
            overlay::Action::PriceHour(back) => start_price_hour(main, back),
            overlay::Action::OpenQuery(sel) => start_open_query(main, sel),
            overlay::Action::RememberDir(key, d) => {
                optdirs::set_user(&key, d);
                log!("옵션 방향 기억: {key} → {}", d.code());
            }
            overlay::Action::RememberDps(key, pick) => {
                with(|s| s.cfg.set(&format!("dps_types_{key}"), serde_json::json!(pick)));
                log!("DPS 보기 피해 유형 기억: {key} → {}", search::dps_pick_label(pick).iter().map(|p| p.0).collect::<String>());
            }
            overlay::Action::RememberBase(key, now) => {
                optdirs::set_base(&key, now);
                log!("옵션 기준값 기억: {key} → {}", if now { "현재 수치" } else { "같은 계층" });
            }
            overlay::Action::OpenUrl(url) => {
                log!("브라우저로 열기: {url}");
                tray::open_str(&url);
            }
            overlay::Action::ApplySettings(keys) => apply_settings(&keys),
        }
    }
}

/// 보조 버튼 + 휠 → 글자 크기. 떠 있는 창은 그 자리에서 다시 그리고 배율은 설정에 남긴다.
fn on_font(up: bool) {
    let step = if up { overlay::SCALE_STEP } else { -overlay::SCALE_STEP };
    if let Some(scale) = overlay::with(|o| o.bump_font(step)) {
        with(|s| s.cfg.set("font_scale", serde_json::json!(scale)));
    }
}

// ---------------- 트레이 ----------------

fn status_line() -> String {
    with(|s| {
        let game = s.game.map(|g| g.label()).unwrap_or("게임 없음 (쉬는 중)");
        let hook = if mouse::is_on() { "마우스 입력 감시 켜짐" } else { "마우스 입력 감시 꺼짐" };
        format!("{} · {game} · {hook}", tray::TIP)
    })
    .unwrap_or_default()
}

fn show_status() {
    let (ws, commit) = memory_mb();
    let mins = with(|s| s.started.elapsed().as_secs() / 60).unwrap_or(0);
    // 작업 관리자 '메모리' 칸 = 전용 작업 집합. 작업 집합 전체는 다른 프로그램과 같이 쓰는 DLL까지 세어 크다
    let own = crate::util::private_ws_mb().map(|m| format!("메모리(작업 관리자와 같은 값): {m:.1} MB\n")).unwrap_or_default();
    let text = format!(
        "{}\n\n{own}작업 집합(공용 DLL 포함): {ws:.1} MB\n커밋(확보해 둔 양): {commit:.1} MB\n가동 시간: {mins}분",
        status_line()
    );
    message_box(&text, MB_ICONINFORMATION);
}

fn on_tray(main: HWND, lparam: LPARAM) {
    match (lparam as u32) & 0xFFFF {
        WM_LBUTTONDBLCLK => tray::open(&log_path()),
        WM_RBUTTONUP | WM_LBUTTONUP => {
            let status = status_line(); // 메뉴를 띄우기 전에 빌림을 끝낸다
            match tray::menu(main, &status) {
                tray::ID_STATUS => show_status(),
                tray::ID_LOG => tray::open(&log_path()),
                tray::ID_CONFIG => tray::open(&app_dir().join("config.json")),
                tray::ID_FOLDER => tray::open(app_dir()),
                tray::ID_UPDATE => update::check(main, true),
                tray::ID_LICENSE => tray::open_licenses(),
                tray::ID_QUIT => {
                    log!("알림 영역 메뉴에서 종료합니다");
                    unsafe { DestroyWindow(main) };
                }
                _ => {}
            }
        }
        _ => {}
    }
}

// ---------------- 창 프로시저 ----------------

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ids = IDS.get();
    match msg {
        WM_APP_TRAY => on_tray(hwnd, lparam),
        WM_APP_GAME_EXIT => {
            if let Some(g) = Game::from_code(lparam) {
                on_game_exit(hwnd, wparam as u32, g);
            }
        }
        WM_APP_SEARCH => start_lookup(hwnd),
        WM_APP_ITEM => on_items(),
        WM_APP_UI => on_ui(hwnd),
        WM_APP_FONT => on_font(wparam == 1),
        WM_APP_LEAGUE => start_settings(hwnd),
        WM_TIMER if wparam == TIMER_SAFETY => check(hwnd),
        WM_APP_UPDATED => {
            mouse::stop();
            log!("업데이트 마침 → 새 버전을 띄웁니다");
            if update::restart() {
                log!("새 버전으로 다시 시작합니다");
                DestroyWindow(hwnd);
            } else {
                check(hwnd); // 계속 쓴다 → 게임이 켜져 있으면 다시 켠다
            }
        }
        WM_APP_UPDATE_OFF => {
            with(|s| s.cfg.set("update_check", serde_json::json!(false)));
            log!("켤 때 업데이트 확인을 껐습니다 (config.json update_check = false)");
        }
        WM_CLOSE => {
            // 다른 프로그램이 보내는 종료 요청도 이 길로 온다
            log!("종료 요청을 받아 종료합니다");
            DestroyWindow(hwnd);
        }
        WM_DESTROY => {
            mouse::stop();
            tray::remove(hwnd);
            log!("알림 아이콘을 뺐습니다");
            PostQuitMessage(0);
        }
        m if ids.is_some_and(|i| m == i.shell) => on_shell(hwnd, wparam, lparam),
        m if ids.is_some_and(|i| m == i.taskbar_created) => {
            tray::add(hwnd); // 탐색기가 다시 켜지면 아이콘을 다시 단다
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

fn create_main_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = wide(CLASS_NAME);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // 보이지 않는 일반 창. 메시지 전용 창은 셸 훅·TaskbarCreated 방송을 못 받는다.
        let title = wide("PoeMarket");
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    }
}

fn main() {
    // 업데이트로 띄워졌으면 옛 프로세스가 끝나길 기다린다 (중복 실행 방지보다 먼저, 로그도 그 뒤에 연다 —
    // 옛 프로세스가 쓰던 로그를 poemarket.prev.log로 남긴다)
    let t_start = Instant::now();
    let updated = update::after_start();
    let waited = t_start.elapsed();
    util::log_init();
    if updated {
        log!("업데이트로 시작: 옛 프로세스가 끝나길 {} ms 기다림 (옛 로그: poemarket.prev.log)", waited.as_millis());
    }
    std::panic::set_hook(Box::new(|info| {
        let text = format!("{info}");
        log!("오류: {text}");
        let _ = std::fs::write(app_dir().join("error.log"), &text);
        message_box(&format!("{text}\n\n자세한 내용: error.log"), MB_ICONERROR);
    }));
    if !single_instance() {
        return;
    }
    util::main_thread_priority(); // 창·알림 처리가 게임 때문에 밀리지 않게 (util 참고)
    let mut cfg = Config::load();
    match cfg.prepare() {
        config::Prepared::Created => log!("config.json이 없어 기본값으로 만들었습니다"),
        config::Prepared::Filled(keys) => log!("config.json에 새 설정을 기본값으로 더했습니다: {}", keys.join(", ")),
        config::Prepared::Failed => log!("config.json을 쓰지 못했습니다 (기본값으로 실행)"),
        config::Prepared::Unchanged | config::Prepared::Broken => {}
    }
    let eng = engine::Engine::new(&cfg, app_dir().clone(), true);
    eng.start();
    let _ = ENGINE.set(eng);
    let button = cfg.str("mouse_button");
    mouse::set_button(&button);
    mouse::set_on_press(cfg.bool("search_on_press"));
    clip::set_nudge(cfg.bool("controller_copy"));
    clip::set_key_gap(cfg.f64("copy_key_gap_ms"));

    let main = create_main_window();
    if main.is_null() {
        message_box("창을 만들지 못했습니다.", MB_ICONERROR);
        return;
    }
    MAIN.store(main, Ordering::Relaxed);
    let scale = cfg.f64("font_scale");
    if !overlay::Overlay::create(if scale > 0.0 { scale } else { 1.0 }) {
        log!("  (오버레이 창을 만들지 못했습니다)");
    }
    unsafe {
        let ids = MsgIds {
            shell: RegisterWindowMessageW(wide("SHELLHOOK").as_ptr()),
            taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
        };
        // 관리자 권한으로 돌 때, 일반 권한(탐색기)에서 오는 메시지가 UIPI에 막히지 않게
        for m in [ids.shell, ids.taskbar_created, WM_APP_TRAY, WM_CLOSE] {
            ChangeWindowMessageFilterEx(main, m, MSGFLT_ALLOW, null_mut());
        }
        let _ = IDS.set(ids);
    }

    let (tx, rx) = channel();
    let _ = ITEMS.set(Mutex::new(tx));
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            cfg,
            game: None,
            watched: HashSet::new(),
            mouse_ok: false,
            items: rx,
            started: Instant::now(),
            current: None,
            settings_game: None,
        })
    });

    let tray_ok = tray::add(main);
    let shell_ok = unsafe { RegisterShellHookWindow(main) } != 0;
    unsafe { SetTimer(main, TIMER_SAFETY, SAFETY_MS, None) };
    // 마우스 입력 감시는 되는지 한 번 켜 보고 바로 끈다 (실패하면 시작 알림으로 알린다). 실제로는 맨 아래 게임 확인에서 켠다
    // (업데이트 직후 '실행 중'·'업데이트했습니다' 알림, 2026-12-09)
    let mouse_ok = mouse::start(main);
    mouse::stop();
    with(|s| s.mouse_ok = mouse_ok);

    let label = mouse::button_label(&button);
    log!("POE 시세검색 v{} 실행 중", update::current());
    log!("  {label}: 커서 아래 아이템 조회");
    log!("     화폐·조각류: 시세 즉시 표시  |  그 외: 검색 옵션 선택 후 [검색]");
    log!("  {label} + 휠: 글자 크기 / + 휠 클릭: 리그 변경");
    log!("  종료: 알림 영역 아이콘 → 오른쪽 클릭 → 종료");
    if !tray_ok {
        log!("  (알림 영역 아이콘을 만들지 못했습니다)");
    }
    if !shell_ok {
        log!("  (셸 훅을 걸지 못해 10초 안전망으로만 게임을 찾습니다)");
    }
    let (ws, commit) = memory_mb();
    log!("메모리: 작업 집합 {ws:.1} MB / 커밋 {commit:.1} MB");

    if with(|s| s.cfg.bool("startup_notification")).unwrap_or(true) {
        let body = if mouse_ok {
            format!("{label}으로 커서 아래 아이템을 조회합니다")
        } else {
            "마우스 입력 감시 실패 — 로그를 확인해 주세요".to_string()
        };
        tray::notify(main, "POE 시세검색 실행 중", &body);
    }
    if updated {
        log!("v{}로 업데이트했습니다", update::current());
        tray::notify(main, "POE 시세검색 업데이트", &format!("v{}로 업데이트했습니다", update::current()));
    } else if with(|s| s.cfg.bool("update_check")).unwrap_or(true) {
        update::check(main, false); // 새 버전이 있으면 묻는다 (작업 스레드)
    } else {
        log!("업데이트 확인: 꺼 둠 (config.json update_check) — 알림 영역 메뉴로는 확인할 수 있습니다");
    }
    check(main); // 이미 게임이 켜져 있으면 여기서 마우스 입력 감시를 켠다
    log!("메시지 처리 시작 (시작부터 {} ms)", t_start.elapsed().as_millis());

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    log!("종료합니다.");
    // 여기서 main이 돌아가면 Windows가 DLL 정리(DLL_PROCESS_DETACH)를 하는데 4초 넘게 걸린다
    // (2026-12-09 측정: 종료 요청 → 여기까지 9ms, 프로세스가 끝나기까지 4.4초). 업데이트 때는 새 프로세스가
    // 이걸 기다렸다 시작해서 그만큼 늦었다. 할 일(알림 아이콘·입력 감시 해제, 로그·설정·캐시 쓰기)은 다 끝났고
    // 다른 스레드는 정리해도 어차피 강제로 끝나므로, 정리를 건너뛰고 바로 끝낸다
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
    }
}
