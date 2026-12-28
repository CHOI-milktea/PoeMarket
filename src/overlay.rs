//! 오버레이 창 — 테두리 없는 항상-위 창을 커서 옆에 띄운다.
//!
//! Win32 자식 컨트롤을 쓰지 않고 글자·체크박스·버튼을 직접 그린다. 컨트롤은 누를 때 포커스를
//! 가져가 게임이 뒤로 밀리는데(그 뒤로는 아이템을 못 읽는다), 직접 그리면 창 하나만 있고
//! 그 창은 WS_EX_NOACTIVATE라 눌러도 게임이 앞에 남는다. 그리기는 메모리 DC에 한 번에 해서
//! 깜빡이지 않는다.
//!
//! 배치·닫기 규칙: 커서 옆(16px)에 붙이고 화면 끝이면 반대쪽으로 뒤집는다.
//! 커서가 창 밖으로 나가면 닫되, 커서 자리와 창 사이의 대각선 통로는 살려 둔다. [검색]을 눌러
//! 내용이 짧아져도 방금까지 창이던 자리는 잠시 창 안으로 친다(유예 영역).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, GetDC, GetMonitorInfoW, InvalidateRect,
    MonitorFromPoint, ReleaseDC, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, DT_CALCRECT, DT_NOPREFIX, DT_RIGHT,
    DT_WORDBREAK, FW_BOLD, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorInfo, GetCursorPos, KillTimer, LoadCursorW, PostMessageW, RegisterClassW,
    SetCursor, CURSORINFO, CURSOR_SHOWING, HTCLIENT, HTTRANSPARENT, IDC_ARROW,
    SetTimer, SetWindowPos, ShowWindow, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_SETCURSOR,
    WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::util::wide;
use crate::WM_APP_UI;

// ---------------- 색 · 글꼴 ----------------

const fn rgb(hex: u32) -> COLORREF {
    // 0xRRGGBB → COLORREF(0x00BBGGRR)
    ((hex & 0xFF) << 16) | (hex & 0xFF00) | ((hex >> 16) & 0xFF)
}

pub const BG: COLORREF = rgb(0x1a1a1a);
pub const FG: COLORREF = rgb(0xd8d8d8);
pub const DIM: COLORREF = rgb(0x8a8a8a);
pub const GOLD: COLORREF = rgb(0xc8a24b);
pub const PRICE: COLORREF = rgb(0xe0c060);
pub const CRITERIA: COLORREF = rgb(0x9fb8cc);
pub const NOTE: COLORREF = rgb(0xc08a5a);
pub const ERROR: COLORREF = rgb(0xd06060);
pub const FRACTURED: COLORREF = rgb(0xa29162); // 분열 속성 (인게임 표기색)
pub const ENCHANT: COLORREF = rgb(0xb4b4ff); // 인챈트 (인게임 표기색)
pub const UNIQUE: COLORREF = rgb(0xaf6025); // 고유 아이템 이름 (인게임 표기색)
/// 피해 유형 이름 색 (인게임 표기색 — search::DMG_TYPES 차례: 물리, 화염, 냉기, 번개, 카오스)
pub const DMG_COLORS: [COLORREF; 5] = [rgb(0xc8c8c8), rgb(0x960000), rgb(0x366492), rgb(0xffd700), rgb(0xd02090)];

/// 아이템 창 제목 색: 고유는 고유 색, 나머지는 금색
pub fn title_color(rarity: &str) -> COLORREF {
    if rarity == "고유" {
        UNIQUE
    } else {
        GOLD
    }
}
const BOX: COLORREF = rgb(0x2a2a2a);
const BOX_LINE: COLORREF = rgb(0x5a5a5a);
const DIVIDER: COLORREF = rgb(0x3a3a3a);
const BTN_PLAIN: COLORREF = rgb(0x2a2a2a);
/// 매물 띠 (번갈아) 와 그 안의 가격 상자 — 띠보다 한 단계 밝게
const BAND_EVEN: COLORREF = rgb(0x121212);
const BAND_ODD: COLORREF = rgb(0x1e1e1e);
const LBOX_EVEN: COLORREF = rgb(0x262626);
const LBOX_ODD: COLORREF = rgb(0x2e2e2e);
/// 마우스를 올린 매물 띠
const BAND_HOVER: COLORREF = rgb(0x2c2a24);
/// 마법 아이템 이름 (인게임 표기색)
const MAGIC: COLORREF = rgb(0x8888ff);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Font {
    Body,
    Sm,
    Title,
    Price,
    /// 굵은 본문 (매물 가격 수)
    Strong,
}

impl Font {
    /// 기본 글자 크기(pt)와 굵기
    fn spec(self) -> (f64, bool) {
        match self {
            Font::Body => (10.0, false),
            Font::Sm => (9.0, false),
            Font::Title => (11.0, true),
            Font::Price => (12.0, true),
            Font::Strong => (10.0, true),
        }
    }
}

pub const SCALE_MIN: f64 = 0.7;
pub const SCALE_MAX: f64 = 2.0;
pub const SCALE_STEP: f64 = 0.1;
const WRAP_BASE: f64 = 340.0; // 긴 문구를 줄바꿈할 너비 (기본 크기 기준)
const GAP: i32 = 16; // 커서와 창 사이 간격
const ANCHOR_PAD: (i32, i32, i32, i32) = (20, 20, 30, 30); // 커서 자리 여유 (좌, 위, 우, 아래)
const ENTER_DEPTH: i32 = 5; // 창 안으로 이만큼 들어오면 커서 자리 여유를 없앤다
const TIMER_WATCH: usize = 1;

// ---------------- 내용 ----------------

/// 사용자가 창에서 누른 것 → 메인이 처리한다
#[derive(Debug, Clone)]
pub enum Action {
    /// 옵션 창의 [검색] — 고른 옵션 키들
    Search(BTreeSet<String>),
    /// 설정 창의 [적용] — 켜진 선택지 키들 ('league:리그', 'set:이름=값', 'set:이름')
    ApplySettings(BTreeSet<String>),
    /// [브라우저에서 열기]
    OpenUrl(String),
    /// 옵션 창의 [브라우저에서 열기] — 검색 대신 고른 옵션 그대로 거래소 페이지로 (용병 그룹 둘 이상)
    OpenQuery(BTreeSet<String>),
    /// 조건 칸의 화살표를 바꿨다 → 기억 (기억 키, 거래소 값 기준 방향)
    RememberDir(String, crate::optdirs::TradeDir),
    /// 조건 칸의 수를 눌러 기준값을 바꿨다 → 기억 (기억 키, 현재 수치인가)
    RememberBase(String, bool),
    /// 무기 DPS 보기에서 피해 유형을 바꿨다 → 기억 (게임 키, 고른 유형 비트)
    RememberDps(String, u8),
    /// 시세 창 [◀ 이전 시간]/[다음 시간 ▶] — 거래가 있던 시간대를 최근부터 센 번호
    PriceHour(usize),
    /// 미확인 고유 창에서 누른 고유 이름 → 그 고유의 미확인 매물 검색
    SearchUnique(String),
}

/// 설정 창의 리그 격자: 일반 리그 줄 위, 하드코어 줄 아래 (줄마다 2개씩, 받은 순서대로).
/// 이름은 'Hardcore X' → 'HC X'로 줄인다 (거래소 표시 이름이 id와 다르면 '이름 (id)')
fn league_rows(leagues: &[(String, String)]) -> Vec<Vec<(String, String)>> {
    let hc = |id: &str| id.starts_with("Hardcore") || id.starts_with("HC ");
    let entry = |(id, label): &(String, String)| {
        let short = |s: &str| match s.strip_prefix("Hardcore ") {
            Some(rest) => format!("HC {rest}"),
            None => s.to_string(),
        };
        let text = if label == id { short(label) } else { format!("{}  ({id})", short(label)) };
        (format!("league:{id}"), text)
    };
    let mut rows = Vec::new();
    for want_hc in [false, true] {
        let part: Vec<(String, String)> = leagues.iter().filter(|(id, _)| hc(id) == want_hc).map(entry).collect();
        rows.extend(part.chunks(2).map(<[_]>::to_vec));
    }
    rows
}

/// 설정 창에 보여 줄 지금 값 (main::settings_view가 config.json에서 채운다)
pub struct SettingsView {
    /// 리그 줄 이름 ('POE2') — 게임을 모르면 리그 줄이 없다
    pub game_label: String,
    /// (리그 id, 표시 이름). 비면 리그 줄 대신 league_note
    pub leagues: Vec<(String, String)>,
    pub league: String,
    pub league_note: Option<String>,
    pub mouse_button: String,
    /// 조회 버튼을 누르는 순간 조회 (끄면 뗄 때)
    pub search_on_press: bool,
    /// 화폐 시세 줄을 가장 많이 거래된 화폐로
    pub main_currency: bool,
    pub button_label: String,
    pub search_status: String,
    pub result_count: usize,
    pub rank: bool,
    pub browser_site: String,
    pub exit_with_game: bool,
    pub startup_notification: bool,
    pub update_check: bool,
    /// 복사 키(Ctrl·C) 사이 간격 ms (0 = 한 번에) — 복사가 가끔 씹힐 때
    pub copy_key_gap_ms: i32,
    pub font_scale: f64,
}

#[derive(Clone)]
enum Kind {
    Text { text: String, font: Font, color: COLORREF, wrap: bool },
    Check { key: String, text: String, color: COLORREF },
    /// 옵션 줄 오른쪽 끝의 조건 칸 (수 + 화살표). 체크한 줄에만 보인다.
    /// 화살표를 누르면 방향이, 수를 누르면 기준값(같은 계층 최소값 ↔ 현재 수치)이 바뀐다 (그 방향의 toggle일 때만)
    /// nums: 방향별로 보여 줄 수 (↑, ↓) — 같은 계층 최소값 기준, nums_now: 현재 수치 기준
    Cond { key: String, nums: (String, String), nums_now: (String, String), toggle: (bool, bool), arrow_w: i32 },
    /// 숫자 칸 (Line::Stepper의 오른쪽): [수 단위] 상자 + ▲·▼ 상자 (한 변 arrow_w)
    Stepper { key: String, unit: String, min: i32, max: i32, step: i32, arrow_w: i32 },
    Divider,
    /// 무기 DPS 보기의 피해 유형 이름표 ([물+번 ▾]) — 누르면 고르기 칸이 열리고 닫힌다.
    /// segs의 x는 이름표 안쪽 왼쪽 끝부터. off: 창 내용 오른쪽 끝 ~ 이름표 오른쪽 끝 (창 너비가 정해진 뒤 자리를 잡는다)
    DpsChip { segs: Vec<Placed>, off: i32 },
    /// 피해 유형 고르기 창의 한 줄: 체크 + 유형 이름(게임 색) + 오른쪽에 그 유형 DPS (비트 = search::DMG_TYPES 번호)
    DpsPick { bit: u8, text: String, color: COLORREF, num: String },
    /// wide: 창 오른쪽 끝까지 넓히고 글은 가운데. pad: 버튼 왼쪽 끝 ~ 글 시작
    Button { action: Option<Action>, text: String, wide: bool, pad: i32 },
    /// 띠 하나 (번갈아 배경 · 밝은 상자 · 조각들). 칸 rect는 띠 전체 (창 왼쪽~오른쪽 끝)
    /// plain: 배경 없이 조각만 (제목 줄 오른쪽 위 묶음 값)
    /// box_if: 밝은 상자를 이 선택지가 켜졌을 때만 그린다 (None = 늘)
    Band { even: bool, box_lr: Option<(i32, i32)>, box_h: i32, segs: Vec<Placed>, plain: bool, box_if: Option<String> },
    /// 그림 하나 (시세 창 제목 옆) — 칸 크기로 줄여 둔 것
    Icon(std::sync::Arc<crate::icons::Prepared>),
    /// 미확인 고유 창의 칸 바탕 — 마우스를 올린 칸(번호)만 밝게
    PickCell(usize),
}

/// 띠 안의 조각
#[derive(Clone)]
pub enum Seg {
    Text(String, Font, COLORREF),
    /// 그림: 그 글꼴의 줄 높이 × 배율
    Icon(std::sync::Arc<crate::icons::IconRef>, Font, f32),
    /// 빈칸 (논리 px)
    Gap(f32),
}

/// 띠 하나: [상자 안 조각들] 상자 뒤 조각들 …… 오른쪽 칸들.
/// 오른쪽 칸은 칸마다 오른쪽 정렬이고, 같은 줄 묶음(Line::Bands)의 띠끼리 칸 너비를 맞춘다.
/// 검색 결과(매물)와 시세 창(가격·정보)이 같은 띠를 쓴다.
#[derive(Clone, Default)]
pub struct Band {
    pub boxed: Vec<Seg>,
    pub after: Vec<Seg>,
    pub right: Vec<Vec<Seg>>,
    /// 마우스를 올리면 정보 창을 띄울 매물 번호 (Overlay::details)
    pub hover: Option<usize>,
}

/// 배치된 조각: x는 왼쪽 끝 (from_right면 내용 오른쪽 끝에서 조각 왼쪽까지의 거리)
#[derive(Clone)]
struct Placed {
    seg: Seg,
    x: i32,
    w: i32,
    h: i32,
    from_right: bool,
    /// 그림 조각이면 이 크기로 줄여 둔 그림 (배치할 때 한 번)
    prep: Option<std::sync::Arc<crate::icons::Prepared>>,
}

/// 그림 조각을 h 크기로 줄여 둔 것
fn prep_of(sg: &Seg, h: i32) -> Option<std::sync::Arc<crate::icons::Prepared>> {
    match sg {
        Seg::Icon(ic, ..) => crate::icons::prepared(ic, h),
        _ => None,
    }
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    rect: RECT,
}

/// 같은 줄에서 하나만 켜지는 선택지들 (radio). required면 끌 수 없다 (설정 창).
#[derive(Clone)]
struct Group {
    keys: Vec<String>,
    required: bool,
}

/// 화면 하나를 만드는 순서 — 글자 크기를 바꾸면 같은 내용을 다시 그리는 데 쓴다.
/// 옵션 창 맨 위에서 한 줄에 나란히 놓는 짧은 체크 칸
const ROW_KEYS: [&str; 3] = ["ilvl", "quality", "rarity"];

#[derive(Clone)]
pub enum Line {
    Text(String, Font, COLORREF),
    /// 무기 옵션 창 맨 윗줄: 제목 + 오른쪽에 고른 피해 유형의 DPS·타격당 피해 (보기 전용).
    /// pick: 처음 고른 유형 비트, key: 바꾸면 기억할 게임 키 (None이면 기억하지 않는다)
    DpsTitle { title: String, color: COLORREF, view: crate::search::DpsView, pick: u8, key: Option<String> },
    /// 줄바꿈 너비(340px×배율)에서 접는 글
    Wrapped(String, Font, COLORREF),
    /// 위아래 여백을 더 둔 글 (가격 줄)
    Padded(String, Font, COLORREF, i32),
    Check { key: String, text: String, on: bool, color: COLORREF },
    /// 숫자 칸 줄 (설정 창): 글 …… [수 단위][▲][▼]. 화살표로 step씩 min~max. 적용하면 'key=수'로 나간다
    Stepper { key: String, text: String, value: i32, min: i32, max: i32, step: i32, unit: String },
    /// 값 조건 칸이 붙은 옵션 줄: (보여 줄 수, 기본 방향)
    CheckCond {
        key: String,
        text: String,
        on: bool,
        color: COLORREF,
        nums: (String, String),
        dir: crate::search::Dir,
        mem: (String, f64),
        /// 현재 수치 기준의 수, 기본 기준값이 현재 수치인가, 방향(↑, ↓)마다 수를 눌러 바꿀 수 있는가
        nums_now: (String, String),
        now: bool,
        toggle: (bool, bool),
    },
    /// 가로 한 줄 선택지 (하나만). required면 끌 수 없다
    Radio { entries: Vec<(String, String, bool)>, required: bool },
    /// 가로 한 줄 체크 칸 (Radio와 같은 모양, 저마다 따로 켜고 끈다) — 옵션 창 맨 위 '아이템 레벨 · 희귀도: 마법/일반'
    CheckRow(Vec<(String, String, bool)>),
    /// 격자 선택지 (하나만, 끌 수 없음) — 줄마다 cols개, 칸을 맞춘다. 설정 창의 리그 (일반 한 줄·하드코어 한 줄)
    RadioGrid { rows: Vec<Vec<(String, String)>>, current: String },
    Divider,
    /// (글, 동작 — None이면 흐리게·눌리지 않음, 줄 끝까지 넓게)
    Buttons(Vec<(String, Option<Action>, bool)>),
    /// 띠 묶음 — 매물 목록·시세 창의 가격·정보 줄
    Bands(Vec<Band>),
    /// 이 뒤의 선택 줄(체크·범위 선택)을 결과 창처럼 띠로 깐다: 줄마다 번갈아 배경, 구분선 대신 구역 이름만.
    /// 검색 옵션 창이 쓴다 (2026-12-06 시안, 위아래 여백 5px)
    Banded,
    /// 그림 + 제목 + 작은 줄 (시세 창 머리)
    /// right: 오른쪽 위 두 줄 (작은 글, 조각들) — 묶음 값
    /// badge: 그림 왼쪽 위에 창고처럼 적는 개수
    /// below: 제목 줄·부제 줄 가운데 짧은 쪽의 오른쪽 끝 조각들 (시세 창의 묶음 값 '전체 43.2× [그림]')
    IconTitle { icon: Option<std::sync::Arc<crate::icons::IconRef>>, badge: Option<String>, title: String, color: COLORREF, sub: String, right: Option<(String, Vec<Seg>)>, below: Option<Vec<Seg>> },
    /// 오른쪽 끝에 붙는 조각들 한 줄. title이 있으면 왼쪽에 제목 (옵션 창 머리 '창백한 군주의 요구 …… poe.ninja 15.24× [그림]'),
    /// 없으면 조각만 (무기 고유: DPS 줄 밑에)
    RightSegs { title: Option<(String, COLORREF)>, segs: Vec<Seg> },
    /// 미확인 고유 창: 고유 그림 격자 (Overlay::picks). 마우스를 올리면 이름·시세가 뜬다
    UniqueGrid,
}

pub struct Overlay {
    hwnd: HWND,
    scale: f64,
    fonts: HashMap<Font, HFONT>,
    dpi: u32,
    items: Vec<Item>,
    checks: HashMap<String, bool>,
    /// 옵션 줄의 값 조건 방향 (조건 칸이 있는 줄만)
    dirs: HashMap<String, crate::search::Dir>,
    /// 조건 칸 줄의 (기억 키, 줄 부호) — 화살표를 바꾸면 기억에 적는다
    cond_mem: HashMap<String, (String, f64)>,
    /// 조건 칸 줄의 기준값: true = 현재 수치, false = 같은 계층 최소값
    bases: HashMap<String, bool>,
    /// 숫자 칸의 지금 값 (설정 창)
    nums: HashMap<String, i32>,
    groups: Vec<Group>,
    size: (i32, i32),
    /// 직전에 화면에 놓였던 크기 (유예 영역 계산용 — layout이 size를 바꾸기 전 값)
    size_prev: (i32, i32),
    /// 작은 글꼴 한 줄 높이 (체크박스 크기의 기준)
    check_line_h: i32,
    /// 무기 DPS 보기: 지금 고른 피해 유형 비트 (창을 새로 열면 Line::DpsTitle의 pick으로), 고르기 칸이 열렸나, 기억할 게임 키
    dps_pick: Option<u8>,
    dps_open: bool,
    dps_key: Option<String>,
    /// 지금 보이는 무기의 DPS (고르기 창이 유형별 수를 적는다)
    dps_view: Option<crate::search::DpsView>,
    /// 피해 유형 고르기 창 (따로 뜨는 작은 창): 창, 칸, 크기, 화면 자리 (떠 있을 때만)
    pick_hwnd: HWND,
    pick_items: Vec<Item>,
    pick_size: (i32, i32),
    pick_pos: Option<(i32, i32)>,
    /// 매물 정보 창 (결과 창의 매물 줄에 마우스를 올리면 옆에 뜬다): 창, 칸, 크기, 화면 자리 (떠 있을 때만)
    detail_hwnd: HWND,
    detail_items: Vec<Item>,
    detail_size: (i32, i32),
    detail_pos: Option<(i32, i32)>,
    /// 이 결과의 매물 정보 창 중 가장 넓은 폭 (처음 띄울 때 잰다) — 매물을 옮겨 다녀도 늘 같은 쪽에 뜨게
    detail_widest: Option<i32>,
    /// 결과 창 매물마다의 정보 (show_results가 채운다), 마우스를 올린 매물, 매물 띠 자리 (위, 아래, 매물 번호)
    details: Vec<Option<std::sync::Arc<crate::search::ListingDetail>>>,
    hover: Option<usize>,
    hover_rows: Vec<(i32, i32, usize)>,
    /// 미확인 고유 창의 고유들 (게임, 칸 차례)과 칸 자리
    picks: Option<(crate::watcher::Game, Vec<crate::engine::UniquePick>)>,
    pick_cells: Vec<RECT>,
    searching: bool,
    pos: Option<(i32, i32)>,
    anchor: (i32, i32),
    visible: bool,
    entered: bool,
    grace: Option<RECT>,
    /// 설정 창이 떠 있는 중 (조회를 막는다)
    pub modal: bool,
    content: Vec<Line>,
    /// 누른 버튼 → 메인이 가져간다
    pending: Vec<Action>,
    /// 옵션 창의 용병 옵션 키 → 그룹 번호. 서로 다른 그룹을 둘 이상 고르면 [검색]이 [브라우저에서 열기]로
    merc_groups: HashMap<String, usize>,
    /// 옵션 창의 고를 수 없는 줄 (거래소 검색 불가) — 회색 글씨·비활성 체크 상자, 눌러도 안 바뀐다
    blocked: HashSet<String>,
    /// DirectWrite 글자 (만들지 못하면 None → GDI 글자)
    dw: Option<crate::dwtext::Dw>,
    /// 지금 아이템 창의 제목 색 (고유 아이템이면 고유 색) — 불러오는 중·시세·옵션·검색 결과 창 제목
    title_color: COLORREF,
    /// 창 모서리·테두리를 Windows(DWM)가 둥글게 그린다 (Windows 11). 아니면 직접 각진 테두리
    dwm_round: bool,
}

thread_local! {
    static OVERLAY: std::cell::RefCell<Option<Overlay>> = const { std::cell::RefCell::new(None) };
}

/// 게임 위에 있을 때의 커서 (오버레이 위에서도 같은 커서를 쓰려고). null = 기본 화살표.
static GAME_CURSOR: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());

/// 지금 커서를 게임 커서로 기억한다 — 보조 버튼을 누른 순간(커서가 게임 아이템 위)에 부른다.
/// 게임이 Windows 커서를 숨기고 직접 그리면(보이지 않음) 기억하지 않는다 → 화살표.
pub fn remember_game_cursor() {
    unsafe {
        let mut ci: CURSORINFO = std::mem::zeroed();
        ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut ci) != 0 {
            let shown = ci.flags & CURSOR_SHOWING != 0 && !ci.hCursor.is_null();
            GAME_CURSOR.store(if shown { ci.hCursor } else { null_mut() }, Ordering::Relaxed);
        }
    }
}

/// 오버레이를 잠깐 빌려 쓴다 (메인 스레드에서만)
pub fn with<R>(f: impl FnOnce(&mut Overlay) -> R) -> Option<R> {
    OVERLAY.with(|o| o.borrow_mut().as_mut().map(f))
}

fn px(v: f64, dpi: u32) -> i32 {
    (v * dpi as f64 / 96.0).round() as i32
}

/// 부드러운 선 (GDI+ 안티앨리어싱, 둥근 끝·꺾임) — 체크 표시·화살표. GDI 선은 가장자리가 계단진다.
/// 처음 부를 때 GDI+를 켠다 (끄지 않는다 — 앱이 끝날 때까지 쓴다)
fn smooth_lines(dc: HDC, pts: &[(f32, f32)], color: COLORREF, width: f32) {
    use windows_sys::Win32::Graphics::GdiPlus as gp;
    gdip_start();
    unsafe {
        let mut g = null_mut();
        // GDI+는 CPU로만 그려 실패할 일이 사실상 없다 (gdiplus.dll이 없으면 앱이 아예 안 켜진다) — 대체 그리기는 두지 않는다
        if gp::GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
            return;
        }
        gp::GdipSetSmoothingMode(g, gp::SmoothingModeAntiAlias);
        gp::GdipSetPixelOffsetMode(g, gp::PixelOffsetModeHalf);
        let mut pen = null_mut();
        if gp::GdipCreatePen1(argb(color), width, gp::UnitPixel, &mut pen) == 0 && !pen.is_null() {
            gp::GdipSetPenLineJoin(pen, gp::LineJoinRound);
            gp::GdipSetPenStartCap(pen, gp::LineCapRound);
            gp::GdipSetPenEndCap(pen, gp::LineCapRound);
            let p: Vec<gp::PointF> = pts.iter().map(|&(x, y)| gp::PointF { X: x, Y: y }).collect();
            gp::GdipDrawLines(g, pen, p.as_ptr(), p.len() as i32);
            gp::GdipDeletePen(pen);
        }
        gp::GdipDeleteGraphics(g);
    }
}

/// 가격 상자 안 조각: '14.5× [그림] 카오스 오브' (그림이 아직 없으면 이름만, 이름이 비면 그림만)
fn money_segs(game: crate::watcher::Game, amount: &str, cur: &str, name: &str) -> Vec<Seg> {
    let mut v = vec![Seg::Text(format!("{amount}×"), Font::Strong, PRICE)];
    match crate::icons::get(game, cur) {
        Some(ic) => v.extend([Seg::Gap(3.0), Seg::Icon(ic, Font::Body, 1.35)]),
        None => v.push(Seg::Gap(1.0)),
    }
    if !name.is_empty() {
        v.push(Seg::Gap(3.0)); // 그림 없으면 수와 이름 사이 4
        v.push(Seg::Text(name.to_string(), Font::Body, FG));
    }
    v
}

/// 묶음 값: '43.2× [그림]' (굵은 노란 수, 그림이 없으면 화폐 id)
fn small_or_big(game: crate::watcher::Game, m: &crate::engine::Money) -> Vec<Seg> {
    let mut v = vec![Seg::Text(format!("{}×", m.amount), Font::Strong, PRICE)];
    match crate::icons::get(game, &m.cur) {
        Some(ic) => v.extend([Seg::Gap(3.0), Seg::Icon(ic, Font::Body, 1.35)]),
        None => v.push(Seg::Text(format!(" {}", m.cur), Font::Body, FG)),
    }
    v
}

/// 고유 n개를 놓을 줄당 칸 수 — 가로가 조금 긴 격자 (넷까지는 한 줄)
fn unique_cols(n: usize) -> usize {
    if n <= 4 {
        n.max(1)
    } else {
        ((n as f64 * 1.8).sqrt().ceil() as usize).max(4)
    }
}

/// 고유 poe.ninja 시세 조각: 'poe.ninja 15.24× [그림]' (결과 창·옵션 창 오른쪽 위)
fn ninja_segs(game: crate::watcher::Game, m: &crate::engine::Money) -> Vec<Seg> {
    let mut segs = vec![Seg::Text("poe.ninja".into(), Font::Sm, DIM), Seg::Gap(6.0)];
    segs.extend(small_or_big(game, m));
    segs
}

/// 작은 수량: '≈ 312× [그림]' · '2,450,000× [그림]' (그림이 없으면 짧은 이름)
fn small_money(game: crate::watcher::Game, amount: &str, cur: &str, color: COLORREF) -> Vec<Seg> {
    let mut v = vec![Seg::Text(format!("{amount}×"), Font::Sm, color)];
    match crate::icons::get(game, cur) {
        Some(ic) => v.extend([Seg::Gap(2.0), Seg::Icon(ic, Font::Sm, 1.3)]),
        None => v.push(Seg::Text(format!(" {cur}"), Font::Sm, color)),
    }
    v
}

fn gdip_start() {
    use windows_sys::Win32::Graphics::GdiPlus as gp;
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| unsafe {
        let mut token = 0usize;
        let input = gp::GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 0 };
        gp::GdiplusStartup(&mut token, &input, null_mut());
    });
}

/// COLORREF(0x00BBGGRR) → GDI+ ARGB(0xAARRGGBB)
fn argb(color: COLORREF) -> u32 {
    0xFF00_0000 | ((color & 0xFF) << 16) | (color & 0xFF00) | ((color >> 16) & 0xFF)
}

/// 둥근 모서리 상자 (GDI+ 안티앨리어싱): 채우기 + 1px 테두리(점선 가능)
fn round_rect(dc: HDC, r: RECT, radius: f32, fill: COLORREF, border: Option<(COLORREF, bool)>) {
    use windows_sys::Win32::Graphics::GdiPlus as gp;
    gdip_start();
    unsafe {
        let mut g = null_mut();
        if gp::GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
            return; // smooth_lines와 같은 이유로 대체 그리기 없음
        }
        gp::GdipSetSmoothingMode(g, gp::SmoothingModeAntiAlias);
        let path =|x: f32, y: f32, w: f32, h: f32| {
            let mut p = null_mut();
            gp::GdipCreatePath(gp::FillModeAlternate, &mut p);
            let d = (radius * 2.0).min(w).min(h).max(0.1);
            gp::GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
            gp::GdipAddPathArc(p, x + w - d, y, d, d, 270.0, 90.0);
            gp::GdipAddPathArc(p, x + w - d, y + h - d, d, d, 0.0, 90.0);
            gp::GdipAddPathArc(p, x, y + h - d, d, d, 90.0, 90.0);
            gp::GdipClosePathFigure(p);
            p
        };
        let (l, t, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        // 채우기: 픽셀 경계 기준
        gp::GdipSetPixelOffsetMode(g, gp::PixelOffsetModeHalf);
        let p = path(l, t, w, h);
        let mut brush = null_mut();
        if gp::GdipCreateSolidFill(argb(fill), &mut brush) == 0 && !brush.is_null() {
            gp::GdipFillPath(g, brush as *mut gp::GpBrush, p);
            gp::GdipDeleteBrush(brush as *mut gp::GpBrush);
        }
        gp::GdipDeletePath(p);
        if let Some((c, dashed)) = border {
            // 1px 선이 두 픽셀로 번지지 않게 픽셀 가운데에 그린다
            gp::GdipSetPixelOffsetMode(g, gp::PixelOffsetModeNone);
            let p = path(l, t, w - 1.0, h - 1.0);
            let mut pen = null_mut();
            if gp::GdipCreatePen1(argb(c), 1.0, gp::UnitPixel, &mut pen) == 0 && !pen.is_null() {
                if dashed {
                    gp::GdipSetPenDashStyle(pen, gp::DashStyleDash);
                }
                gp::GdipDrawPath(g, pen, p);
                gp::GdipDeletePen(pen);
            }
            gp::GdipDeletePath(p);
        }
        gp::GdipDeleteGraphics(g);
    }
}

/// 창 모서리를 둥글게 (Windows 11 DWM), 테두리는 지금 색 그대로. 되면 true
fn round_corners(hwnd: HWND, border: COLORREF) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    unsafe {
        let pref = DWMWCP_ROUND;
        let ok = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as _, 4) == 0;
        if ok {
            DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, &border as *const _ as _, 4);
        }
        ok
    }
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT { left: l, top: t, right: r, bottom: b }
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

/// 창과 커서 상자를 45도 빗변으로 이은 다각형.
/// 커서에서 창까지 비스듬히 움직이는 길을 열어 주되, 창 변을 따라 넓어지지는 않는다.
fn hit_shape(panel: (i32, i32, i32, i32), cursor: (i32, i32, i32, i32)) -> Vec<(f64, f64)> {
    let mx = if panel.0 + panel.2 >= cursor.0 + cursor.2 { 1 } else { -1 };
    let my = if panel.1 + panel.3 >= cursor.1 + cursor.3 { 1 } else { -1 };
    let flip = |b: (i32, i32, i32, i32)| {
        let (x0, x1) = if b.0 * mx <= b.2 * mx { (b.0 * mx, b.2 * mx) } else { (b.2 * mx, b.0 * mx) };
        let (y0, y1) = if b.1 * my <= b.3 * my { (b.1 * my, b.3 * my) } else { (b.3 * my, b.1 * my) };
        (x0, y0, x1, y1)
    };
    let (px0, py0, px1, py1) = flip(panel);
    let (cx0, cy0, cx1, cy1) = flip(cursor);
    let top = (cx1 + (py0 - cy0)).max(cx1).min(px1);
    let left = (cy1 + (px0 - cx0)).max(cy1).min(py1);
    [(cx0, cy0), (cx1, cy0), (top, py0), (px1, py0), (px1, py1), (px0, py1), (px0, left), (cx0, cy1)]
        .iter()
        .map(|&(x, y)| ((x * mx) as f64, (y * my) as f64))
        .collect()
}

/// 다각형 안인지 (오목해도 되는 일반 판정)
fn in_shape(p: (i32, i32), shape: &[(f64, f64)]) -> bool {
    let (px, py) = (p.0 as f64, p.1 as f64);
    let mut hit = false;
    for i in 0..shape.len() {
        let (ax, ay) = shape[i];
        let (bx, by) = shape[(i + shape.len() - 1) % shape.len()];
        if (ay > py) != (by > py) && px < (bx - ax) * (py - ay) / (by - ay) + ax {
            hit = !hit;
        }
    }
    hit
}

/// 매물 정보 창을 결과 창 왼쪽에 띄울까: 가장 넓은 정보 창(widest)이 오른쪽에 들어가면 오른쪽, 아니면 왼쪽.
/// 둘 다 모자라면 넓은 쪽
fn detail_left(left_room: i32, right_room: i32, widest: i32) -> bool {
    right_room < widest && (left_room >= widest || left_room > right_room)
}

fn union(a: RECT, b: RECT) -> RECT {
    rect(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
}

impl Overlay {
    // ---------------- 만들기 ----------------

    pub fn create(scale: f64) -> bool {
        unsafe {
            let hinst = GetModuleHandleW(null());
            let class = wide("PoeMarketOverlay");
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wndproc);
            wc.hInstance = hinst;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            // 작업 표시줄에 안 나오고(TOOLWINDOW), 눌러도 활성화되지 않고(NOACTIVATE), 항상 위
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                wide("PoeMarket").as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                return false;
            }
            // 피해 유형 고르기 창 — 같은 모양(항상 위, 활성화 안 함)으로 따로
            let pick_class = wide("PoeMarketDpsPick");
            let mut pc: WNDCLASSW = std::mem::zeroed();
            pc.lpfnWndProc = Some(pick_wndproc);
            pc.hInstance = hinst;
            pc.lpszClassName = pick_class.as_ptr();
            RegisterClassW(&pc);
            let pick_hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                pick_class.as_ptr(),
                wide("PoeMarket DPS").as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            round_corners(pick_hwnd, BOX_LINE);
            // 매물 정보 창 — 보기만 (누르기 없음)
            let detail_class = wide("PoeMarketListingDetail");
            let mut dc: WNDCLASSW = std::mem::zeroed();
            dc.lpfnWndProc = Some(detail_wndproc);
            dc.hInstance = hinst;
            dc.lpszClassName = detail_class.as_ptr();
            RegisterClassW(&dc);
            let detail_hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                detail_class.as_ptr(),
                wide("PoeMarket 매물").as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            round_corners(detail_hwnd, GOLD);
            let mut o = Overlay {
                hwnd,
                scale: scale.clamp(SCALE_MIN, SCALE_MAX),
                fonts: HashMap::new(),
                dpi: GetDpiForWindow(hwnd).max(96),
                items: Vec::new(),
                checks: HashMap::new(),
                dirs: HashMap::new(),
                cond_mem: HashMap::new(),
                bases: HashMap::new(),
                nums: HashMap::new(),
                dps_pick: None,
                dps_open: false,
                dps_key: None,
                dps_view: None,
                pick_hwnd,
                pick_items: Vec::new(),
                pick_size: (0, 0),
                pick_pos: None,
                detail_hwnd,
                detail_items: Vec::new(),
                detail_size: (0, 0),
                detail_pos: None,
                detail_widest: None,
                details: Vec::new(),
                hover: None,
                hover_rows: Vec::new(),
                picks: None,
                pick_cells: Vec::new(),
                searching: false,
                groups: Vec::new(),
                size: (0, 0),
                size_prev: (0, 0),
                check_line_h: 0,
                pos: None,
                anchor: (0, 0),
                visible: false,
                entered: false,
                grace: None,
                modal: false,
                content: Vec::new(),
                pending: Vec::new(),
                merc_groups: HashMap::new(),
                blocked: HashSet::new(),
                dw: crate::dwtext::Dw::new(),
                title_color: GOLD,
                dwm_round: round_corners(hwnd, GOLD),
            };
            o.build_fonts();
            OVERLAY.with(|s| *s.borrow_mut() = Some(o));
            true
        }
    }

    fn build_fonts(&mut self) {
        for (_, f) in self.fonts.drain() {
            unsafe { DeleteObject(f as _) };
        }
        let face = wide("맑은 고딕");
        for font in [Font::Body, Font::Sm, Font::Title, Font::Price, Font::Strong] {
            let (pt, bold) = font.spec();
            let size = (pt * self.scale).round().max(6.0);
            let height = -((size * self.dpi as f64 / 72.0).round() as i32);
            // 회색조 부드럽게 처리 — ClearType은 어두운 배경의 밝은 글자에 파랑·주황 테두리가 붙어 지저분해 보였다
            // (2026-12-01 사용자 지적, 같은 화면에서 색 번짐 픽셀 4429 → 1469, 남은 건 원래 색 있는 글자)
            let h = unsafe {
                CreateFontW(height, 0, 0, 0, if bold { FW_BOLD as i32 } else { 400 }, 0, 0, 0, 1, 0, 0,
                            ANTIALIASED_QUALITY as u32, 0, face.as_ptr())
            };
            self.fonts.insert(font, h);
        }
    }

    /// 여백·간격 배율: 글자를 키울 때만 따라 키운다 (2.0배에서 여백이 글자에 비해 반쯤으로 좁아 보였다).
    /// 줄일 때는 1.0배 여백 그대로 — 작은 글자가 빽빽해지지 않게 (2026-12-07 사용자 선택)
    fn margin(&self) -> f64 {
        self.scale.max(1.0)
    }

    fn wrap_px(&self) -> i32 {
        px(WRAP_BASE * self.scale, self.dpi)
    }

    // ---------------- 배치 (내용 → 칸) ----------------

    /// 글꼴 → (DirectWrite 글자 크기 px, 굵게). GDI 글꼴(build_fonts)과 같은 크기
    fn font_px(&self, font: Font) -> (f32, bool) {
        let (pt, bold) = font.spec();
        let size = (pt * self.scale).round().max(6.0);
        ((size * self.dpi as f64 / 72.0) as f32, bold)
    }

    fn measure(&self, dc: HDC, text: &str, font: Font, wrap: Option<i32>) -> (i32, i32) {
        if let Some(dw) = &self.dw {
            let (size, bold) = self.font_px(font);
            if let Some(m) = dw.measure(text, size, bold, wrap) {
                return m;
            }
        }
        let w = wide(text);
        let mut r = rect(0, 0, wrap.unwrap_or(10000), 0);
        let mut flags = DT_CALCRECT | DT_NOPREFIX;
        if wrap.is_some() {
            flags |= DT_WORDBREAK;
        }
        unsafe {
            SelectObject(dc, self.fonts[&font] as _);
            DrawTextW(dc, w.as_ptr(), -1, &mut r, flags);
        }
        (r.right - r.left, r.bottom - r.top)
    }

    /// 내용을 칸으로 펼친다 → 창 크기. 체크 상태는 지금 것을 이어 쓴다 (글자 크기를 바꿔도 유지).
    fn layout(&mut self) {
        let dpi = self.dpi;
        let m = self.margin();
        let p = |v: f64| px(v * m, dpi);
        let (pad_x, pad_y) = (p(10.0), p(8.0));
        let dc = unsafe { GetDC(self.hwnd) };
        let mut items: Vec<Item> = Vec::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut y = pad_y + 1;
        let mut max_r = 0;
        let content = self.content.clone();
        // 체크박스 크기는 한 줄 높이로 고정한다 — 글 높이로 재면 두 줄짜리 옵션의 상자가 두 배가 된다
        self.check_line_h = self.measure(dc, "가", Font::Sm, None).1;
        let one = self.check_line_h;
        let box_size = |_h: i32| (one as f64 * 0.75).round() as i32;
        let mut bands = false; // Line::Banded를 만난 뒤부터
        let mut hover_rows = Vec::new();
        let mut pick_cells = Vec::new();
        let band_pad = p(5.0);
        let mut band_i = 0usize;
        // 띠 시작: (칸 목록에서 띠를 끼울 자리, 띠 위 끝)
        let band_start = |on: bool, items: &Vec<Item>, y: &mut i32| -> Option<(usize, i32)> {
            if !on {
                return None;
            }
            let top = *y;
            *y += band_pad;
            Some((items.len(), top))
        };
        let box_gap = p(6.0);
        // bx: (줄 칸, 선택지 키) — 옵션 줄이면 체크박스와 글을 감싸는 밝은 상자. 켜진 줄에만 그린다 (2026-12-06 B안)
        let band_end = |items: &mut Vec<Item>, y: &mut i32, start: Option<(usize, i32)>, i: &mut usize, bx: Option<(RECT, &String)>| {
            let Some((at, top)) = start else { return };
            *y += band_pad;
            let (box_lr, box_h, box_if) = match bx {
                Some((r, k)) => (Some((r.left - box_gap, r.right + box_gap)), r.bottom - r.top + box_gap / 2, Some(k.clone())),
                None => (None, 0, None),
            };
            items.insert(at, Item { kind: Kind::Band { even: *i % 2 == 0, box_lr, box_h, segs: Vec::new(), plain: false, box_if }, rect: rect(1, top, 1, *y) });
            *i += 1;
        };
        for line in &content {
            match line {
                Line::Banded => bands = true,
                Line::DpsTitle { title, color, view, pick, key } => {
                    use crate::search::comma1;
                    let pick = *self.dps_pick.get_or_insert(*pick);
                    self.dps_key = key.clone();
                    let (tw, th) = self.measure(dc, title, Font::Title, None);
                    let tr = rect(pad_x + 1, y, pad_x + 1 + tw, y + th);
                    items.push(Item { kind: Kind::Text { text: title.clone(), font: Font::Title, color: *color, wrap: false }, rect: tr });
                    // 오른쪽: [고른 유형 ▾]  DPS 450 · 타격당 300 — 이름은 흐리게, 수는 기본색.
                    // 유형을 고를 때마다 이름표·숫자 폭이 바뀌면 이름표(와 그 밑 고르기 창)가 좌우로 움직인다 →
                    // 숫자 칸과 이름표 폭을 나올 수 있는 모든 조합 중 가장 넓은 것으로 고정한다
                    let picks = || (1..=crate::search::DMG_ALL).filter(|p| p & crate::search::DMG_ALL == *p);
                    let widest = |f: &dyn Fn(u8) -> String| picks().map(|p| self.measure(dc, &f(p), Font::Sm, None).0).max().unwrap_or(0);
                    let slot_dps = widest(&|p| comma1(view.picked(p).0));
                    let slot_hit = widest(&|p| comma1(view.picked(p).1));
                    let (dps, hit) = view.picked(pick);
                    let right = vec![
                        (Seg::Text("DPS ".into(), Font::Sm, DIM), 0),
                        (Seg::Text(comma1(dps), Font::Sm, FG), slot_dps),
                        (Seg::Text("  ·  타격당 ".into(), Font::Sm, DIM), 0),
                        (Seg::Text(comma1(hit), Font::Sm, FG), slot_hit),
                    ];
                    let (mut placed, mut off) = (Vec::new(), 0);
                    for (sg, slot) in right.iter().rev() {
                        let Seg::Text(t, f, _) = sg else { continue };
                        let (w, h) = self.measure(dc, t, *f, None);
                        // 칸 안에서 오른쪽 정렬
                        placed.push(Placed { seg: sg.clone(), x: off + w, w, h, from_right: true, prep: None });
                        off += w.max(*slot);
                    }
                    items.push(Item { kind: Kind::Band { even: false, box_lr: None, box_h: 0, segs: placed, plain: true, box_if: None }, rect: rect(1, y, 1, y + th) });
                    // 이름표: 유형마다 게임 색, '+'·'모든'·'원소'는 기본색, 글 바로 뒤에 ▾.
                    // 이름표는 글 폭만큼 (오른쪽 끝은 DPS 글 왼쪽에 고정), 창 폭은 가장 긴 조합 기준이라 유형을 바꿔도 그대로
                    let label_w = |p: u8| crate::search::dps_pick_label(p).iter().map(|(t, _)| self.measure(dc, t, Font::Sm, None).0).sum::<i32>();
                    let widest_label = picks().map(label_w).max().unwrap_or(0);
                    let mut chip = Vec::new();
                    let mut cx = 0;
                    for (t, i) in crate::search::dps_pick_label(pick) {
                        let (w, h) = self.measure(dc, t, Font::Sm, None);
                        chip.push(Placed { seg: Seg::Text(t.to_string(), Font::Sm, i.map_or(FG, |i| DMG_COLORS[i])), x: cx, w, h, from_right: false, prep: None });
                        cx += w;
                    }
                    let (w, h) = self.measure(dc, " ▾", Font::Sm, None);
                    chip.push(Placed { seg: Seg::Text(" ▾".into(), Font::Sm, DIM), x: cx, w, h, from_right: false, prep: None });
                    let (cpad, gap) = (p(6.0), p(8.0));
                    let (cw, ch) = (cx + w + cpad * 2, one + p(4.0));
                    let cw_max = widest_label + w + cpad * 2;
                    let ctop = y + (th - ch) / 2;
                    items.push(Item { kind: Kind::DpsChip { segs: chip, off: off + gap }, rect: rect(0, ctop, cw, ctop + ch) });
                    max_r = max_r.max(tr.right + p(16.0) + cw_max + gap + off);
                    y += th;
                    // 유형별 DPS와 고르기는 이름표를 누르면 뜨는 작은 창에 (pick_show)
                    self.dps_view = Some(view.clone());
                }
                Line::Text(t, f, c) | Line::Wrapped(t, f, c) | Line::Padded(t, f, c, _) => {
                    if bands {
                        band_i = 0; // 구역 이름 → 띠 번갈이를 새로
                        y += p(4.0);
                    }
                    let wrap = matches!(line, Line::Wrapped(..)).then(|| self.wrap_px());
                    let extra = if let Line::Padded(_, _, _, e) = line { p(*e as f64) } else { 0 };
                    let (w, h) = self.measure(dc, t, *f, wrap);
                    y += extra;
                    let r = rect(pad_x + 1, y, pad_x + 1 + w, y + h);
                    items.push(Item { kind: Kind::Text { text: t.clone(), font: *f, color: *c, wrap: wrap.is_some() }, rect: r });
                    y += h + extra;
                    max_r = max_r.max(r.right);
                }
                Line::Check { key, text, on, color } => {
                    self.checks.entry(key.clone()).or_insert(*on);
                    let st = band_start(bands, &items, &mut y);
                    let (w, h) = self.measure(dc, text, Font::Sm, None);
                    let bw = box_size(h) + p(5.0);
                    let r = rect(pad_x + 1, y, pad_x + 1 + bw + w, y + h + p(2.0));
                    items.push(Item { kind: Kind::Check { key: key.clone(), text: text.clone(), color: *color }, rect: r });
                    y = r.bottom;
                    max_r = max_r.max(r.right + if st.is_some() { box_gap } else { 0 });
                    band_end(&mut items, &mut y, st, &mut band_i, Some((r, key)));
                }
                Line::Stepper { key, text, value, min, max, step, unit } => {
                    self.nums.entry(key.clone()).or_insert(*value);
                    let st = band_start(bands, &items, &mut y);
                    let (w, h) = self.measure(dc, text, Font::Sm, None);
                    let r = rect(pad_x + 1, y, pad_x + 1 + w, y + h + p(2.0));
                    items.push(Item { kind: Kind::Text { text: text.clone(), font: Font::Sm, color: FG, wrap: false }, rect: r });
                    // 숫자 칸: 가장 큰 수 폭 + 단위, 화살표 상자 두 개 — 가로 자리는 창 너비가 정해진 뒤 오른쪽 끝으로
                    let num_w = self.measure(dc, &format!("{max} {unit}"), Font::Sm, None).0 + p(10.0);
                    let arrow_w = (one as f64 * 0.85).round() as i32;
                    let cw = num_w + 2 * (p(3.0) + arrow_w);
                    items.push(Item {
                        kind: Kind::Stepper { key: key.clone(), unit: unit.clone(), min: *min, max: *max, step: *step, arrow_w },
                        rect: rect(0, r.top, cw, r.top + one + p(2.0)),
                    });
                    y = r.bottom;
                    max_r = max_r.max(r.right + p(12.0) + cw);
                    band_end(&mut items, &mut y, st, &mut band_i, None);
                }
                Line::CheckCond { key, text, on, color, nums, dir, mem, nums_now, now, toggle } => {
                    self.checks.entry(key.clone()).or_insert(*on);
                    self.dirs.entry(key.clone()).or_insert(*dir);
                    self.bases.entry(key.clone()).or_insert(*now);
                    self.cond_mem.insert(key.clone(), mem.clone());
                    let st = band_start(bands, &items, &mut y);
                    let (w, h) = self.measure(dc, text, Font::Sm, None);
                    let bw = box_size(h) + p(5.0);
                    let r = rect(pad_x + 1, y, pad_x + 1 + bw + w, y + h + p(2.0));
                    items.push(Item { kind: Kind::Check { key: key.clone(), text: text.clone(), color: *color }, rect: r });
                    // 조건 칸: 수(세 자리 폭 이상, ↑·↓ 수 중 넓은 쪽 — 화살표를 바꿔도 창 너비가 그대로) + 화살표 상자.
                    // 가로 자리는 창 너비가 정해진 뒤 오른쪽 끝으로
                    let num_w = [nums.0.as_str(), nums.1.as_str(), nums_now.0.as_str(), nums_now.1.as_str(), "000"]
                        .iter()
                        .map(|n| self.measure(dc, n, Font::Sm, None).0)
                        .max()
                        .unwrap_or(0);
                    let arrow_w = (one as f64 * 0.85).round() as i32;
                    let cw = num_w + p(3.0) + arrow_w;
                    items.push(Item {
                        kind: Kind::Cond { key: key.clone(), nums: nums.clone(), nums_now: nums_now.clone(), toggle: *toggle, arrow_w },
                        rect: rect(0, r.top, cw, r.top + one + p(2.0)),
                    });
                    y = r.bottom;
                    max_r = max_r.max(r.right + p(12.0) + cw);
                    band_end(&mut items, &mut y, st, &mut band_i, Some((r, key)));
                }
                Line::Radio { .. } | Line::CheckRow(_) => {
                    let (entries, group) = match line {
                        Line::Radio { entries, required } => (entries, Some(*required)),
                        Line::CheckRow(entries) => (entries, None),
                        _ => unreachable!(),
                    };
                    let mut x = pad_x + 1;
                    let mut row_h = 0;
                    let st = band_start(bands, &items, &mut y);
                    if st.is_none() {
                        y += p(2.0);
                    }
                    let mut keys = Vec::new();
                    // 띠 안의 선택지마다 상자를 달면 상자끼리 붙지 않게 사이를 넓힌다
                    let boxed = st.is_some();
                    let step = if boxed { box_gap * 2 + p(6.0) } else { p(10.0) };
                    let mut entry_rects = Vec::new();
                    for (key, text, on) in entries {
                        self.checks.entry(key.clone()).or_insert(*on);
                        let (w, h) = self.measure(dc, text, Font::Sm, None);
                        let bw = box_size(h) + p(5.0);
                        let r = rect(x, y, x + bw + w, y + h + p(2.0));
                        items.push(Item { kind: Kind::Check { key: key.clone(), text: text.clone(), color: FG }, rect: r });
                        x = r.right + step;
                        row_h = row_h.max(r.bottom - r.top);
                        max_r = max_r.max(r.right + if boxed { box_gap } else { 0 });
                        keys.push(key.clone());
                        entry_rects.push((r, key.clone()));
                    }
                    if let Some(required) = group {
                        groups.push(Group { keys, required });
                    }
                    y += row_h;
                    band_end(&mut items, &mut y, st, &mut band_i, None);
                    if let Some((at, top)) = st {
                        // 선택지마다 밝은 상자 (켜진 것만 — 옵션 줄과 같은 규칙). 배경 띠 바로 뒤, 선택지보다 먼저 그린다.
                        // 상자 색은 이 줄 배경 띠에 맞춘다
                        let even = matches!(items[at].kind, Kind::Band { even: true, .. });
                        for (k, (r, key)) in entry_rects.into_iter().enumerate() {
                            let kind = Kind::Band {
                                even,
                                box_lr: Some((r.left - box_gap, r.right + box_gap)),
                                box_h: r.bottom - r.top + box_gap / 2,
                                segs: Vec::new(),
                                plain: true,
                                box_if: Some(key),
                            };
                            items.insert(at + 1 + k, Item { kind, rect: rect(1, top, 1, y) });
                        }
                    }
                }
                Line::RadioGrid { rows, current } => {
                    // 칸 너비 = 그 칸 선택지 중 가장 넓은 것 — 줄이 달라도 세로로 줄이 맞는다
                    let mut col_w: Vec<i32> = Vec::new();
                    for row in rows {
                        for (c, (_, text)) in row.iter().enumerate() {
                            let (w, h) = self.measure(dc, text, Font::Sm, None);
                            let full = box_size(h) + p(5.0) + w;
                            if col_w.len() <= c {
                                col_w.push(0);
                            }
                            col_w[c] = col_w[c].max(full);
                        }
                    }
                    let mut keys = Vec::new();
                    for row in rows {
                        let st = band_start(bands, &items, &mut y);
                        if st.is_none() {
                            y += p(2.0);
                        }
                        let boxed = st.is_some();
                        let step = if boxed { box_gap * 2 + p(6.0) } else { p(10.0) };
                        let mut x = pad_x + 1;
                        let mut row_h = 0;
                        let mut entry_rects = Vec::new();
                        for (c, (key, text)) in row.iter().enumerate() {
                            self.checks.entry(key.clone()).or_insert(key == current);
                            let (w, h) = self.measure(dc, text, Font::Sm, None);
                            let r = rect(x, y, x + box_size(h) + p(5.0) + w, y + h + p(2.0));
                            items.push(Item { kind: Kind::Check { key: key.clone(), text: text.clone(), color: FG }, rect: r });
                            x += col_w[c] + step;
                            row_h = row_h.max(r.bottom - r.top);
                            max_r = max_r.max(r.right + if boxed { box_gap } else { 0 });
                            keys.push(key.clone());
                            entry_rects.push((r, key.clone()));
                        }
                        y += row_h;
                        band_end(&mut items, &mut y, st, &mut band_i, None);
                        if let Some((at, top)) = st {
                            let even = matches!(items[at].kind, Kind::Band { even: true, .. });
                            for (k, (r, key)) in entry_rects.into_iter().enumerate() {
                                let kind = Kind::Band {
                                    even,
                                    box_lr: Some((r.left - box_gap, r.right + box_gap)),
                                    box_h: r.bottom - r.top + box_gap / 2,
                                    segs: Vec::new(),
                                    plain: true,
                                    box_if: Some(key),
                                };
                                items.insert(at + 1 + k, Item { kind, rect: rect(1, top, 1, y) });
                            }
                        }
                    }
                    groups.push(Group { keys, required: true });
                }
                Line::Divider if bands => {
                    y += p(6.0); // 띠 모양에선 구분선 대신 빈칸 (구역 이름이 나눈다)
                }
                Line::Divider => {
                    y += p(6.0);
                    items.push(Item { kind: Kind::Divider, rect: rect(pad_x + 1, y, pad_x + 1, y + 1) });
                    y += 1 + p(6.0);
                }
                Line::Buttons(btns) => {
                    y += p(8.0);
                    let mut x = pad_x + 1;
                    let mut row_h = 0;
                    for (text, action, wide) in btns {
                        let (w, h) = self.measure(dc, text, Font::Sm, None);
                        let padx = p(8.0);
                        let r = rect(x, y, x + w + padx * 2, y + h + p(6.0));
                        items.push(Item {
                            kind: Kind::Button { action: action.clone(), text: text.clone(), wide: *wide, pad: padx },
                            rect: r,
                        });
                        x = r.right + p(8.0);
                        row_h = row_h.max(r.bottom - r.top);
                        max_r = max_r.max(r.right);
                    }
                    y += row_h;
                }
                Line::Bands(bands) => {
                    y += p(6.0);
                    let x0 = pad_x + 1;
                    let gap_col = p(10.0);
                    let size = |sg: &Seg| -> (i32, i32) {
                        match sg {
                            Seg::Text(t, f, _) => self.measure(dc, t, *f, None),
                            Seg::Icon(_, f, k) => {
                                let h = (self.measure(dc, "가", *f, None).1 as f32 * k).round() as i32;
                                (h, h)
                            }
                            Seg::Gap(g) => (p(*g as f64), 0),
                        }
                    };
                    // 오른쪽 칸 너비 (같은 묶음의 띠끼리 맞춘다)
                    let ncols = bands.iter().map(|b| b.right.len()).max().unwrap_or(0);
                    let mut col_w = vec![0; ncols];
                    for b in bands {
                        for (i, col) in b.right.iter().enumerate() {
                            col_w[i] = col_w[i].max(col.iter().map(|sg| size(sg).0).sum::<i32>());
                        }
                    }
                    let right_w: i32 = col_w.iter().sum::<i32>() + gap_col * (ncols.max(1) as i32 - 1);
                    for (bi, b) in bands.iter().enumerate() {
                        let mut segs = Vec::new();
                        let mut x = x0;
                        let mut box_lr = None;
                        let place = |segs: &mut Vec<Placed>, sg: &Seg, x: &mut i32| {
                            let (w, h) = size(sg);
                            segs.push(Placed { seg: sg.clone(), x: *x, w, h, from_right: false, prep: prep_of(sg, h) });
                            *x += w;
                        };
                        if !b.boxed.is_empty() {
                            x += p(8.0);
                            for sg in &b.boxed {
                                place(&mut segs, sg, &mut x);
                            }
                            x += p(8.0);
                            box_lr = Some((x0, x));
                            if !b.after.is_empty() {
                                x += p(8.0);
                            }
                        }
                        for sg in &b.after {
                            place(&mut segs, sg, &mut x);
                        }
                        // 오른쪽 칸: 칸 i의 오른쪽 끝 = 내용 오른쪽 끝에서 (뒤 칸들 너비 + 간격)만큼 안쪽
                        for (i, col) in b.right.iter().enumerate() {
                            let mut off: i32 = col_w[i + 1..].iter().map(|w| w + gap_col).sum();
                            for sg in col.iter().rev() {
                                let (w, h) = size(sg);
                                off += w;
                                segs.push(Placed { seg: sg.clone(), x: off, w, h, from_right: true, prep: prep_of(sg, h) });
                            }
                        }
                        let content_h = segs.iter().map(|s| s.h).max().unwrap_or(0);
                        let band_h = content_h + if box_lr.is_some() { p(14.0) } else { p(10.0) };
                        // 밝은 가격 상자: 그림을 겨우 감쌀 만큼 (위아래 1px — 2026-12-03 시안 B). 띠 높이는 그대로
                        let box_h = content_h + p(2.0);
                        // 오른쪽 칸 자리는 오른쪽 칸이 있는 띠만 잡는다 — 가격 띠(오른쪽 칸 없음)가 정보 띠의
                        // 값 칸 너비까지 더하면 창이 그만큼 괜히 넓어진다
                        max_r = max_r.max(x + if b.right.is_empty() { 0 } else { p(16.0) + right_w });
                        // 가로는 창 너비가 정해진 뒤 창 끝까지 편다
                        items.push(Item { kind: Kind::Band { even: bi % 2 == 0, box_lr, box_h, segs, plain: false, box_if: None }, rect: rect(1, y, 1, y + band_h) });
                        if let Some(i) = b.hover {
                            hover_rows.push((y, y + band_h, i));
                        }
                        y += band_h;
                    }
                    y += p(2.0);
                }
                Line::UniqueGrid => {
                    let picks = self.picks.as_ref().map(|p| p.1.as_slice()).unwrap_or_default();
                    let (ipx, pad) = (p(60.0), p(4.0));
                    let preps: Vec<_> = picks.iter().map(|u| u.icon.as_ref().and_then(|ic| crate::icons::prepared(ic, ipx))).collect();
                    // 그림이 없는 칸은 이름을 적는다 — 줄마다 높이는 같게 (가장 긴 이름에 맞춘다)
                    let names: Vec<Option<(i32, i32)>> =
                        picks.iter().zip(&preps).map(|(u, pr)| pr.is_none().then(|| self.measure(dc, &u.name, Font::Sm, Some(ipx)))).collect();
                    let ch = names.iter().flatten().map(|s| s.1).fold(ipx, i32::max) + pad * 2;
                    let cw = names.iter().flatten().map(|s| s.0).fold(ipx, i32::max) + pad * 2;
                    let area = self.work_area(self.anchor.0, self.anchor.1);
                    let fit = ((area.right - area.left - pad_x * 2 - 2) / cw).max(1) as usize;
                    let cols = unique_cols(picks.len()).min(fit);
                    y += p(4.0);
                    for (i, u) in picks.iter().enumerate() {
                        let (cx, cy) = (pad_x + 1 + (i % cols) as i32 * cw, y + (i / cols) as i32 * ch);
                        let cell = rect(cx, cy, cx + cw, cy + ch);
                        items.push(Item { kind: Kind::PickCell(i), rect: cell });
                        match (&preps[i], names[i]) {
                            (Some(pr), _) => {
                                let (x, y) = (cx + (cw - ipx) / 2, cy + (ch - ipx) / 2);
                                items.push(Item { kind: Kind::Icon(pr.clone()), rect: rect(x, y, x + ipx, y + ipx) });
                            }
                            (None, Some((w, h))) => {
                                let (x, y) = (cx + (cw - w) / 2, cy + (ch - h) / 2);
                                items.push(Item { kind: Kind::Text { text: u.name.clone(), font: Font::Sm, color: UNIQUE, wrap: true }, rect: rect(x, y, x + w, y + h) });
                            }
                            _ => {}
                        }
                        pick_cells.push(cell);
                        max_r = max_r.max(cell.right);
                    }
                    y += picks.len().div_ceil(cols) as i32 * ch;
                }
                Line::RightSegs { title, segs } => {
                    let (th, tw) = match title {
                        Some((t, c)) => {
                            let (tw, th) = self.measure(dc, t, Font::Title, None);
                            items.push(Item { kind: Kind::Text { text: t.clone(), font: Font::Title, color: *c, wrap: false }, rect: rect(pad_x + 1, y, pad_x + 1 + tw, y + th) });
                            (th, tw)
                        }
                        None => (0, 0),
                    };
                    let mut placed = Vec::new();
                    let (mut off, mut vh) = (0, 0);
                    for sg in segs.iter().rev() {
                        let (w, h) = match sg {
                            Seg::Text(t, f, _) => self.measure(dc, t, *f, None),
                            Seg::Icon(_, f, k) => {
                                let h = (self.measure(dc, "가", *f, None).1 as f32 * k).round() as i32;
                                (h, h)
                            }
                            Seg::Gap(g) => (p(*g as f64), 0),
                        };
                        off += w;
                        vh = vh.max(h);
                        placed.push(Placed { seg: sg.clone(), x: off, w, h, from_right: true, prep: prep_of(sg, h) });
                    }
                    let row = th.max(vh);
                    let vy = y + (row - vh) / 2;
                    items.push(Item { kind: Kind::Band { even: false, box_lr: None, box_h: 0, segs: placed, plain: true, box_if: None }, rect: rect(1, vy, 1, vy + vh) });
                    max_r = max_r.max(pad_x + 1 + tw + if tw > 0 { p(24.0) } else { 0 } + off);
                    y += row;
                }
                Line::IconTitle { icon, badge, title, color, sub, right, below } => {
                    let x0 = pad_x + 1;
                    let (tw, th) = self.measure(dc, title, Font::Title, None);
                    let sw = self.measure(dc, sub, Font::Sm, None).0;
                    let sh = self.measure(dc, "가", Font::Sm, None).1; // 부제가 비어도 그림 크기는 같게
                    let ipx = th + sh;
                    let tx = if icon.is_some() { x0 + ipx + p(8.0) } else { x0 };
                    if let Some(prep) = icon.as_ref().and_then(|ic| crate::icons::prepared(ic, ipx)) {
                        items.push(Item { kind: Kind::Icon(prep), rect: rect(x0, y, x0 + ipx, y + ipx) });
                        // 개수: 그림 왼쪽 위에 흰 글씨 + 검은 테두리 (게임 창고처럼)
                        if let Some(b) = badge {
                            let (bw, bh) = self.measure(dc, b, Font::Sm, None);
                            let (bx, by) = (x0 + p(1.0), y - p(1.0));
                            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                                let r = rect(bx + dx, by + dy, bx + dx + bw, by + dy + bh);
                                items.push(Item { kind: Kind::Text { text: b.clone(), font: Font::Sm, color: rgb(0x000000), wrap: false }, rect: r });
                            }
                            items.push(Item { kind: Kind::Text { text: b.clone(), font: Font::Sm, color: rgb(0xffffff), wrap: false }, rect: rect(bx, by, bx + bw, by + bh) });
                        }
                    }
                    items.push(Item { kind: Kind::Text { text: title.clone(), font: Font::Title, color: *color, wrap: false }, rect: rect(tx, y, tx + tw, y + th) });
                    items.push(Item { kind: Kind::Text { text: sub.clone(), font: Font::Sm, color: DIM, wrap: false }, rect: rect(tx, y + th, tx + sw, y + th + sh) });
                    let mut left_end = tx + tw.max(sw);
                    if let Some((label, segs)) = right {
                        // 오른쪽 끝에 한 줄 '×40 = 1.69× [그림]' (가격 줄 '1× … = …'과 같은 표기·색 — 개수·값은 금색 굵게), 제목 줄 높이의 가운데.
                        // 부제(리그 · 인게임 교환소)는 그 밑까지 뻗을 수 있다 → 창 폭은 '제목 + 묶음 값'과 부제 중 긴 쪽
                        // 띠(배경 없음)로 놓으면 창 너비가 정해진 뒤 오른쪽 끝에 붙는다
                        // 이름표가 비면 segs만 (결과 창의 'poe.ninja 15.2× [그림]')
                        let head = if label.is_empty() {
                            Vec::new()
                        } else {
                            vec![Seg::Text(label.clone(), Font::Strong, PRICE), Seg::Gap(5.0), Seg::Text("=".into(), Font::Body, FG), Seg::Gap(5.0)]
                        };
                        let all: Vec<Seg> = head.into_iter().chain(segs.iter().cloned()).collect();
                        let mut placed = Vec::new();
                        let mut off = 0;
                        let mut vh = 0;
                        for sg in all.iter().rev() {
                            let (w, h) = match sg {
                                Seg::Text(t, f, _) => self.measure(dc, t, *f, None),
                                Seg::Icon(_, f, k) => {
                                    let h = (self.measure(dc, "가", *f, None).1 as f32 * k).round() as i32;
                                    (h, h)
                                }
                                Seg::Gap(g) => (p(*g as f64), 0),
                            };
                            off += w;
                            vh = vh.max(h);
                            placed.push(Placed { seg: sg.clone(), x: off, w, h, from_right: true, prep: prep_of(sg, h) });
                        }
                        let vy = y + (th - vh).max(0) / 2;
                        items.push(Item { kind: Kind::Band { even: false, box_lr: None, box_h: 0, segs: placed, plain: true, box_if: None }, rect: rect(1, vy, 1, vy + vh) });
                        left_end = left_end.max(tx + tw + p(24.0) + off);
                    }
                    if let Some(segs) = below {
                        // 제목 줄과 부제 줄 가운데 짧은 쪽의 오른쪽 끝 (창 폭이 덜 늘어난다)
                        let mut placed = Vec::new();
                        let (mut off, mut vh) = (0, 0);
                        for sg in segs.iter().rev() {
                            let (w, h) = match sg {
                                Seg::Text(t, f, _) => self.measure(dc, t, *f, None),
                                Seg::Icon(_, f, k) => {
                                    let h = (self.measure(dc, "가", *f, None).1 as f32 * k).round() as i32;
                                    (h, h)
                                }
                                Seg::Gap(g) => (p(*g as f64), 0),
                            };
                            off += w;
                            vh = vh.max(h);
                            placed.push(Placed { seg: sg.clone(), x: off, w, h, from_right: true, prep: prep_of(sg, h) });
                        }
                        let (vy, lw) = if tw <= sw { (y + (th - vh).max(0) / 2, tw) } else { (y + th + (sh - vh) / 2, sw) };
                        items.push(Item { kind: Kind::Band { even: false, box_lr: None, box_h: 0, segs: placed, plain: true, box_if: None }, rect: rect(1, vy, 1, vy + vh) });
                        left_end = left_end.max(tx + lw + if lw > 0 { p(24.0) } else { 0 } + off);
                    }
                    max_r = max_r.max(left_end);
                    y += ipx;
                }
            }
        }
        unsafe { ReleaseDC(self.hwnd, dc) };
        let width = max_r + pad_x + 1;
        for it in items.iter_mut() {
            match it.kind {
                Kind::Divider => it.rect.right = width - pad_x - 1, // 구분선은 창 너비만큼
                Kind::Band { .. } => {
                    it.rect.left = 1; // 띠는 창 테두리 안쪽 끝에서 끝까지
                    it.rect.right = width - 1;
                }
                Kind::Cond { .. } | Kind::Stepper { .. } => {
                    let cw = it.rect.right - it.rect.left;
                    it.rect.right = width - pad_x - 1; // 조건 칸·숫자 칸은 오른쪽 끝에
                    it.rect.left = it.rect.right - cw;
                }
                Kind::DpsChip { off, .. } => {
                    let cw = it.rect.right - it.rect.left;
                    it.rect.right = width - pad_x - 1 - off; // 오른쪽 DPS 글 바로 왼쪽
                    it.rect.left = it.rect.right - cw;
                }
                _ => {}
            }
        }
        // 넓은 버튼: 줄 끝까지 — 같은 줄에 여럿이면 똑같이 나눈다. 글은 가운데로
        let (left, right, gap) = (pad_x + 1, width - pad_x - 1, p(8.0));
        let wide_rows: Vec<i32> = {
            let mut tops: Vec<i32> =
                items.iter().filter(|it| matches!(it.kind, Kind::Button { wide: true, .. })).map(|it| it.rect.top).collect();
            tops.dedup();
            tops
        };
        for top in wide_rows {
            let row: Vec<usize> = (0..items.len())
                .filter(|&i| items[i].rect.top == top && matches!(items[i].kind, Kind::Button { wide: true, .. }))
                .collect();
            let n = row.len() as i32;
            let w = (right - left - gap * (n - 1)) / n;
            for (k, &i) in row.iter().enumerate() {
                let it = &mut items[i];
                let Kind::Button { ref mut pad, .. } = it.kind else { continue };
                let text_w = it.rect.right - it.rect.left - *pad * 2;
                it.rect.left = left + k as i32 * (w + gap);
                it.rect.right = if k as i32 == n - 1 { right } else { it.rect.left + w };
                *pad = (it.rect.right - it.rect.left - text_w) / 2;
            }
        }
        self.items = items;
        self.groups = groups;
        self.hover_rows = hover_rows;
        self.pick_cells = pick_cells;
        // 띠 묶음으로 끝나는 창(시세 창)은 마지막 띠를 창 아래 끝에 붙인다 — 띠 뒤 여백 + 창 여백이
        // 빈 줄처럼 남았다. 둥근 모서리는 Windows가 띠까지 함께 깎는다
        let bottom = if matches!(self.content.last(), Some(Line::Bands(_))) { y - p(2.0) + 1 } else { y + pad_y + 1 };
        self.size = (width, bottom);
    }

    // ---------------- 위치 ----------------

    fn work_area(&self, x: i32, y: i32) -> RECT {
        unsafe {
            let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(mon, &mut mi);
            mi.rcMonitor
        }
    }

    /// 크기를 재서 커서 옆에 둔다. 화면 밖으로 나갈 방향이면 반대쪽으로 뒤집는다.
    /// keep_pos면 지금 자리를 그대로 쓴다 ([검색]을 눌러 결과를 갈아 끼울 때 — 커서가 이미
    /// 창 안에 있어서 커서 기준으로 다시 잡으면 창이 튄다).
    fn place(&mut self, keep_pos: bool) {
        let dpi_now = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        if dpi_now != self.dpi {
            self.dpi = dpi_now;
            self.build_fonts();
            crate::icons::forget_prepared(); // 예전 크기 그림은 버린다
        }
        self.layout();
        self.detail_widest = None; // 글자 크기나 내용이 바뀌었을 수 있다
        let (w, h) = self.size;
        let (x, y) = match (keep_pos, self.pos) {
            (true, Some((x, y))) => {
                let prev = rect(x, y, x + self.size_prev.0, y + self.size_prev.1);
                // 연달아 갈아 끼우면(검색 중 → 결과) 처음 영역까지 합쳐 둔다
                self.grace = Some(match self.grace {
                    Some(g) => union(g, prev),
                    None => prev,
                });
                let m = self.work_area(x, y);
                (x.max(m.left).min(m.right - w), y.max(m.top).min(m.bottom - h))
            }
            _ => {
                self.grace = None;
                let (ax, ay) = self.anchor;
                let m = self.work_area(ax, ay);
                let g = px(GAP as f64, self.dpi);
                let mut x = ax + g;
                if x + w > m.right {
                    x = ax - g - w; // 오른쪽 공간 부족 → 커서 왼쪽에
                }
                let mut y = ay + g;
                if y + h > m.bottom {
                    y = ay - g - h; // 아래쪽 공간 부족 → 커서 위쪽에
                }
                (x.max(m.left).min(m.right - w), y.max(m.top).min(m.bottom - h))
            }
        };
        self.pos = Some((x, y));
        self.size_prev = self.size;
        self.entered = false;
        // 고르기 창이 떠 있으면 본 창은 그 바로 아래 순서로 — 맨 위로 올리면 본 창이 고르기 창을 잠깐 덮었다가
        // 고르기 창이 다시 올라오며 깜빡인다 (유형을 누를 때마다)
        let after = if self.dps_open && self.pick_pos.is_some() { self.pick_hwnd } else { HWND_TOPMOST };
        unsafe {
            SetWindowPos(self.hwnd, after, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            InvalidateRect(self.hwnd, null(), 0);
        }
        if !self.visible {
            self.visible = true;
            unsafe { SetTimer(self.hwnd, TIMER_WATCH, 150, None) };
        }
        if self.dps_open {
            self.pick_show(); // 이름표 자리·합계가 바뀌었을 수 있다 (처음 열 때는 본 창 위로 올린다)
        }
        if let Some(i) = self.hover {
            self.detail_show(i); // 글자 크기를 바꿨다 → 정보 창도 새 크기로
        }
    }

    // ---------------- 매물 정보 창 ----------------

    /// 결과 창 안 (x, y)에 마우스가 있다 → 그 매물 줄을 밝히고 정보 창을 띄운다 (줄 밖이면 닫는다)
    fn hover_at(&mut self, x: i32, y: i32) {
        if self.searching {
            return;
        }
        let inside = x >= 0 && x < self.size.0;
        let row = if inside { self.hover_rows.iter().find(|&&(t, b, _)| y >= t && y < b).map(|&(_, _, i)| i) } else { None };
        let row = row.filter(|i| self.details.get(*i).is_some_and(|d| d.is_some())).or_else(|| self.pick_cells.iter().position(|c| contains(c, x, y)));
        if row == self.hover {
            return;
        }
        self.hover = row;
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
        match row {
            Some(i) if self.picks.is_some() => self.unique_tip(i),
            Some(i) => self.detail_show(i),
            None => self.detail_hide(),
        }
    }

    /// 매물 정보 글의 폭 (줄마다 detail_show와 같은 글꼴로)
    fn detail_text_w(&self, d: &crate::search::ListingDetail) -> i32 {
        use crate::search::DetailKind as K;
        let wrap = self.wrap_px();
        let dc = unsafe { GetDC(self.detail_hwnd) };
        let w = d
            .lines
            .iter()
            .filter(|(k, _)| *k != K::Sep)
            .map(|(k, t)| {
                let font = match k {
                    K::Name => Font::Strong,
                    K::Base => Font::Body,
                    _ => Font::Sm,
                };
                self.measure(dc, t, font, Some(wrap)).0
            })
            .max()
            .unwrap_or(0);
        unsafe { ReleaseDC(self.detail_hwnd, dc) };
        w
    }

    /// 매물 i의 정보 창을 결과 창 오른쪽에, 그 줄 높이에 맞춰 띄운다. 이 결과에서 가장 넓은 정보 창이
    /// 오른쪽에 안 들어가면 모든 매물을 왼쪽에 (매물마다 좌우로 튀지 않게)
    fn detail_show(&mut self, i: usize) {
        use crate::search::DetailKind as K;
        let (Some(Some(d)), Some((wx, wy))) = (self.details.get(i).cloned(), self.pos) else { return };
        let Some(&(top, _, _)) = self.hover_rows.iter().find(|r| r.2 == i) else { return };
        let m = self.margin();
        let p = |v: f64| px(v * m, self.dpi);
        let (pad_x, pad_y) = (p(10.0), p(8.0));
        let name_color = match d.rarity {
            "고유" => UNIQUE,
            "희귀" => GOLD,
            "마법" => MAGIC,
            _ => FG,
        };
        let wrap = self.wrap_px();
        let dc = unsafe { GetDC(self.detail_hwnd) };
        let mut items = Vec::new();
        let mut y = pad_y;
        let mut max_w = 0;
        for (kind, text) in &d.lines {
            if *kind == K::Sep {
                y += p(4.0);
                items.push(Item { kind: Kind::Divider, rect: rect(pad_x, y, pad_x, y + 1) });
                y += 1 + p(4.0);
                continue;
            }
            let (font, color) = match kind {
                K::Name => (Font::Strong, name_color),
                K::Base => (Font::Body, name_color),
                K::Prop => (Font::Sm, FG),
                K::Req => (Font::Sm, DIM),
                K::Enchant | K::Rune | K::Crafted => (Font::Sm, ENCHANT),
                K::RuneBound => (Font::Sm, DIM),
                K::Fractured => (Font::Sm, FRACTURED),
                K::Flag => (Font::Sm, ERROR),
                K::Implicit | K::Explicit | K::Desecrated | K::Sep => (Font::Sm, FG),
            };
            let (w, h) = self.measure(dc, text, font, Some(wrap));
            items.push(Item { kind: Kind::Text { text: text.clone(), font, color, wrap: true }, rect: rect(pad_x, y, pad_x + w, y + h) });
            max_w = max_w.max(w);
            y += h;
        }
        unsafe { ReleaseDC(self.detail_hwnd, dc) };
        let (w, h) = (max_w + pad_x * 2, y + pad_y);
        for it in items.iter_mut() {
            if matches!(it.kind, Kind::Divider) {
                it.rect.right = w - pad_x;
            }
        }
        self.detail_items = items;
        self.detail_size = (w, h);
        let gap = p(4.0);
        let area = self.work_area(wx, wy);
        let widest = match self.detail_widest {
            Some(v) => v,
            None => {
                let v = self.details.iter().flatten().map(|d| self.detail_text_w(d)).max().unwrap_or(0) + pad_x * 2;
                self.detail_widest = Some(v);
                v
            }
        };
        let left = detail_left(wx - gap - area.left, area.right - (wx + self.size.0 + gap), widest);
        let x = if left { wx - gap - w } else { wx + self.size.0 + gap };
        let x = x.max(area.left).min(area.right - w);
        let y = (wy + top).min(area.bottom - h).max(area.top);
        self.detail_pos = Some((x, y));
        unsafe {
            SetWindowPos(self.detail_hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            InvalidateRect(self.detail_hwnd, null(), 0);
        }
    }

    /// 미확인 고유 창: 마우스를 올린 그림 바로 밑에 고유 이름(줄이지 않는다)과 poe.ninja 시세
    fn unique_tip(&mut self, i: usize) {
        use crate::engine::UniquePrice;
        let (Some((wx, wy)), Some(&cell)) = (self.pos, self.pick_cells.get(i)) else { return };
        let Some((game, pick)) = self.picks.as_ref().and_then(|(g, v)| Some((*g, v.get(i)?.clone()))) else { return };
        let m = self.margin();
        let p = |v: f64| px(v * m, self.dpi);
        let (pad_x, pad_y) = (p(10.0), p(8.0));
        let segs = match &pick.price {
            UniquePrice::Some(m) => ninja_segs(game, m),
            UniquePrice::Missing => vec![Seg::Text("poe.ninja 시세 없음".into(), Font::Sm, DIM)],
            UniquePrice::Pending => vec![Seg::Text("시세 받는 중 — 잠시 후 다시 조회해 주세요".into(), Font::Sm, DIM)],
        };
        let dc = unsafe { GetDC(self.detail_hwnd) };
        let (nw, nh) = self.measure(dc, &pick.name, Font::Strong, None);
        let top = pad_y + nh + p(3.0);
        let (mut x, mut vh, mut placed) = (pad_x, 0, Vec::new());
        for sg in &segs {
            let (w, h) = match sg {
                Seg::Text(t, f, _) => self.measure(dc, t, *f, None),
                Seg::Icon(_, f, k) => {
                    let h = (self.measure(dc, "가", *f, None).1 as f32 * k).round() as i32;
                    (h, h)
                }
                Seg::Gap(g) => (p(*g as f64), 0),
            };
            placed.push(Placed { seg: sg.clone(), x, w, h, from_right: false, prep: prep_of(sg, h) });
            x += w;
            vh = vh.max(h);
        }
        unsafe { ReleaseDC(self.detail_hwnd, dc) };
        let (w, h) = ((pad_x + nw).max(x) + pad_x, top + vh + pad_y);
        self.detail_items = vec![
            Item { kind: Kind::Text { text: pick.name, font: Font::Strong, color: UNIQUE, wrap: false }, rect: rect(pad_x, pad_y, pad_x + nw, pad_y + nh) },
            Item { kind: Kind::Band { even: false, box_lr: None, box_h: 0, segs: placed, plain: true, box_if: None }, rect: rect(0, top, w, top + vh) },
        ];
        self.detail_size = (w, h);
        let area = self.work_area(wx, wy);
        let gap = p(3.0);
        let x = (wx + (cell.left + cell.right - w) / 2).min(area.right - w).max(area.left);
        let mut y = wy + cell.bottom + gap;
        if y + h > area.bottom {
            y = wy + cell.top - gap - h; // 아래가 모자라면 위에
        }
        self.detail_pos = Some((x, y));
        unsafe {
            SetWindowPos(self.detail_hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            InvalidateRect(self.detail_hwnd, null(), 0);
        }
    }

    fn detail_hide(&mut self) {
        if self.detail_pos.take().is_some() {
            unsafe { ShowWindow(self.detail_hwnd, SW_HIDE) };
        }
    }

    // ---------------- 피해 유형 고르기 창 ----------------

    /// 이름표 바로 아래에 고르기 창을 띄운다 (이미 떠 있으면 자리·내용만 새로)
    fn pick_show(&mut self) {
        let (Some(view), Some((wx, wy))) = (self.dps_view.clone(), self.pos) else { return };
        let Some(chip) = self.items.iter().find(|it| matches!(it.kind, Kind::DpsChip { .. })).map(|it| it.rect) else { return };
        let m = self.margin();
        let p = |v: f64| px(v * m, self.dpi);
        let (pad_x, pad_y) = (p(4.0), p(4.0));
        let one = self.check_line_h;
        let dc = unsafe { GetDC(self.pick_hwnd) };
        // 다섯 유형 다 (고른 유형은 무기가 바뀌어도 기억되니 지금 무기에 없는 유형도 켜고 끌 수 있게), 없는 유형의 수는 '–'
        let rows: Vec<(usize, String, String)> = (0..5)
            .map(|i| (i, crate::search::DMG_TYPES[i].0.to_string(), if view.dps[i] > 0.0 { crate::search::comma1(view.dps[i]) } else { "–".into() }))
            .collect();
        let name_w = rows.iter().map(|r| self.measure(dc, &r.1, Font::Sm, None).0).max().unwrap_or(0);
        let num_w = rows.iter().map(|r| self.measure(dc, &r.2, Font::Sm, None).0).max().unwrap_or(0);
        unsafe { ReleaseDC(self.pick_hwnd, dc) };
        let row_w = p(8.0) + name_w + p(20.0) + num_w + p(8.0);
        let row_h = one + p(6.0);
        let mut items = Vec::new();
        let mut y = pad_y;
        for (i, name, num) in rows {
            items.push(Item {
                kind: Kind::DpsPick { bit: i as u8, text: name, color: DMG_COLORS[i], num },
                rect: rect(pad_x, y, pad_x + row_w, y + row_h),
            });
            y += row_h + p(2.0);
        }
        let (w, h) = (row_w + pad_x * 2, y - p(2.0) + pad_y);
        self.pick_items = items;
        self.pick_size = (w, h);
        // 이름표 오른쪽 끝 아래에 맞춰 (이름표 글 폭은 유형마다 달라도 오른쪽 끝은 그대로라 창이 튀지 않는다).
        // 화면 밖이면 안으로, 아래가 모자라면 이름표 위로
        let (cx, cy) = (wx + chip.right - w, wy + chip.bottom + p(4.0));
        let area = self.work_area(cx, cy);
        let x = cx.min(area.right - w).max(area.left);
        let y = if cy + h > area.bottom { wy + chip.top - p(4.0) - h } else { cy };
        self.pick_pos = Some((x, y));
        unsafe {
            SetWindowPos(self.pick_hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            InvalidateRect(self.pick_hwnd, null(), 0);
        }
    }

    fn pick_hide(&mut self) {
        self.dps_open = false;
        if self.pick_pos.take().is_some() {
            unsafe { ShowWindow(self.pick_hwnd, SW_HIDE) };
        }
    }

    /// 고르기 창 안을 눌렀다: 유형 켜고 끄기 (다 끄면 모두 켠 것으로) → 본 창의 합계를 다시
    fn pick_click(&mut self, x: i32, y: i32) {
        let Some(bit) = self.pick_items.iter().find_map(|it| match it.kind {
            Kind::DpsPick { bit, .. } if contains(&it.rect, x, y) => Some(bit),
            _ => None,
        }) else {
            return;
        };
        let pick = match self.dps_pick.unwrap_or(crate::search::DMG_ALL) ^ (1 << bit) {
            0 => crate::search::DMG_ALL, // 마지막 하나까지 끄면 '모든'으로
            p => p,
        };
        self.dps_pick = Some(pick);
        if let Some(k) = &self.dps_key {
            self.pending.push(Action::RememberDps(k.clone(), pick));
        }
        self.place(true); // 이름표 글·합계가 바뀐다 (고르기 창도 따라 다시)
    }

    pub fn hide(&mut self) {
        if self.modal {
            self.modal = false; // 설정 창이 닫힌다 → 막아 뒀던 조회를 다시 허용
        }
        self.pick_hide();
        self.detail_hide();
        self.hover = None;
        self.visible = false;
        self.pos = None;
        self.grace = None;
        unsafe {
            KillTimer(self.hwnd, TIMER_WATCH); // 숨긴 동안은 커서를 볼 일이 없다
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// 커서가 창을 벗어났는가 (150ms마다).
    fn watch(&mut self) {
        let Some((x, y)) = self.pos else { return };
        let (w, h) = self.size;
        let mut pt = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut pt) };
        if self.hover.is_some() {
            self.hover_at(pt.x - x, pt.y - y); // 창 밖으로 나가면 마우스 이동 알림이 안 온다 → 여기서 닫는다
        }
        let d = px(ENTER_DEPTH as f64, self.dpi);
        if !self.entered && pt.x >= x + d && pt.x <= x + w - d && pt.y >= y + d && pt.y <= y + h - d {
            self.entered = true; // 창 안까지 들어왔다 → 커서 자리 여유는 이제 불필요
        }
        let mut inside = pt.x >= x && pt.x <= x + w && pt.y >= y && pt.y <= y + h;
        if let Some((px_, py_)) = self.pick_pos {
            inside |= pt.x >= px_ && pt.x <= px_ + self.pick_size.0 && pt.y >= py_ && pt.y <= py_ + self.pick_size.1;
        }
        if inside && self.entered {
            self.grace = None; // 새 내용 안으로 들어왔다 → 이전 영역은 불필요
        } else if !inside {
            if let Some(g) = self.grace {
                if contains(&g, pt.x, pt.y) {
                    inside = true; // 방금까지 창이던 자리 — 아직 닫지 않는다
                } else {
                    self.grace = None;
                }
            }
        }
        if !inside && !self.entered {
            // 창 밖이면 커서 자리와 거기서 창으로 이어지는 대각선 통로까지 살려 둔다
            let (ax, ay) = self.anchor;
            let (pl, pt_, pr, pb) = ANCHOR_PAD;
            let s = |v: i32| px(v as f64, self.dpi);
            let shape = hit_shape((x, y, x + w, y + h), (ax - s(pl), ay - s(pt_), ax + s(pr), ay + s(pb)));
            inside = in_shape((pt.x, pt.y), &shape);
        }
        if !inside {
            self.hide();
        }
    }

    // ---------------- 보여주기 ----------------

    fn show(&mut self, anchor: Option<(i32, i32)>, content: Vec<Line>, keep_pos: bool) {
        self.reset(anchor, content);
        self.place(keep_pos && self.visible);
    }

    /// 새 내용으로 갈아 끼운다 (놓는 것은 place)
    fn reset(&mut self, anchor: Option<(i32, i32)>, content: Vec<Line>) {
        if let Some(a) = anchor {
            self.anchor = a;
        }
        self.content = content;
        self.checks.clear();
        self.dirs.clear();
        self.cond_mem.clear();
        self.bases.clear();
        self.nums.clear();
        self.merc_groups.clear();
        self.pick_hide();
        self.detail_hide();
        self.hover = None;
        self.details.clear();
        self.picks = None;
        self.searching = false;
        self.dps_pick = None;
        self.dps_key = None;
        self.dps_view = None;
    }

    /// 용병 그룹을 둘 이상 골랐거나 가중 합계 유사 옵션을 골랐으면 [검색] 자리에 [브라우저에서 열기]. 버튼이 바뀌었으면 true.
    /// 로그인 없는 앱 검색은 용병 그룹을 하나만 받고, 가중 합계 묶음(weight·weight2)은 아예 받지 않는다
    /// (2026-12-14 실검색: 필터 하나짜리도 '쿼리가 너무 복잡합니다') — 브라우저는 로그인돼 있어 그대로 된다.
    fn sync_search_button(&mut self) -> bool {
        let on = |k: &str| self.checks.get(k).copied().unwrap_or(false);
        let picked: std::collections::HashSet<usize> = self.merc_groups.iter().filter(|(k, _)| on(k)).map(|(_, g)| *g).collect();
        let weighted = crate::pseudo::RULES
            .iter()
            .enumerate()
            .any(|(i, r)| r.weighted && on(&format!("pseudo:{i}")));
        let browser = picked.len() > 1 || weighted;
        for line in self.content.iter_mut() {
            let Line::Buttons(b) = line else { continue };
            for btn in b.iter_mut() {
                let now_browser = matches!(btn.1, Some(Action::OpenQuery(_)));
                if matches!(btn.1, Some(Action::Search(_) | Action::OpenQuery(_))) && now_browser != browser {
                    *btn = if browser {
                        ("브라우저에서 열기".into(), Some(Action::OpenQuery(BTreeSet::new())), true)
                    } else {
                        ("검색".into(), Some(Action::Search(BTreeSet::new())), true)
                    };
                    return true;
                }
            }
        }
        false
    }

    /// 글자 크기를 한 단계 → 떠 있는 내용은 그 자리에서 다시 그린다. 적용된 배율을 돌려준다.
    pub fn bump_font(&mut self, step: f64) -> f64 {
        let before = self.scale;
        self.scale = ((before + step) * 100.0).round() / 100.0;
        self.scale = self.scale.clamp(SCALE_MIN, SCALE_MAX);
        if self.scale != before {
            self.build_fonts();
            crate::icons::forget_prepared(); // 예전 크기 그림은 버린다 (떠 있는 창은 아래 배치 때 새 크기로)
            if self.visible {
                self.place(true);
            }
        }
        self.scale
    }

    /// 새 아이템을 띄우기 전에: 그 아이템의 제목 색 (희귀도로)
    pub fn set_title_color(&mut self, color: COLORREF) {
        self.title_color = color;
    }

    pub fn show_loading(&mut self, pos: (i32, i32), title: &str, message: &str) {
        self.show(Some(pos), vec![Line::Text(title.into(), Font::Title, self.title_color), Line::Text(message.into(), Font::Sm, DIM)], false);
    }

    /// 오류. pos가 없으면(옵션 창에서 [검색]을 눌러 난 오류) 그 자리에.
    pub fn show_error(&mut self, message: &str, pos: Option<(i32, i32)>) {
        if pos.is_none() && !self.visible {
            return;
        }
        let keep = pos.is_none();
        self.show(pos, vec![Line::Text("오류".into(), Font::Title, ERROR), Line::Wrapped(message.into(), Font::Body, FG)], keep);
    }

    /// 고른 옵션 중 거래소 옵션과 대조하지 못한 것이 있어 검색하지 않았다 → 그 옵션들을 보여 준다.
    /// 옵션 창에서 누른 결과라 그 자리에 (창이 이미 닫혔으면 pos 자리에).
    pub fn show_unmatched(&mut self, options: &[String], pos: (i32, i32)) {
        let mut c = vec![
            Line::Text("검색하지 않았습니다".into(), Font::Title, ERROR),
            Line::Wrapped("거래소 옵션과 대조하지 못한 옵션이 있습니다".into(), Font::Sm, DIM),
        ];
        for o in options {
            c.push(Line::Wrapped(format!("· {o}"), Font::Body, FG));
        }
        let keep = self.visible;
        self.show(if keep { None } else { Some(pos) }, c, keep);
    }

    /// 미확인 고유: 그 베이스의 고유 그림들 (그림에 마우스를 올리면 이름·poe.ninja 시세)
    pub fn show_uniques(&mut self, pos: (i32, i32), game: crate::watcher::Game, base: &str, picks: Vec<crate::engine::UniquePick>) {
        let c = vec![
            Line::Text(base.into(), Font::Title, self.title_color),
            Line::Text(format!("미확인 고유 {}개 · 누르면 검색", picks.len()), Font::Sm, DIM),
            Line::UniqueGrid,
        ];
        self.reset(Some(pos), c);
        self.picks = Some((game, picks));
        self.place(false);
    }

    /// 안내 한 줄 (거래 없음 등) — 시세 창 자리에
    pub fn show_notice(&mut self, pos: (i32, i32), title: &str, league: &str, message: &str) {
        let c = vec![
            Line::Text(title.into(), Font::Title, self.title_color),
            Line::Text(format!("{league} · 인게임 교환소"), Font::Sm, DIM),
            Line::Padded(message.into(), Font::Price, PRICE, 4),
        ];
        self.show(Some(pos), c, false);
    }

    /// 시세 창 (화폐류): [그림] 제목 / 리그 · 출처, 가격 띠('1× 그림 엑잘티드 오브 = 14.5× 그림 카오스 오브'), 정보 띠(이름표 …… 값)
    #[allow(clippy::too_many_arguments)]
    pub fn show_price(
        &mut self,
        pos: (i32, i32),
        game: crate::watcher::Game,
        title: &str,
        league: &str,
        status: &str,
        criteria: &[String],
        view: &crate::engine::PriceView,
    ) {
        let c = self.price_content(game, title, league, status, criteria, view);
        self.show(Some(pos), c, false);
    }

    /// 시세 창을 있던 자리에서 내용만 바꾼다 ([◀ 이전 시간]/[다음 시간 ▶])
    pub fn reshow_price(
        &mut self,
        game: crate::watcher::Game,
        title: &str,
        league: &str,
        status: &str,
        criteria: &[String],
        view: &crate::engine::PriceView,
    ) {
        let c = self.price_content(game, title, league, status, criteria, view);
        self.show(None, c, true);
    }

    fn price_content(
        &self,
        game: crate::watcher::Game,
        title: &str,
        league: &str,
        status: &str,
        criteria: &[String],
        view: &crate::engine::PriceView,
    ) -> Vec<Line> {
        use crate::engine::InfoVal;
        let icon = view.item.as_deref().and_then(|id| crate::icons::get(game, id));
        // 제목 줄이나 부제 줄 중 짧은 쪽 오른쪽: 올려놓은 묶음의 값 '전체 43.2× [그림]' (개수는 왼쪽 위 그림에)
        let below = view.stack.as_ref().map(|(_, m)| {
            let mut segs = vec![Seg::Text("전체".into(), Font::Sm, DIM), Seg::Gap(6.0)];
            segs.extend(small_or_big(game, m));
            segs
        });
        let badge = view.count.map(|n| n.to_string());
        // 제목 밑: 리그 이름. 인게임 시세가 없어 poe.ninja 집계로 보일 때만 출처를 붙인다
        let sub = if view.nav.is_some() { league.to_string() } else { format!("{league} · {status}") };
        let mut c = vec![Line::IconTitle { icon, badge, title: title.into(), color: self.title_color, sub, right: None, below }];
        for l in criteria {
            c.push(Line::Wrapped(format!("· {l}"), Font::Sm, CRITERIA));
        }
        let mut bands = Vec::new();
        for (i, (left, m)) in view.rows.iter().enumerate() {
            // 왼쪽은 늘 조회한 그 물건 — 이름은 제목에 있으니 그림이 있으면 빼고 '1× [그림] = N× [그림] 엑잘티드 오브' (창 폭)
            let left_name = if crate::icons::get(game, &left.cur).is_some() { "" } else { left.name.as_str() };
            let mut boxed = money_segs(game, &left.amount, &left.cur, left_name);
            boxed.extend([Seg::Gap(5.0), Seg::Text("=".into(), Font::Body, FG), Seg::Gap(5.0)]);
            boxed.extend(money_segs(game, &m.amount, &m.cur, &m.name));
            // 첫 줄 옆: 카오스 환산 (매물 목록의 '≈ 6.3× [그림]'과 같은 모양)
            let after = match (&view.row_alt, i) {
                (Some(a), 0) => small_money(game, &format!("≈ {}", a.amount), &a.cur, DIM),
                _ => Vec::new(),
            };
            bands.push(Band { boxed, after, ..Default::default() });
        }
        // 맨 밑 정보 띠 (참고용이라 회색 — 시세 줄에 눈이 가게): '체결 …… 1시간 전 · 1,240개 · 17,980× [그림]'
        let dim = |t: &str| vec![Seg::Text(t.to_string(), Font::Sm, DIM)];
        for (k, v) in &view.info {
            let val = match v {
                InfoVal::Money(m) => small_money(game, &m.amount, &m.cur, FG),
                InfoVal::TextMoney(t, m) => [dim(&format!("{t} · ")), small_money(game, &m.amount, &m.cur, DIM)].concat(),
            };
            bands.push(Band { after: dim(k), right: vec![val], ..Default::default() });
        }
        c.push(Line::Bands(bands));
        // 인게임 시세: 거래가 있던 시간대를 한 칸씩 (거래 없는 시간은 건너뛴다). 끝이면 흐리게
        if let Some((back, older)) = view.nav {
            c.push(Line::Buttons(vec![
                ("◀ 이전 시간".into(), older.then_some(Action::PriceHour(back + 1)), true),
                ("다음 시간 ▶".into(), (back > 0).then(|| Action::PriceHour(back - 1)), true),
            ]));
        }
        c
    }

    /// 거래소 검색 결과 (매물 목록). [검색]을 눌러 오는 결과라 있던 자리에 둔다.
    pub fn show_results(&mut self, r: &crate::search::SearchResult) {
        let sub = format!("{} · {} 매물 {}개", r.league, r.status_text, r.total);
        let mut c = match &r.ninja {
            // 고유: 제목 줄 오른쪽 끝에 poe.ninja 시세 (화폐 시세 창의 묶음 값 자리와 같은 모양)
            Some(m) => vec![Line::IconTitle { icon: None, badge: None, title: r.label.clone(), color: self.title_color, sub, right: Some((String::new(), ninja_segs(r.game, m))), below: None }],
            None => vec![Line::Text(r.label.clone(), Font::Title, self.title_color), Line::Text(sub, Font::Sm, DIM)],
        };
        for l in &r.criteria {
            c.push(Line::Wrapped(format!("· {l}"), Font::Sm, CRITERIA));
        }
        if !r.note.is_empty() {
            c.push(Line::Wrapped(r.note.clone(), Font::Sm, NOTE));
        }
        if r.listings.is_empty() {
            c.push(Line::Padded("매물 없음".into(), Font::Body, DIM, 6));
        } else {
            // 매물 한 줄에 하나: [3× 그림 카오스 오브] ≈ 312× 그림 …… 5분 전. 줄에 마우스를 올리면 옆에 아이템 정보.
            // 같은 가격(수·화폐)이 이어지면 가격을 흐리게 — 반복이 덜 거슬리게 (2026-12-10, 예전엔 한 띠로 묶었다)
            // (계정 이름은 뺐다 — 길이가 제각각이라 창을 넓히는데 오버레이에선 쓸 데가 없다)
            let mut prev: Option<(String, &str)> = None;
            let bands = r
                .listings
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let key = (l.amount_text(), l.currency.as_str());
                    let same = prev.as_ref() == Some(&key);
                    prev = Some(key);
                    let mut boxed = money_segs(r.game, &l.amount_text(), &l.currency, &l.currency_name);
                    if same {
                        for sg in boxed.iter_mut() {
                            if let Seg::Text(_, _, c) = sg {
                                *c = DIM;
                            }
                        }
                    }
                    let when = l.age_secs().map(crate::search::age_label).unwrap_or_default();
                    Band {
                        boxed,
                        after: l.conv().map(|(t, c)| small_money(r.game, &format!("≈ {t}"), c, DIM)).unwrap_or_default(),
                        right: vec![vec![Seg::Text(when, Font::Sm, DIM)]],
                        hover: l.detail.is_some().then_some(i),
                    }
                })
                .collect();
            c.push(Line::Bands(bands));
        }
        if !r.web_url.is_empty() {
            c.push(Line::Buttons(vec![("브라우저에서 열기".into(), Some(Action::OpenUrl(r.web_url.clone())), true)]));
        }
        // 검색하는 사이 커서가 벗어나 창이 치워졌을 수 있다 — 그래도 띄운다 (있던 자리 또는 커서 옆)
        self.show(None, c, true);
        self.details = r.listings.iter().map(|l| l.detail.clone()).collect();
    }

    /// 검색 옵션 창. 고른 뒤 [검색]을 누르면 Action::Search.
    #[allow(clippy::too_many_arguments)]
    pub fn show_options(
        &mut self,
        pos: (i32, i32),
        title: &str,
        dps: Option<(crate::search::DpsView, u8, Option<String>)>,
        scope: &[(String, String, bool)],
        options: &[(String, String, bool)],
        radio: &[(String, String, bool)],
        mods: &[(String, String, bool, &'static str)],
        merc_groups: &[(String, usize)],
        conds: &HashMap<String, crate::search::Cond>,
        blocked: &HashSet<String>,
        ninja: Option<(crate::watcher::Game, crate::engine::Money)>,
    ) {
        self.blocked = blocked.clone();
        // 고유: 오른쪽 위에 poe.ninja 시세 (결과 창과 같은 모양). 무기면 맨 윗줄 오른쪽은 DPS라 그 밑 줄에
        let ninja = ninja.map(|(g, m)| ninja_segs(g, &m));
        let mut c = match (dps, ninja) {
            (Some((view, pick, key)), ninja) => {
                let mut c = vec![Line::DpsTitle { title: title.into(), color: self.title_color, view, pick, key }];
                c.extend(ninja.map(|segs| Line::RightSegs { title: None, segs }));
                c
            }
            (None, Some(segs)) => vec![Line::RightSegs { title: Some((title.into(), self.title_color)), segs }],
            (None, None) => vec![Line::Text(title.into(), Font::Title, self.title_color)],
        };
        c.push(Line::Banded);
        if !scope.is_empty() {
            c.push(Line::Radio { entries: scope.to_vec(), required: false });
        }
        // 짧은 칸('아이템 레벨'·'희귀도: 마법')은 둘 다 있으면 한 줄에 나란히
        let row: Vec<(String, String, bool)> = options.iter().filter(|o| ROW_KEYS.contains(&o.0.as_str())).cloned().collect();
        let mut row_done = row.len() < 2;
        for (k, t, on) in options {
            if !row_done && ROW_KEYS.contains(&k.as_str()) {
                c.push(Line::CheckRow(row.clone()));
                row_done = true;
                continue;
            }
            if row.len() >= 2 && ROW_KEYS.contains(&k.as_str()) {
                continue;
            }
            c.push(Line::Check { key: k.clone(), text: t.clone(), on: *on, color: FG });
        }
        if !radio.is_empty() {
            c.push(Line::Radio { entries: radio.to_vec(), required: false });
        }
        if options.is_empty() && radio.is_empty() && scope.is_empty() && mods.is_empty() {
            c.push(Line::Text("추가 옵션 없음".into(), Font::Sm, DIM));
        }
        // 아이템이 가진 개별 옵션 — 인게임처럼 구역을 나눠 보여준다
        let mut shown = "";
        for (k, t, on, kind) in mods {
            let (section, color) = match *kind {
                "enchant" => ("인챈트", ENCHANT),
                "implicit" => ("고정 속성", FG),
                "skill" => ("부여 스킬", FG),
                "rune" => ("룬", ENCHANT),
                "crafted" => ("제작 옵션", ENCHANT),
                "imbued" => ("부여된 보조", ENCHANT),
                "tagged" => ("기타 옵션", FG),
                "unknown" => ("분류 못 한 옵션 (검색 안 함)", DIM),
                "fractured" => ("아이템 옵션", FRACTURED),
                "sum" => ("합쳐지는 옵션 (합계)", FG),
                "pseudo" => ("유사 옵션 (합계)", FG),
                "flag" => ("아이템 표식", FG),
                "merc_skill" => ("용병 스킬", FG),
                "merc_support" => ("용병 스킬", CRITERIA), // 위 스킬에 붙은 보조
                _ => ("아이템 옵션", FG),
            };
            if section != shown {
                c.push(Line::Divider);
                c.push(Line::Text(section.into(), Font::Sm, DIM));
                shown = section;
            }
            if *kind == "unknown" {
                c.push(Line::Text(t.clone(), Font::Sm, DIM));
                continue;
            }
            if blocked.contains(k) {
                c.push(Line::Check { key: k.clone(), text: format!("{t} (거래소 검색 불가)"), on: false, color: DIM });
                continue;
            }
            match conds.get(k) {
                Some(cd) => c.push(Line::CheckCond {
                    key: k.clone(),
                    text: t.clone(),
                    on: *on,
                    color,
                    nums: cd.nums.clone(),
                    dir: cd.dir,
                    mem: cd.mem.clone(),
                    nums_now: cd.nums_now.clone(),
                    now: cd.now,
                    toggle: cd.toggle,
                }),
                None => c.push(Line::Check { key: k.clone(), text: t.clone(), on: *on, color }),
            }
        }
        c.push(Line::Buttons(vec![("검색".into(), Some(Action::Search(BTreeSet::new())), true)]));
        self.show(Some(pos), c, false);
        self.merc_groups = merc_groups.iter().cloned().collect();
    }

    /// 설정 창 (보조 버튼 + 휠 클릭). 열려 있는 동안 조회를 막는다. [적용]이면 Action::ApplySettings
    pub fn show_settings(&mut self, pos: (i32, i32), v: &SettingsView) {
        let radio = |name: &str, cur: &str, opts: &[(String, String)]| Line::Radio {
            entries: opts.iter().map(|(val, label)| (format!("set:{name}={val}"), label.clone(), val == cur)).collect(),
            required: true,
        };
        let pairs = |opts: &[(&str, &str)]| -> Vec<(String, String)> { opts.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() };
        let check = |name: &str, label: &str, on: bool| Line::Check { key: format!("set:{name}"), text: label.into(), on, color: FG };
        let section = |c: &mut Vec<Line>, t: &str| {
            c.push(Line::Divider);
            c.push(Line::Text(t.into(), Font::Sm, DIM));
        };
        let mut c = vec![Line::Text("설정".into(), Font::Title, GOLD), Line::Banded];

        if !v.leagues.is_empty() {
            section(&mut c, &format!("{} 리그 — 바꾸면 그 리그 시세를 다시 받습니다", v.game_label));
            c.push(Line::RadioGrid { rows: league_rows(&v.leagues), current: format!("league:{}", v.league) });
        } else if let Some(note) = &v.league_note {
            section(&mut c, "리그");
            c.push(Line::Text(note.clone(), Font::Sm, DIM));
        }

        section(&mut c, "조회 버튼");
        c.push(radio("mouse_button", &v.mouse_button, &pairs(&[("mouse4", "뒤로 버튼"), ("mouse5", "앞으로 버튼")])));
        c.push(check("search_on_press", "누를 때 바로 조회", v.search_on_press));

        section(&mut c, "화폐 시세");
        c.push(check("price_main_currency", "가장 많이 거래된 화폐로 시세 보기", v.main_currency));

        section(&mut c, "장비 검색");
        c.push(radio(
            "search_status",
            &v.search_status,
            &pairs(&[("securable", "즉시 구입"), ("online", "직접 거래"), ("available", "둘 다"), ("any", "전체")]),
        ));
        let mut counts: Vec<usize> = vec![5, 10, 15, 20];
        if !counts.contains(&v.result_count) {
            counts.push(v.result_count);
            counts.sort_unstable();
        }
        let counts: Vec<(String, String)> = counts.iter().map(|n| (n.to_string(), format!("매물 {n}개"))).collect();
        c.push(radio("result_count", &v.result_count.to_string(), &counts));
        c.push(check("rank_by_ingame_rate", "인게임 시세로 환산해 싼 순으로 다시 정렬", v.rank));

        section(&mut c, "「브라우저에서 열기」로 열 거래소");
        c.push(radio("browser_site", &v.browser_site, &pairs(&[("kakao", "카카오 거래소"), ("global", "국제 거래소")])));

        section(&mut c, "기타");
        c.push(check("exit_with_game", "게임을 끄면 같이 종료", v.exit_with_game));
        c.push(check("startup_notification", "켤 때 알림", v.startup_notification));
        c.push(check("update_check", "켤 때 새 버전 확인", v.update_check));
        c.push(Line::Stepper {
            key: "set:copy_key_gap_ms".into(),
            text: "복사 키 사이 간격".into(),
            value: v.copy_key_gap_ms,
            min: 0,
            max: crate::clip::KEY_GAP_MAX,
            step: 2,
            unit: "ms".into(),
        });
        c.push(Line::Text(format!("글자 크기 {:.1}배 — {} + 휠로 조절", v.font_scale, v.button_label), Font::Sm, DIM));

        c.push(Line::Buttons(vec![("적용".into(), Some(Action::ApplySettings(BTreeSet::new())), true)]));
        self.modal = true;
        self.show(Some(pos), c, false);
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.pending)
    }

    // ---------------- 입력 ----------------

    /// 고른 옵션 키 + 그 줄들의 방향·기준값 ('dir:키=up', 'base:키=now' — search::build_query가 읽는다)
    fn chosen(&self) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = self.checks.iter().filter(|(_, v)| **v).map(|(k, _)| k.clone()).collect();
        let on = |k: &String| self.checks.get(k).copied().unwrap_or(false);
        for (k, d) in self.dirs.iter().filter(|(k, _)| on(k)) {
            out.insert(crate::search::dir_key(k, *d));
        }
        for (k, n) in self.bases.iter().filter(|(k, _)| on(k)) {
            out.insert(crate::search::base_key(k, *n));
        }
        for (k, v) in &self.nums {
            out.insert(format!("{k}={v}"));
        }
        out
    }

    fn click(&mut self, x: i32, y: i32) {
        // 무기 DPS 보기: 이름표 → 고르기 창 열고 닫기. 본 창의 다른 데를 누르면 닫는다
        if self.items.iter().any(|it| contains(&it.rect, x, y) && matches!(it.kind, Kind::DpsChip { .. })) {
            if self.dps_open {
                self.pick_hide();
            } else {
                self.dps_open = true;
                self.pick_show();
            }
            unsafe { InvalidateRect(self.hwnd, null(), 0) }; // 이름표 바탕색
            return;
        }
        if self.dps_open {
            self.pick_hide();
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
        }
        // 숫자 칸: ▲ 누르면 step만큼 올리고 ▼ 누르면 내린다 (min~max)
        if let Some((key, delta, min, max)) = self.items.iter().find_map(|it| match &it.kind {
            Kind::Stepper { key, min, max, step, arrow_w, .. } if contains(&it.rect, x, y) => {
                let down_l = it.rect.right - arrow_w; // 맨 오른쪽 ▼
                let up_l = down_l - px(3.0 * self.margin(), self.dpi) - arrow_w; // 그 왼쪽 ▲
                let d = if x >= down_l { -*step } else if x >= up_l { *step } else { 0 };
                Some((key.clone(), d, *min, *max))
            }
            _ => None,
        }) {
            if delta != 0 {
                if let Some(v) = self.nums.get_mut(&key) {
                    *v = (*v + delta).clamp(min, max);
                    unsafe { InvalidateRect(self.hwnd, null(), 0) };
                }
            }
            return;
        }
        // 조건 칸 (체크한 줄에만 보인다) — 화살표 쪽을 누르면 ↑ → ↓ → –, 수 쪽을 누르면 기준값
        if let Some((key, on_num, toggle)) = self.items.iter().find_map(|it| match &it.kind {
            Kind::Cond { key, toggle, arrow_w, .. } if contains(&it.rect, x, y) && self.checks.get(key).copied().unwrap_or(false) => {
                // 화살표 상자 왼쪽의 틈까지는 화살표 쪽으로 (수와 화살표 사이를 눌러도 방향이 바뀌게)
                Some((key.clone(), x < it.rect.right - arrow_w - px(3.0 * self.margin(), self.dpi), *toggle))
            }
            _ => None,
        }) {
            if on_num {
                // 수: 같은 계층 최소값 ↔ 현재 수치. 지금 방향에서 둘이 같거나 값 조건이 없으면(–) 눌러도 그대로
                let can = match self.dirs.get(&key) {
                    Some(crate::search::Dir::Up) => toggle.0,
                    Some(crate::search::Dir::Down) => toggle.1,
                    _ => false,
                };
                if can {
                    if let Some(n) = self.bases.get_mut(&key) {
                        *n = !*n;
                        if let Some((mk, _)) = self.cond_mem.get(&key) {
                            self.pending.push(Action::RememberBase(mk.clone(), *n));
                        }
                        unsafe { InvalidateRect(self.hwnd, null(), 0) };
                    }
                }
                return;
            }
            if let Some(d) = self.dirs.get_mut(&key) {
                *d = d.next();
                // 바꾼 방향은 기억 (거래소 값 기준으로 — 같은 옵션이 '증가'·'감소' 어느 줄로 나와도 맞게)
                if let Some((mk, sign)) = self.cond_mem.get(&key) {
                    self.pending.push(Action::RememberDir(mk.clone(), crate::search::to_trade(*d, *sign)));
                }
            }
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
            return;
        }
        // 미확인 고유 창: 그림 → 그 고유를 미확인으로 검색 (연타로 또 나가지 않게 한 번만)
        if let Some(name) = self.pick_cells.iter().position(|c| contains(c, x, y)).and_then(|i| Some(self.picks.as_ref()?.1.get(i)?.name.clone())) {
            if !self.searching {
                self.searching = true;
                self.detail_hide(); // 이름 창은 닫고, 결과가 올 때까지 다시 띄우지 않는다
                self.content.push(Line::Text(format!("{name} 검색 중..."), Font::Sm, DIM));
                self.place(true);
                self.pending.push(Action::SearchUnique(name));
            }
            return;
        }
        let Some(idx) = self.items.iter().position(|it| contains(&it.rect, x, y) && matches!(it.kind, Kind::Check { .. } | Kind::Button { .. }))
        else {
            return;
        };
        match self.items[idx].kind.clone() {
            Kind::Check { key, .. } if self.blocked.contains(&key) => {} // 거래소 검색 불가 줄은 고를 수 없다
            Kind::Check { key, .. } => {
                let group = self.groups.iter().find(|g| g.keys.contains(&key)).cloned();
                let now = !self.checks.get(&key).copied().unwrap_or(false);
                match group {
                    Some(g) if g.required && !now => {} // 리그처럼 하나는 꼭 골라야 하는 줄은 끌 수 없다
                    Some(g) => {
                        for k in &g.keys {
                            self.checks.insert(k.clone(), false); // 하나를 켜면 나머지는 꺼진다
                        }
                        self.checks.insert(key, now);
                    }
                    None => {
                        self.checks.insert(key, now);
                    }
                }
                if self.sync_search_button() {
                    self.place(true); // 버튼 글자 길이가 달라 다시 배치
                } else {
                    unsafe { InvalidateRect(self.hwnd, null(), 0) };
                }
            }
            Kind::Button { action: Some(action), .. } => {
                let action = match action {
                    Action::Search(_) => {
                        let chosen = self.chosen();
                        // 연타로 검색이 여러 번 나가지 않게 버튼을 끄고 '검색 중...'을 붙인다
                        for line in self.content.iter_mut() {
                            if let Line::Buttons(b) = line {
                                b.clear();
                            }
                        }
                        self.content.push(Line::Text("검색 중...".into(), Font::Sm, DIM));
                        self.place(true);
                        Action::Search(chosen)
                    }
                    Action::ApplySettings(_) => {
                        let chosen = self.chosen();
                        self.hide();
                        Action::ApplySettings(chosen)
                    }
                    Action::OpenUrl(url) => {
                        // 브라우저가 앞으로 나온다 — 결과 창이 그 위에 남아 있을 이유가 없다
                        self.hide();
                        Action::OpenUrl(url)
                    }
                    Action::OpenQuery(_) => {
                        // 대조 실패면 이 창에 알려야 해서 바로 닫지 않는다 — 메인이 연 뒤에 닫는다
                        let chosen = self.chosen();
                        Action::OpenQuery(chosen)
                    }
                    a @ (Action::RememberDir(..) | Action::RememberBase(..) | Action::RememberDps(..)) => a, // 버튼에 달리지 않는다
                    a @ Action::SearchUnique(_) => a, // 버튼에 달리지 않는다 (위에서 처리)
                    a @ Action::PriceHour(_) => a, // 메인이 그 시간 시세를 내서 이 자리에 다시 띄운다
                };
                self.pending.push(action);
            }
            _ => {}
        }
    }

    // ---------------- 그리기 ----------------

    /// 시험: 지금 내용을 메모리 DC에 n번 그려 한 번 평균 시간(ms)
    #[cfg(test)]
    pub(crate) fn bench_paint(&self, n: usize) -> f64 {
        let (w, h) = self.size;
        unsafe {
            let screen = GetDC(null_mut());
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp as _);
            let t = std::time::Instant::now();
            for _ in 0..n {
                self.paint(mem);
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            ReleaseDC(null_mut(), screen);
            ms
        }
    }

    fn paint(&self, hdc: HDC) {
        self.paint_items(hdc, &self.items, self.size, GOLD);
    }

    fn pick_paint(&self, hdc: HDC) {
        self.paint_items(hdc, &self.pick_items, self.pick_size, BOX_LINE);
    }

    fn detail_paint(&self, hdc: HDC) {
        self.paint_items(hdc, &self.detail_items, self.detail_size, GOLD);
    }

    fn paint_items(&self, hdc: HDC, items: &[Item], size: (i32, i32), border: COLORREF) {
        let (w, h) = size;
        unsafe {
            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem, bmp as _);
            let fill = |r: &RECT, c: COLORREF| {
                let b = CreateSolidBrush(c);
                FillRect(mem, r, b);
                DeleteObject(b as _);
            };
            let frame = |r: &RECT, c: COLORREF| {
                let b = CreateSolidBrush(c);
                FrameRect(mem, r, b);
                DeleteObject(b as _);
            };
            fill(&rect(0, 0, w, h), BG);
            if !self.dwm_round {
                frame(&rect(0, 0, w, h), border); // 1px 테두리 (Windows가 둥근 테두리를 못 그릴 때)
            }
            SetBkMode(mem, TRANSPARENT as i32);
            let gdi_text = |t: &str, r: &RECT, font: Font, color: COLORREF, flags: u32| {
                SelectObject(mem, self.fonts[&font] as _);
                SetTextColor(mem, color);
                let wt = wide(t);
                let mut rr = *r;
                DrawTextW(mem, wt.as_ptr(), -1, &mut rr, flags | DT_NOPREFIX);
            };
            // DirectWrite가 있으면 글자는 모아 뒀다가 상자·선을 다 그린 뒤 한 번에 얹는다
            let queued: std::cell::RefCell<Vec<(String, RECT, Font, COLORREF, u32)>> = std::cell::RefCell::new(Vec::new());
            let text = |t: &str, r: &RECT, font: Font, color: COLORREF, flags: u32| {
                if self.dw.is_some() {
                    queued.borrow_mut().push((t.to_string(), *r, font, color, flags));
                } else {
                    gdi_text(t, r, font, color, flags);
                }
            };
            for it in items {
                let r = &it.rect;
                match &it.kind {
                    Kind::Text { text: t, font, color, wrap } => {
                        text(t, r, *font, *color, if *wrap { DT_WORDBREAK } else { 0 });
                    }
                    Kind::Band { even, box_lr, box_h, segs, plain, box_if } => {
                        let pp = |v: f64| px(v * self.margin(), self.dpi);
                        if !*plain {
                            let hot = self.hover.is_some_and(|h| self.hover_rows.iter().any(|&(t, _, i)| i == h && t == r.top));
                            fill(r, if hot { BAND_HOVER } else if *even { BAND_EVEN } else { BAND_ODD });
                        }
                        let show_box = box_if.as_ref().is_none_or(|k| self.checks.get(k).copied().unwrap_or(false));
                        if let (Some((l, rr)), true) = (box_lr, show_box) {
                            let top = (r.top + r.bottom) / 2 - box_h / 2;
                            let b = rect(*l, top, *rr, top + box_h);
                            round_rect(mem, b, pp(4.0) as f32, if *even { LBOX_EVEN } else { LBOX_ODD }, None);
                        }
                        let cy = (r.top + r.bottom) / 2;
                        let right = r.right - pp(10.0); // 내용 오른쪽 끝
                        for pl in segs {
                            let x = if pl.from_right { right - pl.x } else { pl.x };
                            let top = cy - pl.h / 2;
                            match &pl.seg {
                                Seg::Text(t, f, c) => text(t, &rect(x, top, x + pl.w + 4, top + pl.h + 2), *f, *c, 0),
                                // 줄여 두지 못했으면(파일이 깨졌을 때) 빈칸
                                Seg::Icon(..) => {
                                    if let Some(p) = &pl.prep {
                                        crate::icons::draw(mem as _, p, x, top);
                                    }
                                }
                                Seg::Gap(_) => {}
                            }
                        }
                    }
                    Kind::Icon(p) => crate::icons::draw(mem as _, p, r.left, r.top),
                    Kind::PickCell(i) => {
                        if self.hover == Some(*i) {
                            round_rect(mem, *r, px(4.0 * self.margin(), self.dpi) as f32, BAND_HOVER, None);
                        }
                    }
                    Kind::DpsChip { segs, .. } => {
                        // 바탕·테두리 없이 글과 ▾만 (누를 수 있는 자리는 그대로)
                        let pp = |v: f64| px(v * self.margin(), self.dpi);
                        let cy = (r.top + r.bottom) / 2;
                        for pl in segs {
                            let x = r.left + pp(6.0) + pl.x;
                            let top = cy - pl.h / 2;
                            if let Seg::Text(t, f, c) = &pl.seg {
                                text(t, &rect(x, top, x + pl.w + 4, top + pl.h + 2), *f, *c, 0);
                            }
                        }
                    }
                    Kind::DpsPick { bit, text: t, color, num } => {
                        // 켠 유형은 줄 바탕을 깔고 유형 색·밝은 수, 끈 유형은 바탕 없이 흐리게
                        let on = self.dps_pick.unwrap_or(crate::search::DMG_ALL) & (1 << bit) != 0;
                        let pp = |v: f64| px(v * self.margin(), self.dpi);
                        if on {
                            round_rect(mem, *r, pp(4.0) as f32, LBOX_ODD, None);
                        }
                        let line_h = self.check_line_h;
                        let ty = r.top + (r.bottom - r.top - line_h) / 2; // 글 줄 위 끝 (칸 가운데)
                        let tr = rect(r.left + pp(8.0), ty, r.right - pp(8.0), ty + line_h + 2);
                        text(t, &tr, Font::Sm, if on { *color } else { DIM }, 0);
                        text(num, &tr, Font::Sm, if on { FG } else { DIM }, DT_RIGHT);
                    }
                    Kind::Divider => fill(&rect(r.left, r.top, r.right, r.top + 1), DIVIDER),
                    Kind::Check { key, text: t, color } => {
                        let on = self.checks.get(key).copied().unwrap_or(false);
                        // 상자는 첫 줄 옆에 (여러 줄 옵션도 상자 크기·위치가 한 줄짜리와 같다)
                        let line_h = self.check_line_h;
                        let bs = (line_h as f64 * 0.75).round() as i32;
                        let by = r.top + (line_h - bs) / 2 + 1;
                        let b = rect(r.left, by, r.left + bs, by + bs);
                        // 고를 수 없는 줄은 상자 테두리도 흐리게 (비활성)
                        let line = if self.blocked.contains(key) { DIVIDER } else { BOX_LINE };
                        round_rect(mem, b, px(2.5 * self.margin(), self.dpi) as f32, BOX, Some((line, false)));
                        if on {
                            // 체크 표시 — 그 줄의 글자색으로 (분열·인챈트 옵션은 그 색), 부드러운 선
                            let (l, t, s) = (b.left as f32, b.top as f32, bs as f32);
                            let pts = [(l + s * 0.24, t + s * 0.52), (l + s * 0.43, t + s * 0.70), (l + s * 0.78, t + s * 0.30)];
                            smooth_lines(mem, &pts, *color, (s / 5.5).max(2.0));
                        }
                        let tr = rect(r.left + bs + px(5.0 * self.margin(), self.dpi), r.top, r.right, r.bottom);
                        text(t, &tr, Font::Sm, *color, 0);
                    }
                    Kind::Stepper { key, unit, min, max, arrow_w, .. } => {
                        let v = self.nums.get(key).copied().unwrap_or(*min);
                        let aw = *arrow_w;
                        let gap = px(3.0 * self.margin(), self.dpi);
                        let rad = px(2.5 * self.margin(), self.dpi) as f32;
                        let ay = r.top + (self.check_line_h - aw) / 2 + 1;
                        let down = rect(r.right - aw, ay, r.right, ay + aw);
                        let up = rect(down.left - gap - aw, ay, down.left - gap, ay + aw);
                        // 수 상자: 화살표 상자와 같은 높이, 글은 오른쪽 정렬
                        let nb = rect(r.left, ay, up.left - gap, ay + aw);
                        round_rect(mem, nb, rad, BOX, Some((BOX_LINE, false)));
                        let nr = rect(nb.left, r.top, nb.right - px(5.0 * self.margin(), self.dpi), r.bottom);
                        text(&format!("{v} {unit}"), &nr, Font::Sm, if v == 0 { DIM } else { GOLD }, DT_RIGHT);
                        // 화살표 — 끝에 닿은 쪽은 흐리게
                        for (b, is_up) in [(up, true), (down, false)] {
                            let at_end = if is_up { v >= *max } else { v <= *min };
                            round_rect(mem, b, rad, BOX, Some((if at_end { DIVIDER } else { BOX_LINE }, false)));
                            let (l, t, s) = (b.left as f32, b.top as f32, aw as f32);
                            let (cx, wid, hw) = (l + s / 2.0, (s / 7.0).max(1.6), s * 0.24);
                            let (top, bot) = (t + s * 0.22, t + s * 0.78);
                            let col = if at_end { DIM } else { FG };
                            if is_up {
                                smooth_lines(mem, &[(cx, bot), (cx, top)], col, wid);
                                smooth_lines(mem, &[(cx - hw, top + hw), (cx, top), (cx + hw, top + hw)], col, wid);
                            } else {
                                smooth_lines(mem, &[(cx, top), (cx, bot)], col, wid);
                                smooth_lines(mem, &[(cx - hw, bot - hw), (cx, bot), (cx + hw, bot - hw)], col, wid);
                            }
                        }
                    }
                    Kind::Cond { key, nums, nums_now, arrow_w, .. } => {
                        if !self.checks.get(key).copied().unwrap_or(false) {
                            continue; // 체크하지 않은 줄엔 조건 칸이 없다
                        }
                        let d = self.dirs.get(key).copied().unwrap_or(crate::search::Dir::Any);
                        let aw = *arrow_w;
                        let ay = r.top + (self.check_line_h - aw) / 2 + 1;
                        let b = rect(r.right - aw, ay, r.right, ay + aw);
                        // 둥근 상자 — 값 없음은 점선, 수는 감춘다
                        let any = d == crate::search::Dir::Any;
                        round_rect(mem, b, px(2.5 * self.margin(), self.dpi) as f32, BOX, Some((BOX_LINE, any)));
                        if !any {
                            let nr = rect(r.left, r.top, b.left - px(3.0 * self.margin(), self.dpi), r.bottom);
                            // 지금 방향·기준값으로 검색할 때 실제로 거는 수 — 그 수가 현재 수치 기준의 수와 같으면 금색.
                            // 색은 줄의 기준값이 아니라 이 방향에서 실제로 거는 수로 정한다: '+10(10-14)'는 같은 계층
                            // 기준이어도 ↑에선 10(= 현재 수치, 금색), ↓에선 14(파란 회색). 고유 아이템은 늘 금색
                            let now = self.bases.get(key).copied().unwrap_or(false);
                            let up = d == crate::search::Dir::Up;
                            let pick = |ns: &(String, String)| if up { ns.0.clone() } else { ns.1.clone() };
                            let num = pick(if now { nums_now } else { nums });
                            let gold = num == pick(nums_now);
                            text(&num, &nr, Font::Sm, if gold { GOLD } else { CRITERIA }, DT_RIGHT);
                        }
                        // 화살표 — 글꼴 글자 대신 상자 크기에 맞춘 선 (줄기 + 머리), 값 없음은 가로줄
                        let (l, t, s) = (b.left as f32, b.top as f32, aw as f32);
                        let (cx, cy) = (l + s / 2.0, t + s / 2.0);
                        let (wid, hw) = ((s / 7.0).max(1.6), s * 0.24);
                        let (top, bot) = (t + s * 0.22, t + s * 0.78);
                        match d {
                            crate::search::Dir::Up => {
                                smooth_lines(mem, &[(cx, bot), (cx, top)], FG, wid);
                                smooth_lines(mem, &[(cx - hw, top + hw), (cx, top), (cx + hw, top + hw)], FG, wid);
                            }
                            crate::search::Dir::Down => {
                                smooth_lines(mem, &[(cx, top), (cx, bot)], FG, wid);
                                smooth_lines(mem, &[(cx - hw, bot - hw), (cx, bot), (cx + hw, bot - hw)], FG, wid);
                            }
                            crate::search::Dir::Any => smooth_lines(mem, &[(cx - hw, cy), (cx + hw, cy)], DIM, wid),
                        }
                    }
                    Kind::Button { text: t, pad, action, .. } => {
                        round_rect(mem, *r, px(4.0 * self.margin(), self.dpi) as f32, BTN_PLAIN, None);
                        let tr = rect(r.left + *pad, r.top + px(3.0 * self.margin(), self.dpi), r.right, r.bottom);
                        let color = if action.is_none() { DIM } else { FG };
                        text(t, &tr, Font::Sm, color, 0);
                    }
                }
            }
            if let Some(dw) = &self.dw {
                let q = queued.borrow();
                let draws: Vec<crate::dwtext::Draw> = q
                    .iter()
                    .map(|(t, r, font, color, flags)| {
                        let (size, bold) = self.font_px(*font);
                        crate::dwtext::Draw {
                            text: t.clone(),
                            rect: (r.left, r.top, r.right, r.bottom),
                            size,
                            bold,
                            color: *color,
                            right: flags & DT_RIGHT != 0,
                            wrap: flags & DT_WORDBREAK != 0,
                        }
                    })
                    .collect();
                if !dw.draw(mem as _, w, h, &draws) {
                    for (t, r, font, color, flags) in q.iter() {
                        gdi_text(t, r, *font, *color, *flags); // 못 그렸으면 GDI로
                    }
                }
            }
            BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old_bmp);
            DeleteObject(bmp as _);
            DeleteDC(mem);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // 눌러도 활성화하지 않는다 — 게임이 앞에 남아야 다음 아이템을 읽는다
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => return 1, // 배경은 paint가 한 번에 칠한다 (깜빡임 방지)
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with(|o| o.paint(hdc));
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_TIMER if wparam == TIMER_WATCH => {
            with(|o| o.watch());
            return 0;
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
            let has = with(|o| {
                o.click(x, y);
                !o.pending.is_empty()
            })
            .unwrap_or(false);
            if has {
                // 처리는 메인이 (오버레이를 빌린 채로 메인 코드를 부르지 않게)
                if let Some(main) = crate::main_window() {
                    PostMessageW(main, WM_APP_UI, 0, 0);
                }
            }
            return 0;
        }
        // 게임 커서를 그대로 쓴다: 보조 버튼을 누른 순간(커서가 게임 위) 기억해 둔 커서로 지정.
        // 아무것도 지정하지 않으면 Windows가 남겨 둔 아무 커서(대기 동그라미 등)가 나오고,
        // 화살표로 지정하면 결과 창 위에서만 바탕화면 커서가 튀어나와 어색하다.
        // 게임이 커서를 숨기고 직접 그리는 경우엔 따라 할 수 없어 기본 화살표.
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => {
            let c = GAME_CURSOR.load(Ordering::Relaxed);
            SetCursor(if c.is_null() { LoadCursorW(null_mut(), IDC_ARROW) } else { c });
            return 1;
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
            with(|o| o.hover_at(x, y));
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// 매물 정보 창: 그리기만 (닫는 건 본 창이 — 마우스가 매물 줄을 벗어나면)
unsafe extern "system" fn detail_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // 마우스는 밑의 본 창으로 — 고유 이름 창이 아래 그림을 덮어도 그 그림으로 옮겨 갈 수 있게
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with(|o| o.detail_paint(hdc));
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => {
            let c = GAME_CURSOR.load(Ordering::Relaxed);
            SetCursor(if c.is_null() { LoadCursorW(null_mut(), IDC_ARROW) } else { c });
            return 1;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// 피해 유형 고르기 창: 그리기·누르기만 (커서가 나갔는지는 본 창의 watch가 함께 본다)
unsafe extern "system" fn pick_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with(|o| o.pick_paint(hdc));
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
            let has = with(|o| {
                o.pick_click(x, y);
                !o.pending.is_empty()
            })
            .unwrap_or(false);
            if has {
                if let Some(main) = crate::main_window() {
                    PostMessageW(main, WM_APP_UI, 0, 0);
                }
            }
            return 0;
        }
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => {
            let c = GAME_CURSOR.load(Ordering::Relaxed);
            SetCursor(if c.is_null() { LoadCursorW(null_mut(), IDC_ARROW) } else { c });
            return 1;
        }
        WM_MOUSEMOVE => return 0,
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// 화면에 띄우지 않고 메모리에만 그려 BMP로 남기는 시험 (사용자가 쓰는 화면을 건드리지 않는다).
/// `OVERLAY_SHOT_DIR=폴더 cargo test --release overlay_render -- --ignored`
#[cfg(test)]
mod league_grid_test {
    use super::*;

    /// 매물 정보 창: 가장 넓은 것이 들어가는 쪽 하나로
    #[test]
    fn detail_side() {
        assert!(!detail_left(500, 500, 300));
        assert!(detail_left(500, 250, 300)); // 좁은 매물은 오른쪽에 들어가도 왼쪽
        assert!(!detail_left(250, 500, 300));
        assert!(detail_left(280, 250, 300)); // 둘 다 모자라면 넓은 쪽
        assert!(!detail_left(200, 250, 300));
    }

    /// 일반 리그 윗줄, 하드코어 아랫줄 (2개씩), 'Hardcore X' → 'HC X', 표시 이름이 다르면 '(id)'
    #[test]
    fn league_rows_split() {
        let l = |id: &str, label: &str| (id.to_string(), label.to_string());
        let rows = league_rows(&[
            l("Forbidden Rites", "Forbidden Rites"),
            l("Hardcore Forbidden Rites", "Hardcore Forbidden Rites"),
            l("Standard", "Standard"),
            l("Hardcore", "Hardcore"),
            l("Event", "이벤트"),
        ]);
        let text: Vec<Vec<&str>> = rows.iter().map(|r| r.iter().map(|e| e.1.as_str()).collect()).collect();
        assert_eq!(text, vec![vec!["Forbidden Rites", "Standard"], vec!["이벤트  (Event)"], vec!["HC Forbidden Rites", "Hardcore"]]);
        assert_eq!(rows[2][0].0, "league:Hardcore Forbidden Rites");
    }
}

#[cfg(test)]
mod render_test {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{GetDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};

    fn save_bmp(o: &Overlay, path: &std::path::Path) {
        let (w, h) = o.size;
        unsafe {
            let screen = GetDC(null_mut());
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp as _);
            o.paint(mem);
            SelectObject(mem, old);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // 위에서 아래로
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mem, bmp, 0, h as u32, pixels.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            ReleaseDC(null_mut(), screen);
            // BMP 파일: 파일 머리(14) + 정보 머리(40) + 픽셀
            let mut f = Vec::new();
            let size = 54 + pixels.len() as u32;
            f.extend_from_slice(b"BM");
            f.extend_from_slice(&size.to_le_bytes());
            f.extend_from_slice(&[0, 0, 0, 0]);
            f.extend_from_slice(&54u32.to_le_bytes());
            f.extend_from_slice(&40u32.to_le_bytes());
            f.extend_from_slice(&w.to_le_bytes());
            f.extend_from_slice(&(-h).to_le_bytes());
            f.extend_from_slice(&1u16.to_le_bytes());
            f.extend_from_slice(&32u16.to_le_bytes());
            f.extend_from_slice(&[0u8; 24]);
            f.extend_from_slice(&pixels);
            std::fs::write(path, f).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn overlay_render() {
        let Ok(dir) = std::env::var("OVERLAY_SHOT_DIR") else { return };
        assert!(Overlay::create(1.0));
        with(|o| {
            o.content = vec![
                Line::Text("죄인 삼각모".into(), Font::Title, GOLD),
                Line::Radio {
                    entries: vec![("base".into(), "베이스".into(), false), ("cat".into(), "투구".into(), true), ("hand".into(), "모든 방어구".into(), false)],
                    required: false,
                },
                Line::Check { key: "ilvl".into(), text: "아이템 레벨 84+".into(), on: false, color: FG },
                Line::Divider,
                Line::Text("아이템 옵션".into(), Font::Sm, DIM),
                Line::Check {
                    key: "mod:0".into(),
                    text: "5초마다 번갈아 적용:\n명중으로 받는 피해 15% 증폭\n받는 지속 피해 15% 증폭".into(),
                    on: true,
                    color: FG,
                },
                Line::Check { key: "mod:1".into(), text: "화염 저항 +32%".into(), on: true, color: FG },
                Line::Check { key: "fmod:0".into(), text: "최대 생명력 +45 (분열)".into(), on: true, color: FRACTURED },
                Line::Check { key: "mod:2".into(), text: "꺼진 옵션".into(), on: false, color: FG },
                Line::Buttons(vec![("검색".into(), Some(Action::Search(BTreeSet::new())), true)]),
            ];
            o.checks.clear();
            o.layout();
            save_bmp(o, &std::path::Path::new(&dir).join("overlay_options.bmp"));
            for s in [1.3] {
                o.scale = s;
                o.build_fonts();
                o.layout();
                save_bmp(o, &std::path::Path::new(&dir).join("overlay_options_big.bmp"));
            }
            // 용병 소환장: 스킬 줄 아래 보조 줄
            o.scale = 1.0;
            o.build_fonts();
            o.content = vec![
                Line::Text("용병 소환장".into(), Font::Title, GOLD),
                Line::Radio {
                    entries: vec![("base".into(), "빌드: 역학술사".into(), true), ("cat".into(), "모든 용병 소환장".into(), false)],
                    required: false,
                },
                Line::Check { key: "ilvl".into(), text: "용병 레벨 83+".into(), on: false, color: FG },
                Line::Divider,
                Line::Text("용병 스킬".into(), Font::Sm, DIM),
                Line::Check { key: "merc:0".into(), text: "원소 약화".into(), on: true, color: FG },
                Line::Check { key: "merc:1".into(), text: "└ 상위 효과 범위 증가 (등급: 3)".into(), on: false, color: CRITERIA },
                Line::Check { key: "merc:2".into(), text: "└ 상위 시전 속도 증가 (등급: 3)".into(), on: true, color: CRITERIA },
                Line::Check { key: "merc:3".into(), text: "화염 벽".into(), on: false, color: FG },
                Line::Check { key: "merc:4".into(), text: "└ 시전 속도 증가 (등급: 2)".into(), on: false, color: CRITERIA },
                Line::Buttons(vec![("검색".into(), Some(Action::Search(BTreeSet::new())), true)]),
            ];
            o.checks.clear();
            o.layout();
            save_bmp(o, &std::path::Path::new(&dir).join("overlay_warrant.bmp"));
            // 보조 젬을 고른 스킬이 둘 이상이면 [검색] → [브라우저에서 열기], 하나로 돌리면 원래대로.
            // 스킬 줄(merc:0, merc:3)은 그룹을 만들지 않으니 목록에 없다 (merc_group_keys)
            o.merc_groups = [("merc:1", 0), ("merc:2", 0), ("merc:4", 1)].iter().map(|(k, g)| (k.to_string(), *g)).collect();
            assert!(!o.sync_search_button(), "한 그룹만 골랐으면 그대로 [검색]");
            o.checks.insert("merc:3".into(), true);
            assert!(!o.sync_search_button(), "보조 없이 스킬만 더 고르면 그룹이 아니다");
            o.checks.insert("merc:4".into(), true);
            assert!(o.sync_search_button());
            o.layout();
            save_bmp(o, &std::path::Path::new(&dir).join("overlay_warrant_browser.bmp"));
            assert!(o.content.iter().any(|l| matches!(l, Line::Buttons(b) if matches!(b[0].1, Some(Action::OpenQuery(_))))));
            o.checks.insert("merc:4".into(), false);
            assert!(o.sync_search_button());
            assert!(o.content.iter().any(|l| matches!(l, Line::Buttons(b) if matches!(b[0].1, Some(Action::Search(_))))));
            // 가중 합계 유사 옵션도 로그인 없이는 검색이 안 된다 → 고르면 [브라우저에서 열기]
            let w = format!("pseudo:{}", crate::pseudo::RULES.iter().position(|r| r.weighted).unwrap());
            o.checks.insert(w.clone(), true);
            assert!(o.sync_search_button());
            assert!(o.content.iter().any(|l| matches!(l, Line::Buttons(b) if matches!(b[0].1, Some(Action::OpenQuery(_))))));
            o.checks.insert(w, false);
            assert!(o.sync_search_button());
        });
    }

    /// 옵션 줄의 조건 칸(수 + 화살표): 체크한 줄에만, 누르면 ↑ → ↓ → –
    /// 검색 결과 창: 매물 띠 + 화폐 그림. ICON_DIR에 클라이언트에서 꺼낸 DDS가 p1/·p2/로 있으면 그림까지
    /// `OVERLAY_SHOT_DIR=… ICON_DIR=… cargo test --release overlay_results_render -- --ignored`
    #[test]
    #[ignore]
    fn overlay_results_render() {
        use crate::search::{Listing, SearchResult};
        use crate::watcher::Game;
        let Ok(dir) = std::env::var("OVERLAY_SHOT_DIR") else { return };
        if let Ok(icons) = std::env::var("ICON_DIR") {
            for (g, sub) in [(Game::Poe1, "p1"), (Game::Poe2, "p2")] {
                for (c, f) in [("chaos", "currencyrerollrare"), ("divine", "currencymodvalues"), ("exalted", "currencyaddmodtorare")] {
                    crate::icons::install_for_test(g, c, &std::path::Path::new(&icons).join(sub).join(format!("{f}.dds")));
                }
            }
        }
        assert!(Overlay::create(1.0));
        let listing = |amount: f64, cur: &str, name: &str, pivot: Option<f64>, game: Game| Listing {
            amount,
            currency: cur.into(),
            indexed: "2026-12-01T05:00:00Z".into(),
            type_line: String::new(),
            pivot_amount: pivot,
            pivot_ko: crate::exchange::unit_ko(game),
            pivot_cur: crate::exchange::pivot_id(game),
            currency_name: name.into(),
            detail: None,
        };
        for (game, cur, name, pv, file) in [
            (Game::Poe1, "chaos", "카오스 오브", 312.0, "results_poe1.bmp"),
            (Game::Poe2, "exalted", "엑잘티드 오브", 85.0, "results_poe2.bmp"),
        ] {
            let r = SearchResult {
                ninja: None,
                game,
                label: "죄인 삼각모".into(),
                league: "Standard".into(),
                total: 128,
                listings: vec![
                    listing(3.0, cur, name, Some(3.0), game),
                    listing(4.0, cur, name, Some(4.0), game),
                    listing(5.0, cur, name, Some(5.0), game),
                    listing(1.0, "divine", "신성한 오브", Some(pv), game),
                    listing(2.5, "alch", "연금술의 오브", None, game), // 그림 없는 화폐 → 이름만
                ],
                web_url: "https://example.invalid".into(),
                note: String::new(),
                status_text: "온라인".into(),
                criteria: vec!["최대 생명력 +80 이상".into(), "화염 저항 +35% 이상".into()],
            };
            with(|o| {
                o.show_results(&r);
                o.hide();
                save_bmp(o, &std::path::Path::new(&dir).join(file));
                // 띠는 창 테두리 안쪽 끝에서 끝까지
                let bands: Vec<&Item> = o.items.iter().filter(|it| matches!(it.kind, Kind::Band { .. })).collect();
                assert_eq!(bands.len(), 5);
                assert!(bands.iter().all(|b| b.rect.left == 1 && b.rect.right == o.size.0 - 1));
            });
        }
    }

    /// 시세 창: 제목 그림 + 가격 띠 + 정보 띠 (보통 · 1보다 싼 것 · 기준 화폐 자체 · poe.ninja)
    /// `OVERLAY_SHOT_DIR=… ICON_DIR=… cargo test --release overlay_price_render -- --ignored`
    #[test]
    #[ignore]
    fn overlay_price_render() {
        use crate::engine::{InfoVal, Money, PriceView};
        use crate::watcher::Game;
        let Ok(dir) = std::env::var("OVERLAY_SHOT_DIR") else { return };
        if let Ok(icons) = std::env::var("ICON_DIR") {
            for (g, sub) in [(Game::Poe1, "p1"), (Game::Poe2, "p2")] {
                for (c, f) in [
                    ("chaos", "currencyrerollrare"),
                    ("divine", "currencymodvalues"),
                    ("exalted", "currencyaddmodtorare"),
                    ("alch", "currencyupgradetorare"),
                ] {
                    crate::icons::install_for_test(g, c, &std::path::Path::new(&icons).join(sub).join(format!("{f}.dds")));
                }
            }
        }
        assert!(Overlay::create(1.0));
        let money = |a: &str, c: &str, n: &str| Money { amount: a.into(), cur: c.into(), name: n.into() };
        for (game, unit, unit_name, item, title, file) in [
            (Game::Poe1, "chaos", "카오스 오브", "exalted", "엑잘티드 오브", "price_poe1"),
            (Game::Poe2, "exalted", "엑잘티드 오브", "chaos", "카오스 오브", "price_poe2"),
        ] {
            let cases = [
                (
                    title,
                    "인게임 교환소",
                    PriceView {
                        item: Some(item.into()),
                        rows: vec![(money("1", item, title), money("14.5", unit, unit_name))],
                        info: vec![("체결".into(), InfoVal::TextMoney("2시간 전 · 1,240개".into(), money("17,980", unit, "")))],
                        stack: None,
                        row_alt: None,
                        nav: None,
                        count: None,
                    },
                ),
                (
                    "연금술의 오브",
                    "인게임 교환소",
                    PriceView {
                        item: Some("alch".into()),
                        rows: vec![
                            (money("1", "alch", "연금술의 오브"), money("0.25", unit, unit_name)),
                            (money("4", "alch", "연금술의 오브"), money("1", unit, unit_name)),
                        ],
                        info: vec![("체결".into(), InfoVal::TextMoney("1시간 전 · 18,300개".into(), money("14,575", unit, "")))],
                        stack: None,
                        row_alt: None,
                        nav: None,
                        count: None,
                    },
                ),
                (
                    if game == Game::Poe1 { "카오스 오브" } else { "엑잘티드 오브" },
                    "교환 시세(집계)",
                    PriceView {
                        item: Some(unit.into()),
                        rows: vec![(money("1", "divine", "신성한 오브"), money("831", unit, unit_name))],
                        info: vec![
                            ("거래 규모".into(), InfoVal::Money(money("79,851", if game == Game::Poe1 { "chaos" } else { "divine" }, ""))),
                        ],
                        stack: None,
                        row_alt: None,
                        nav: None,
                        count: None,
                    },
                ),
            ];
            for (i, (t, status, view)) in cases.iter().enumerate() {
                with(|o| {
                    o.show_price((100, 100), game, t, "Standard", status, &[], view);
                    o.hide();
                    save_bmp(o, &std::path::Path::new(&dir).join(format!("{file}_{i}.bmp")));
                    assert!(o.items.iter().any(|it| matches!(it.kind, Kind::Band { .. })));
                });
            }
        }
    }

    /// 화면에 실제로 띄워 화면째 찍는다 — Windows(DWM)가 그리는 둥근 모서리·테두리까지 (창이 잠깐 나타난다)
    /// `SCREEN_SHOT_DIR=… ICON_DIR=… cargo test --release overlay_screen_capture -- --ignored`
    #[test]
    #[ignore]
    fn overlay_screen_capture() {
        use crate::engine::{InfoVal, Money, PriceView};
        use crate::watcher::Game;
        let Ok(dir) = std::env::var("SCREEN_SHOT_DIR") else { return };
        if let Ok(icons) = std::env::var("ICON_DIR") {
            for (c, f) in [
                ("chaos", "currencyrerollrare"),
                ("divine", "currencymodvalues"),
                ("exalted", "currencyaddmodtorare"),
                ("alch", "currencyupgradetorare"),
            ] {
                crate::icons::install_for_test(Game::Poe1, c, &std::path::Path::new(&icons).join("p1").join(format!("{f}.dds")));
            }
        }
        assert!(Overlay::create(1.0));
        let money = |a: &str, c: &str, n: &str| Money { amount: a.into(), cur: c.into(), name: n.into() };
        let me = |a: &str, c: &str, n: &str| money(a, c, n);
        let chaos = |a: &str| money(a, "chaos", "카오스 오브");
        let cases = [
            (
                "엑잘티드 오브",
                PriceView {
                    item: Some("exalted".into()),
                    rows: vec![(me("1", "exalted", "엑잘티드 오브"), chaos("1.25"))],
                    info: vec![
                        ("체결".into(), InfoVal::TextMoney("1시간 전 · 62,513개".into(), money("78,404", "chaos", ""))),
                    ],
                    stack: Some(("×400".into(), money("2.40", "divine", ""))),
                    row_alt: None,
                    nav: Some((0, true)),
                    count: None,
                },
            ),
            (
                "연금술의 오브",
                PriceView {
                    item: Some("alch".into()),
                    rows: vec![(me("8.66", "alch", "연금술의 오브"), chaos("1"))],
                    info: vec![
                        ("체결".into(), InfoVal::TextMoney("1시간 전 · 41,200개".into(), money("4,757", "chaos", ""))),
                    ],
                    stack: Some(("×40".into(), chaos("4.60"))),
                    row_alt: None,
                    nav: Some((3, false)),
                    count: None,
                },
            ),
            (
                "카오스 오브",
                PriceView {
                    item: Some("chaos".into()),
                    rows: vec![(me("180.35", "chaos", "카오스 오브"), money("1", "divine", "신성한 오브"))],
                    info: vec![("체결".into(), InfoVal::TextMoney("1시간 전 · 72,892개".into(), chaos("13,146,077")))],
                    stack: Some(("×1,523".into(), money("8.44", "divine", ""))),
                    row_alt: None,
                    nav: Some((2, true)),
                    count: None,
                },
            ),
        ];
        for (i, (t, view)) in cases.iter().enumerate() {
            let hwnd = with(|o| {
                o.show_price((300, 300), Game::Poe1, t, "Covens", "인게임 교환소", &[], view);
                o.hwnd
            })
            .unwrap();
            screen_shot(hwnd, &std::path::Path::new(&dir).join(format!("screen_{i}.bmp")));
            with(|o| o.hide());
        }
    }

    /// 유닉스 초 → '2026-12-07T01:23:45Z' (거래소 매물의 indexed 형식)
    fn iso_utc(t: i64) -> String {
        let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
        // 1970-01-01부터 일 수 → 날짜 (Howard Hinnant civil_from_days)
        let z = days + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
    }

    /// 화면 확인의 기본 시험 — 실제 앱 흐름 그대로 찍는다 (2026-12-07 사용자: 'UI 테스트는 이걸로').
    /// 실제 캐시 → 엔진 → 실제 파서 → main::show_answer / 설정 창 → 화면째 찍기, 글자 배율별.
    /// 장비는 옵션 창의 [검색] 버튼을 눌러 → Engine::trade_search → main::show_searched (검색 결과 창)까지.
    /// 통신은 하지 않는다: Http를 재생 모드로 만들어 거래소 검색·매물·리그 목록에는 거래소 형식의 응답을 주고,
    /// 그 밖의 요청(집계·poe.ninja …)은 '재생 응답 없음' 오류 → 앱이 통신 실패 때처럼 캐시를 쓴다.
    /// 쿼리 만들기·응답 읽기·환산·결과 창은 모두 원래 코드. 손으로 짠 줄(Line)로 찍으면 실제 창과 달라진다.
    ///
    /// `SCREEN_SHOT_DIR=… cargo test --profile fast ui_real -- --ignored --nocapture`
    /// - 캐시: CACHE_DIR (없으면 dist/PoeMarket의 *.json을 임시 폴더로 복사해서 — 실제 앱 데이터는 건드리지 않는다)
    /// - 그림: ICONS_DIR (없으면 dist/PoeMarket/icons, 읽기만)
    /// - '지금': 게임마다 그 캐시의 마지막 집계 시각 + 1.5시간 (캐시가 지난 것이어도 시세가 나오게)
    /// - 리그: 캐시의 마지막 집계 리그. SCALES=0.7,1.0,2.0 (기본), UI_ITEMS=폴더 (poe1_*.txt / poe2_*.txt 아이템 문구 더하기), UI_CFG_ON=키,키 (그 설정을 켜고)
    /// 파일: ui_{poe1|poe2}_{이름}_{배율}.bmp (장비는 옵션을 다 고른 ..._{이름}_checked_{배율}.bmp와
    /// 검색 결과 ..._{이름}_result_{배율}.bmp도), 매물은 아래 LISTINGS
    #[test]
    #[ignore]
    fn ui_real() {
        use crate::watcher::Game;
        use std::path::{Path, PathBuf};
        let Ok(dir) = std::env::var("SCREEN_SHOT_DIR") else { return };
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist").join("PoeMarket");
        if std::env::var("ICONS_DIR").is_err() {
            std::env::set_var("ICONS_DIR", dist.join("icons")); // 시험 시작 때 한 번
        }
        let cache = match std::env::var("CACHE_DIR") {
            Ok(c) => PathBuf::from(c),
            Err(_) => {
                let tmp = std::env::temp_dir().join("poemarket_ui_cache");
                let _ = std::fs::create_dir_all(&tmp);
                for e in std::fs::read_dir(&dist).expect("dist/PoeMarket").flatten() {
                    if e.path().extension().is_some_and(|x| x == "json") {
                        let _ = std::fs::copy(e.path(), tmp.join(e.file_name()));
                    }
                }
                tmp
            }
        };
        let scales: Vec<f64> = std::env::var("SCALES")
            .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
            .unwrap_or_else(|_| vec![0.7, 1.0, 2.0]);
        // 게임마다 (아이템 이름표, 문구)
        let mut items: Vec<(Game, String, String)> = vec![
            (Game::Poe1, "divine".into(), "아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n신성한 오브\n--------\n중첩 개수: 7/10".into()),
            (Game::Poe1, "helm".into(), "아이템 종류: 투구\n아이템 희귀도: 희귀\n시험\n죄인 삼각모\n--------\n아이템 레벨: 84\n--------\n생명력 최대치 +45\n화염 저항 +32%".into()),
            (Game::Poe2, "exalted".into(), "아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n엑잘티드 오브\n--------\n중첩 개수: 400/5000".into()),
            (Game::Poe2, "gloves".into(), "아이템 종류: 장갑\n희귀도: 희귀\n파멸 손아귀\n사슬 장갑\n--------\n방어도: 143\n--------\n요구사항:\n레벨: 60\n--------\n아이템 레벨: 83\n--------\n생명력 최대치 +45\n화염 저항 +32%\n".into()),
        ];
        if let Ok(more) = std::env::var("UI_ITEMS") {
            for e in std::fs::read_dir(more).expect("UI_ITEMS").flatten() {
                let name = e.path().file_stem().unwrap().to_string_lossy().to_string();
                let game = if name.starts_with("poe2") { Game::Poe2 } else { Game::Poe1 };
                if let Ok(text) = std::fs::read_to_string(e.path()) {
                    items.push((game, name, text));
                }
            }
        }
        // 거래소 응답 (재생). 매물: (가격, 화폐, 몇 분 전) — 같은 가격 흐리게·화폐 환산·시간 표시가 다 나오게
        const LISTINGS: [(&str, &[(f64, &str, i64)]); 2] = [
            ("trade/", &[(3.0, "chaos", 5), (3.0, "chaos", 12), (3.0, "chaos", 95), (5.0, "chaos", 30), (1.0, "divine", 8),
                         (1.5, "divine", 180), (120.0, "chaos", 60 * 26), (2.0, "exalted", 3), (8.0, "chaos", 45), (10.0, "chaos", 600)]),
            ("trade2/", &[(2.0, "exalted", 4), (2.0, "exalted", 20), (5.0, "exalted", 70), (1.0, "chaos", 15), (1.0, "divine", 300),
                          (30.0, "exalted", 60 * 30), (3.0, "chaos", 50), (8.0, "exalted", 9), (12.0, "exalted", 130), (2.0, "divine", 1000)]),
        ];
        let leagues_of = |key: &str| -> Vec<String> {
            let d: serde_json::Map<String, serde_json::Value> =
                std::fs::read(cache.join(format!("digest_cache_{key}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let mut l: Vec<String> = d.keys().filter_map(|k| k.split('|').nth(1).map(str::to_string)).collect();
            l.sort();
            l.dedup();
            l
        };
        let league_body: [(&str, Vec<String>); 2] = [("/api/trade/", leagues_of("poe1")), ("/api/trade2/", leagues_of("poe2"))];
        let replay: crate::net::Replay = std::sync::Arc::new(move |method: &str, url: &str, _body: Option<&serde_json::Value>| {
            let json = |v: serde_json::Value| Some((200u16, v.to_string().into_bytes()));
            if url.contains("/data/leagues") {
                let (_, ls) = league_body.iter().find(|(k, _)| url.contains(k))?;
                // 거래소 목록처럼 지금 리그 + 하드코어 + 스탠다드
                let mut names: Vec<String> = ls.clone();
                for n in ls.iter().map(|l| format!("Hardcore {l}")).chain(["Standard".to_string(), "Hardcore".to_string()]) {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
                return json(serde_json::json!({"result": names.iter().map(|n| serde_json::json!({"id": n, "text": n})).collect::<Vec<_>>()}));
            }
            let (_, rows) = LISTINGS.iter().find(|(k, _)| url.contains(&format!("/api/{k}")))?;
            if method == "POST" && url.contains("/search/") {
                let ids: Vec<String> = (0..rows.len()).map(|i| format!("ui{i}")).collect();
                return json(serde_json::json!({"id": "uitest", "result": ids, "total": 128}));
            }
            if method == "GET" && url.contains("/fetch/") {
                let ids = url.split("/fetch/").nth(1)?.split('?').next()?;
                let now = crate::net::now() as i64;
                let result: Vec<serde_json::Value> = ids
                    .split(',')
                    .filter_map(|id| id.strip_prefix("ui")?.parse::<usize>().ok())
                    .filter_map(|i| rows.get(i))
                    .map(|(amount, cur, mins)| {
                        serde_json::json!({
                            "listing": {"price": {"amount": amount, "currency": cur}, "indexed": iso_utc(now - mins * 60)},
                            "item": {"typeLine": ""},
                        })
                    })
                    .collect();
                return json(serde_json::json!({"result": result}));
            }
            None
        });
        // UI_CFG_ON=키,키: 그 설정을 켜고 찍는다 (파일엔 쓰지 않는다)
        let mut cfg = crate::config::Config::load();
        for k in std::env::var("UI_CFG_ON").unwrap_or_default().split(',').filter(|k| !k.is_empty()) {
            cfg = cfg.with(k, serde_json::Value::Bool(true));
        }
        let eng = crate::engine::Engine::with_http(&cfg, cache.clone(), Some(crate::net::Http::replay(replay)));
        let _ = crate::ENGINE.set(eng.clone());
        // POE1_GGPK·POE2_GGPK: 고유 그림을 거기서 꺼낸다 (ICONS_DIR에 쓰니 사본 폴더로 줄 것)
        for (g, env) in [(Game::Poe1, "POE1_GGPK"), (Game::Poe2, "POE2_GGPK")] {
            if let Ok(p) = std::env::var(env) {
                crate::icons::set_ggpk(g, Path::new(&p));
            }
        }
        // 배율마다 스레드 하나 + 자기 창 하나 (OVERLAY가 thread_local이라 창이 스레드마다 따로) — 동시에 띄워 동시에 찍는다.
        // 창이 겹치지 않게 배율 차례로 왼쪽부터 칸을 나눈다. 게임은 차례로 ('지금' 이동 NOW_SHIFT가 전역)
        let mut cols: Vec<(f64, i32)> = Vec::new();
        let mut col_x = 20;
        for &sc in &scales {
            cols.push((sc, col_x));
            col_x += (sc * 450.0) as i32 + 40;
        }
        // 최근 검색 지우기 → 검색을 한 덩어리로 (다른 스레드 검색 결과를 재사용 안내로 받지 않게)
        let search_lock = std::sync::Mutex::new(());
        let started = std::time::Instant::now();
        for game in [Game::Poe1, Game::Poe2] {
            let key = crate::defs::game_key(game);
            // 마지막 집계 (리그, 시각) — 키 'poe2|Forbidden Rites|1796454000'
            let digest: serde_json::Map<String, serde_json::Value> = std::fs::read(cache.join(format!("digest_cache_{key}.json")))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let Some((league, ts)) = digest
                .keys()
                .filter_map(|k| {
                    let mut it = k.rsplitn(2, '|');
                    let ts: i64 = it.next()?.parse().ok()?;
                    Some((it.next()?.split_once('|')?.1.to_string(), ts))
                })
                .max_by_key(|x| x.1)
            else {
                println!("{key}: 집계 캐시 없음 — 건너뜀");
                continue;
            };
            crate::net::NOW_SHIFT.store(0, std::sync::atomic::Ordering::Relaxed);
            let shift = (ts as f64 + 5400.0 - crate::net::now()) as i64;
            crate::net::NOW_SHIFT.store(shift, std::sync::atomic::Ordering::Relaxed);
            eng.set_league(game, &league);
            if eng.prepare_now(game).is_none() {
                println!("{key} {league}: 시세 준비 실패 — 건너뜀");
                continue;
            }
            println!("{key} {league}");
            std::thread::scope(|scope| {
                for &(sc, col_x) in &cols {
                    let (items, eng, dir, league, search_lock) = (&items, &eng, &dir, &league, &search_lock);
                    scope.spawn(move || {
                        assert!(Overlay::create(1.0));
                        with(|o| o.bump_font(sc - o.scale));
                        let at = (col_x, 20);
                        let snap = |name: String| {
                            let hwnd = with(|o| o.hwnd).unwrap();
                            screen_shot(hwnd, &Path::new(dir).join(name));
                        };
                        let shot = |name: String| {
                            snap(name);
                            with(|o| o.hide());
                        };
                        // 창 안 항목의 가운데 (조건에 맞는 첫 항목)
                        let center_of = |pick: &dyn Fn(&Kind, &Overlay) -> bool| {
                            with(|o| {
                                o.items.iter().find(|x| pick(&x.kind, o)).map(|x| ((x.rect.left + x.rect.right) / 2, (x.rect.top + x.rect.bottom) / 2))
                            })
                            .flatten()
                        };
                        for (g, name, text) in items.iter().filter(|x| x.0 == game) {
                            let it = match crate::item::parse(text, *g) {
                                Ok(it) => it,
                                Err(_) => {
                                    println!("  {name}: 문구를 못 읽음");
                                    continue;
                                }
                            };
                            let answer = eng.answer(&it);
                            crate::show_answer(Box::new(it.clone()), answer, at);
                            // 미확인 고유 창: 처음 모습 → 그림마다 마우스를 올린 모습 (첫 칸·마지막 칸)
                            let cells = with(|o| o.pick_cells.clone()).unwrap_or_default();
                            if let Some(last) = cells.len().checked_sub(1) {
                                snap(format!("ui_{key}_{name}_{sc}.bmp"));
                                for i in [0, last] {
                                    with(|o| o.hover_at((cells[i].left + cells[i].right) / 2, (cells[i].top + cells[i].bottom) / 2));
                                    let (a, b) = with(|o| (o.hwnd, o.detail_hwnd)).unwrap();
                                    screen_shot_pair(a, b, &Path::new(dir).join(format!("ui_{key}_{name}_hover{i}_{sc}.bmp")));
                                }
                                // 마지막 그림을 누른다 → main::on_ui가 하는 것 → 검색 결과 창
                                with(|o| o.click((cells[last].left + cells[last].right) / 2, (cells[last].top + cells[last].bottom) / 2));
                                snap(format!("ui_{key}_{name}_wait_{sc}.bmp"));
                                let acts = with(|o| o.take_actions()).unwrap_or_default();
                                let Some(Action::SearchUnique(pick)) = acts.into_iter().next() else { panic!("{name}: 그림을 눌러도 검색하지 않음") };
                                let defs = eng.search_defs(*g).unwrap().0;
                                let (it, on) = crate::search::unidentified_pick(&defs, &it, &pick);
                                let r = {
                                    let _one = search_lock.lock().unwrap();
                                    eng.forget_recent_searches();
                                    eng.trade_search(&it, &on)
                                };
                                crate::show_searched(r.map_err(|e| e.to_string()));
                                shot(format!("ui_{key}_{name}_result_{sc}.bmp"));
                                continue;
                            }
                            // 옵션 창이면 [검색]을 누른 것처럼 (버튼 자리를 클릭 → 창이 내는 동작 그대로)
                            let is_search = |k: &Kind, _: &Overlay| matches!(k, Kind::Button { action: Some(Action::Search(_) | Action::OpenQuery(_)), .. });
                            if center_of(&is_search).is_none() {
                                shot(format!("ui_{key}_{name}_{sc}.bmp"));
                                continue;
                            }
                            snap(format!("ui_{key}_{name}_{sc}.bmp")); // 처음 열린 그대로
                            // 무기: DPS 이름표를 눌러 고르기 칸을 열고 물리·카오스를 끈 모습(이름표가 '원소'로 줄어든다) → 다시 눌러 닫는다
                            let chip = |k: &Kind, _: &Overlay| matches!(k, Kind::DpsChip { .. });
                            if let Some((cx, cy)) = center_of(&chip) {
                                with(|o| o.click(cx, cy));
                                for bit in [0u8, 4] {
                                    let at = with(|o| {
                                        o.pick_items.iter().find(|x| matches!(x.kind, Kind::DpsPick { bit: b, .. } if b == bit)).map(|x| ((x.rect.left + x.rect.right) / 2, (x.rect.top + x.rect.bottom) / 2))
                                    })
                                    .flatten();
                                    if let Some((px_, py_)) = at {
                                        with(|o| o.pick_click(px_, py_));
                                    }
                                }
                                unsafe { windows_sys::Win32::Graphics::Gdi::UpdateWindow(with(|o| o.pick_hwnd).unwrap()) };
                                snap(format!("ui_{key}_{name}_dps_{sc}.bmp"));
                                // 어떤 조합을 골라도 창·이름표·고르기 창 자리가 그대로여야 한다 (움직이면 고르기 창이 좌우로 튄다)
                                let spot = || {
                                    with(|o| {
                                        let chip = o.items.iter().find(|it| matches!(it.kind, Kind::DpsChip { .. })).map(|it| it.rect.right);
                                        (o.pos, o.size, chip, o.pick_pos)
                                    })
                                    .unwrap()
                                };
                                let (was, at) = (with(|o| o.dps_pick).flatten(), spot());
                                for p in (1..=crate::search::DMG_ALL).filter(|p| p & crate::search::DMG_ALL == *p) {
                                    with(|o| {
                                        o.dps_pick = Some(p);
                                        o.place(true);
                                    });
                                    assert_eq!(spot(), at, "{name}: 유형 {p:05b}을 고르면 자리가 바뀐다");
                                }
                                with(|o| {
                                    o.dps_pick = was;
                                    o.place(true);
                                });
                                if let Some((cx, cy)) = center_of(&chip) {
                                    with(|o| o.click(cx, cy));
                                }
                            }
                            // 사람이 하듯 아이템 옵션을 하나씩 클릭해 고른다 (체크한 줄에 값 조건 ↑↓가 생긴다).
                            // 고를 때마다 다시 배치될 수 있어 자리는 매번 새로 찾는다
                            // 기본 아이템(투구·장갑)은 README 검색 사진이라 보통 옵션만, UI_ITEMS 아이템은 유사 옵션 줄까지
                            let with_pseudo = name != "helm" && name != "gloves";
                            let unchecked_mod = |k: &Kind, o: &Overlay| {
                                matches!(k, Kind::Check { key, .. } if (key.starts_with("mod:") || with_pseudo && key.starts_with("pseudo:")) && !o.checks.get(key).copied().unwrap_or(false))
                            };
                            for _ in 0..20 {
                                let Some((mx, my)) = center_of(&unchecked_mod) else { break };
                                with(|o| o.click(mx, my));
                            }
                            // 기준값을 바꿀 수 있는 줄은 수를 눌러 반대로 (같은 계층 ↔ 현재 수치, 색이 바뀐다).
                            // 동작(RememberBase)은 시험이라 main으로 안 가니 기억 파일은 그대로
                            let toggles: Vec<(i32, i32)> = with(|o| {
                                o.items
                                    .iter()
                                    .filter(|x| matches!(&x.kind, Kind::Cond { key, toggle, .. } if (if o.dirs.get(key) == Some(&crate::search::Dir::Down) { toggle.1 } else { toggle.0 })))
                                    .map(|x| (x.rect.left + 1, (x.rect.top + x.rect.bottom) / 2))
                                    .collect()
                            })
                            .unwrap_or_default();
                            if toggles.is_empty() {
                                shot(format!("ui_{key}_{name}_checked_{sc}.bmp"));
                            } else {
                                snap(format!("ui_{key}_{name}_checked_{sc}.bmp"));
                                for (cx, cy) in toggles {
                                    with(|o| o.click(cx, cy));
                                }
                                shot(format!("ui_{key}_{name}_base_{sc}.bmp"));
                            }
                            // 그 뒤 [검색] (조건 줄·옵션 대조까지 원래 코드로)
                            let Some((bx, by)) = center_of(&is_search) else { continue };
                            with(|o| o.click(bx, by));
                            let acts = with(|o| o.take_actions()).unwrap_or_default();
                            let Some(Action::Search(sel)) = acts.into_iter().find(|a| matches!(a, Action::Search(_))) else {
                                println!("  {name}: [검색]이 검색 동작을 내지 않음");
                                continue;
                            };
                            // main::start_search가 작업 스레드에서 하는 것 → main::on_items가 받아 띄우는 것
                            let r = {
                                let _one = search_lock.lock().unwrap();
                                eng.forget_recent_searches(); // 배율마다 같은 검색 — 재사용 안내 없이 첫 검색 화면으로
                                eng.trade_search(&it, &sel)
                            };
                            match r {
                                Err(crate::net::NetError::Unmatched(v)) => {
                                    println!("  {name}: 대조 못 한 옵션 {v:?}");
                                    with(|o| o.show_unmatched(&v, at));
                                }
                                r => crate::show_searched(r.map_err(|e| e.to_string())),
                            }
                            shot(format!("ui_{key}_{name}_result_{sc}.bmp"));
                        }
                        // 설정 창 (보조 버튼 + 휠 클릭: main::start_settings → Engine::league_list → main::settings_view)
                        let list = eng.league_list(game);
                        let view = crate::settings_view(&crate::config::Config::load(), Some(game), list, league.to_string());
                        with(|o| o.show_settings(at, &view));
                        shot(format!("ui_{key}_settings_{sc}.bmp"));
                    }); // 스레드가 끝나면 그 창도 Windows가 없앤다
                }
            });
        }
        println!("찍기 {:.1}초", started.elapsed().as_secs_f64());
    }

    /// 가격 상자 띠: 시세 창·결과 창을 화면에 띄워 찍는다
    /// `SCREEN_SHOT_DIR=… ICON_DIR=… cargo test --profile fast overlay_band_variants -- --ignored`
    #[test]
    #[ignore]
    fn overlay_band_variants() {
        use crate::engine::{InfoVal, Money, PriceView};
        use crate::search::{Listing, SearchResult};
        use crate::watcher::Game;
        let Ok(dir) = std::env::var("SCREEN_SHOT_DIR") else { return };
        if let Ok(icons) = std::env::var("ICON_DIR") {
            for (c, f) in [("chaos", "currencyrerollrare"), ("divine", "currencymodvalues"), ("exalted", "currencyaddmodtorare"), ("alch", "currencyupgradetorare")] {
                crate::icons::install_for_test(Game::Poe1, c, &std::path::Path::new(&icons).join("p1").join(format!("{f}.dds")));
            }
        }
        assert!(Overlay::create(1.0));
        let money = |a: &str, c: &str, n: &str| Money { amount: a.into(), cur: c.into(), name: n.into() };
        let view = PriceView {
            item: Some("exalted".into()),
            rows: vec![(money("1", "exalted", "엑잘티드 오브"), money("1.08", "chaos", "카오스 오브"))],
            info: vec![("체결".into(), InfoVal::TextMoney("1시간 전 · 66,275개".into(), money("71,577", "chaos", "")))],
            stack: Some(("×40".into(), money("43.36", "chaos", ""))),
            row_alt: None,
            nav: None,
            count: None,
        };
        let listing = |amount: f64, cur: &str, name: &str, pivot: Option<f64>| Listing {
            amount,
            currency: cur.into(),
            indexed: "2026-12-01T05:00:00Z".into(),
            type_line: String::new(),
            pivot_amount: pivot,
            pivot_ko: "카오스",
            pivot_cur: "chaos",
            currency_name: name.into(),
            detail: None,
        };
        let res = SearchResult {
            ninja: None,
            game: Game::Poe1,
            label: "죄인 삼각모".into(),
            league: "Covens".into(),
            total: 128,
            listings: vec![
                listing(3.0, "chaos", "카오스 오브", Some(3.0)),
                listing(5.0, "chaos", "카오스 오브", Some(5.0)),
                listing(1.0, "divine", "신성한 오브", Some(180.0)),
                listing(2.5, "alch", "연금술의 오브", None),
            ],
            web_url: "https://example.invalid".into(),
            note: String::new(),
            status_text: "온라인".into(),
            criteria: vec![],
        };
        for (kind, results) in [("price", false), ("results", true)] {
            let hwnd = with(|o| {
                if results {
                    o.show_results(&res);
                } else {
                    o.show_price((300, 300), Game::Poe1, "엑잘티드 오브", "Covens", "인게임 교환소", &[], &view);
                }
                o.hwnd
            })
            .unwrap();
            screen_shot(hwnd, &std::path::Path::new(&dir).join(format!("band_{kind}.bmp")));
            with(|o| o.hide());
        }
    }

    /// 검색 옵션 창: 결과 창 같은 띠 모양 (화면에 띄워 찍는다)
    /// `SCREEN_SHOT_DIR=… cargo test --profile fast overlay_options_bands -- --ignored`
    #[test]
    #[ignore]
    fn overlay_options_bands() {
        use crate::search::{Cond, Dir};
        let Ok(dir) = std::env::var("SCREEN_SHOT_DIR") else { return };
        assert!(Overlay::create(1.0));
        let scope: Vec<(String, String, bool)> =
            vec![("base".into(), "베이스".into(), false), ("cat".into(), "투구".into(), true), ("hand".into(), "모든 방어구".into(), false)];
        let options: Vec<(String, String, bool)> = vec![("ilvl".into(), "아이템 레벨 84+".into(), false), ("ev".into(), "회피 752 이상 (20퀄 기준)".into(), false)];
        let mods: Vec<(String, String, bool, &'static str)> = vec![
            ("imod:0".into(), "최대 생명력 4% 증가".into(), false, "implicit"),
            ("mod:0".into(), "물리 피해 150% 증가".into(), true, "explicit"),
            ("mod:1".into(), "근접 치명타 피해 배율 +65%".into(), true, "explicit"),
            ("mod:2".into(), "5초마다 번갈아 적용:\n명중으로 받는 피해 15% 증폭\n받는 지속 피해 15% 증폭".into(), true, "explicit"),
            ("mod:3".into(), "능력치 요구사항 30% 감소".into(), true, "explicit"),
            ("mod:4".into(), "모든 능력치 +13".into(), false, "explicit"),
            ("fmod:0".into(), "최대 생명력 +45 (분열)".into(), true, "fractured"),
            ("flag:misc:corrupted".into(), "타락".into(), true, "flag"),
        ];
        let cond = |n: &str, d: Dir, s: f64, k: &str| (k.to_string(), Cond { nums: (n.to_string(), n.to_string()), dir: d, mem: (format!("t|{k}"), s), nums_now: (n.to_string(), n.to_string()), now: false, toggle: (false, false) });
        let conds: HashMap<String, Cond> = [
            cond("150", Dir::Up, 1.0, "mod:0"),
            cond("65", Dir::Up, 1.0, "mod:1"),
            cond("30", Dir::Down, -1.0, "mod:3"),
            cond("13", Dir::Up, 1.0, "mod:4"),
            cond("45", Dir::Up, 1.0, "fmod:0"),
            cond("4", Dir::Up, 1.0, "imod:0"),
        ]
        .into_iter()
        .collect();
        let hwnd = with(|o| {
            o.show_options((300, 200), "죄인 삼각모", None, &scope, &options, &[], &mods, &[], &conds, &HashSet::new(), None);
            // 선택 줄마다 띠 (범위 1 + 옵션 2 + 고정 1 + 아이템 옵션 6 + 표식 1)
            assert_eq!(o.items.iter().filter(|it| matches!(it.kind, Kind::Band { plain: false, .. })).count(), 11);
            // 범위 선택지마다 상자 하나 (켜진 것만 그린다)
            assert_eq!(o.items.iter().filter(|it| matches!(&it.kind, Kind::Band { plain: true, box_if: Some(_), .. })).count(), 3);
            o.hwnd
        })
        .unwrap();
        screen_shot(hwnd, &std::path::Path::new(&dir).join("options_bands.bmp"));
        with(|o| o.hide());
    }

    /// 같은 가격 묶기: '3개 · 5분~2시간 전' (화면에 띄워 찍는다)
    /// 매물 한 줄에 하나 (같은 가격이 이어지면 흐리게) + 줄에 마우스를 올리면 옆에 정보 창 (실제 POE2 매물 3개 정보).
    /// `SCREEN_SHOT_DIR=… ICON_DIR=… cargo test --profile fast overlay_listing_rows -- --ignored`
    #[test]
    #[ignore]
    fn overlay_listing_rows() {
        use crate::search::{Listing, SearchResult};
        use crate::watcher::Game;
        let Ok(dir) = std::env::var("SCREEN_SHOT_DIR") else { return };
        if let Ok(icons) = std::env::var("ICON_DIR") {
            for (c, f) in [("chaos", "currencyrerollrare"), ("divine", "currencymodvalues"), ("alch", "currencyupgradetorare")] {
                crate::icons::install_for_test(Game::Poe1, c, &std::path::Path::new(&icons).join("p1").join(format!("{f}.dds")));
            }
        }
        // '지금'을 2026-12-01 05:00 UTC로 — 등록 시각을 그 앞으로 적는다
        crate::net::NOW_SHIFT.store(1_796_101_200 - crate::net::now() as i64, std::sync::atomic::Ordering::Relaxed);
        assert!(Overlay::create(1.0));
        let l = |a: f64, c: &str, name: &str, when: &str, pv: Option<f64>| Listing {
            amount: a,
            currency: c.into(),
            indexed: when.into(),
            type_line: String::new(),
            pivot_amount: pv,
            pivot_ko: "카오스",
            pivot_cur: "chaos",
            currency_name: name.into(),
            detail: None,
        };
        let listings = vec![
            l(3.0, "chaos", "카오스 오브", "2026-12-01T04:55:00Z", Some(3.0)),
            l(3.0, "chaos", "카오스 오브", "2026-12-01T04:30:00Z", Some(3.0)),
            l(3.0, "chaos", "카오스 오브", "2026-12-01T03:00:00Z", Some(3.0)),
            l(4.0, "chaos", "카오스 오브", "2026-12-01T04:48:00Z", Some(4.0)),
            l(4.0, "chaos", "카오스 오브", "2026-11-30T05:00:00Z", Some(4.0)),
            l(5.0, "chaos", "카오스 오브", "2026-12-01T02:00:00Z", Some(5.0)),
            l(1.0, "divine", "신성한 오브", "2026-12-01T04:58:00Z", Some(180.0)),
            l(1.0, "divine", "신성한 오브", "2026-12-01T01:00:00Z", Some(180.0)),
            l(2.5, "alch", "연금술의 오브", "2026-11-29T05:00:00Z", None),
            l(2.5, "alch", "연금술의 오브", "2026-11-29T03:00:00Z", None),
        ];
        // 실제 매물 정보를 돌려 가며 붙인다 (마지막 둘은 정보 없음 → 올려도 창이 안 뜬다)
        let sample: serde_json::Value = serde_json::from_str(crate::search::listing_info::SAMPLE).unwrap();
        let mut listings = listings;
        for (i, l) in listings.iter_mut().enumerate().take(8) {
            l.detail = crate::search::listing_detail(&sample["result"][i % 3]["item"]).map(std::sync::Arc::new);
        }
        let r = SearchResult {
            ninja: None,
            game: Game::Poe1,
            label: "죄인 삼각모".into(),
            league: "Covens".into(),
            total: 128,
            listings,
            web_url: "https://example.invalid".into(),
            note: String::new(),
            status_text: "온라인".into(),
            criteria: vec!["최대 생명력 +80 이상".into()],
        };
        let (hwnd, detail) = with(|o| {
            o.show_results(&r);
            // 10개 → 10띠, 마우스를 올릴 수 있는 건 정보가 있는 8개
            assert_eq!(o.items.iter().filter(|it| matches!(it.kind, Kind::Band { .. })).count(), 10);
            assert_eq!(o.hover_rows.len(), 8);
            (o.hwnd, o.detail_hwnd)
        })
        .unwrap();
        screen_shot(hwnd, &std::path::Path::new(&dir).join("rows.bmp"));
        // 둘째 줄(같은 가격, 흐림)에 올림 → 밝아지고 옆에 정보 창. 줄 사이를 옮기면 창도 바뀌고, 정보 없는 줄·창 밖이면 닫힌다
        let mid = |i: usize| with(|o| o.hover_rows.iter().find(|r| r.2 == i).map(|r| (o.size.0 / 2, (r.0 + r.1) / 2))).flatten().unwrap();
        let (x, y) = mid(1);
        with(|o| o.hover_at(x, y));
        assert_eq!(with(|o| (o.hover, o.detail_pos.is_some())).unwrap(), (Some(1), true));
        screen_shot_pair(hwnd, detail, &std::path::Path::new(&dir).join("hover.bmp"));
        let (x, y) = mid(2);
        with(|o| o.hover_at(x, y));
        screen_shot_pair(hwnd, detail, &std::path::Path::new(&dir).join("hover_corrupted.bmp"));
        let last_y = with(|o| o.items.iter().filter(|it| matches!(it.kind, Kind::Band { .. })).last().map(|it| (it.rect.top + it.rect.bottom) / 2)).flatten().unwrap();
        with(|o| o.hover_at(x, last_y));
        assert_eq!(with(|o| (o.hover, o.detail_pos.is_some())).unwrap(), (None, false), "정보 없는 줄");
        with(|o| o.hover_at(x, y));
        with(|o| o.hover_at(-5, y));
        assert_eq!(with(|o| (o.hover, o.detail_pos.is_some())).unwrap(), (None, false), "창 밖");
        // 글자 크기를 바꿔도 정보 창이 따라온다
        with(|o| {
            o.hover_at(x, y);
            o.bump_font(0.5);
        });
        let (x, y) = mid(2);
        with(|o| o.hover_at(x, y));
        screen_shot_pair(hwnd, detail, &std::path::Path::new(&dir).join("hover_big.bmp"));
        with(|o| o.hide());
        assert!(with(|o| o.detail_pos.is_none()).unwrap());
    }

    /// 두 창을 함께 (결과 창 + 옆 정보 창)
    fn screen_shot_pair(a: HWND, b: HWND, path: &std::path::Path) {
        use windows_sys::Win32::Graphics::Gdi::UpdateWindow;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        unsafe {
            UpdateWindow(b);
            let (mut ra, mut rb) = (std::mem::zeroed::<RECT>(), std::mem::zeroed::<RECT>());
            GetWindowRect(a, &mut ra);
            GetWindowRect(b, &mut rb);
            shot_rect(a, union(ra, rb), path);
        }
    }

    /// 화면에 뜬 창을 화면째 찍는다 (둘레 12px 포함) — Windows가 그리는 둥근 모서리·테두리까지
    fn screen_shot(hwnd: HWND, path: &std::path::Path) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut wr = unsafe { std::mem::zeroed::<RECT>() };
        unsafe { GetWindowRect(hwnd, &mut wr) };
        shot_rect(hwnd, wr, path);
    }

    /// 화면의 wr 영역(둘레 12px 포함)을 찍는다. hwnd는 먼저 그리게 할 창
    fn shot_rect(hwnd: HWND, wr: RECT, path: &std::path::Path) {
        use windows_sys::Win32::Graphics::Gdi::{BitBlt, UpdateWindow, SRCCOPY};
        unsafe {
            UpdateWindow(hwnd); // 지금 그리게 (메시지 루프 없이)
            // 화면 합성 기다림: 합성 한 번이 끝날 때까지 (두 번 — 그린 판이 다음 합성에 확실히 들어가게)
            windows_sys::Win32::Graphics::Dwm::DwmFlush();
            windows_sys::Win32::Graphics::Dwm::DwmFlush();
            let m = 12;
            let (x, y, w, h) = (wr.left - m, wr.top - m, wr.right - wr.left + 2 * m, wr.bottom - wr.top + 2 * m);
            let screen = GetDC(null_mut());
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp as _);
            BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);
            SelectObject(mem, old);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mem, bmp, 0, h as u32, pixels.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            ReleaseDC(null_mut(), screen);
            let mut f = Vec::new();
            f.extend_from_slice(b"BM");
            f.extend_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
            f.extend_from_slice(&[0, 0, 0, 0]);
            f.extend_from_slice(&54u32.to_le_bytes());
            f.extend_from_slice(&40u32.to_le_bytes());
            f.extend_from_slice(&w.to_le_bytes());
            f.extend_from_slice(&(-h).to_le_bytes());
            f.extend_from_slice(&1u16.to_le_bytes());
            f.extend_from_slice(&32u16.to_le_bytes());
            f.extend_from_slice(&[0u8; 24]);
            f.extend_from_slice(&pixels);
            std::fs::write(path, f).unwrap();
        }
    }

    /// `OVERLAY_SHOT_DIR=… cargo test --release overlay_cond_render -- --ignored --nocapture`
    /// 설정 창: 선택지를 눌러 바꾸고 [적용] → 켜진 키만 넘어간다 (한 줄에 하나, 리그도 하나)
    /// `cargo test --profile fast overlay_settings_click -- --ignored`
    #[test]
    #[ignore]
    fn overlay_settings_click() {
        assert!(Overlay::create(1.0));
        with(|o| {
            let v = SettingsView {
                game_label: "POE2".into(),
                leagues: vec![("Standard".into(), "Standard".into()), ("Forbidden Rites".into(), "Forbidden Rites".into())],
                league: "Standard".into(),
                league_note: None,
                mouse_button: "mouse4".into(),
                search_on_press: false,
                main_currency: false,
                button_label: "뒤로 버튼".into(),
                search_status: "securable".into(),
                result_count: 10,
                rank: true,
                browser_site: "kakao".into(),
                exit_with_game: false,
                startup_notification: true,
                update_check: true,
                copy_key_gap_ms: 0,
                font_scale: 1.0,
            };
            o.show_settings((100, 100), &v);
            let at = |o: &Overlay, key: &str| {
                o.items
                    .iter()
                    .find_map(|it| match &it.kind {
                        Kind::Check { key: k, .. } if k == key => Some((it.rect.left + 4, (it.rect.top + it.rect.bottom) / 2)),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{key} 없음"))
            };
            for key in ["set:mouse_button=mouse5", "set:result_count=20", "set:browser_site=global", "set:update_check", "set:exit_with_game", "league:Forbidden Rites"] {
                let (x, y) = at(o, key);
                o.click(x, y);
            }
            // 고른 선택지를 다시 눌러도 꺼지지 않는다 (한 줄에 하나는 늘 켜져 있다)
            let (x, y) = at(o, "set:browser_site=global");
            o.click(x, y);
            // 숫자 칸: 0에서 ▼는 그대로, ▲ 4번(+8) → ▼ 1번(-2) = 6. 수 상자를 눌러도 그대로
            let (sr, aw) = o
                .items
                .iter()
                .find_map(|it| match &it.kind {
                    Kind::Stepper { arrow_w, .. } => Some((it.rect, *arrow_w)),
                    _ => None,
                })
                .expect("숫자 칸");
            let cy = (sr.top + sr.bottom) / 2;
            let (down_x, up_x) = (sr.right - aw / 2, sr.right - aw - px(3.0 * o.margin(), o.dpi) - aw / 2);
            o.click(down_x, cy);
            assert_eq!(o.nums["set:copy_key_gap_ms"], 0, "최소에서 더 안 내려간다");
            for _ in 0..4 {
                o.click(up_x, cy);
            }
            o.click(down_x, cy);
            o.click(sr.left + 3, cy);
            assert_eq!(o.nums["set:copy_key_gap_ms"], 6);
            let apply = o
                .items
                .iter()
                .find_map(|it| match &it.kind {
                    Kind::Button { action: Some(Action::ApplySettings(_)), .. } => Some(((it.rect.left + it.rect.right) / 2, (it.rect.top + it.rect.bottom) / 2)),
                    _ => None,
                })
                .expect("적용 버튼");
            o.click(apply.0, apply.1);
            let acts = o.take_actions();
            let Some(Action::ApplySettings(keys)) = acts.first() else { panic!("적용 동작 없음") };
            let want = [
                "league:Forbidden Rites",
                "set:browser_site=global",
                "set:copy_key_gap_ms=6",
                "set:exit_with_game",
                "set:mouse_button=mouse5",
                "set:rank_by_ingame_rate",
                "set:result_count=20",
                "set:search_status=securable",
                "set:startup_notification",
            ];
            assert_eq!(keys.iter().map(String::as_str).collect::<Vec<_>>(), want);
            assert!(!o.modal, "닫히면 조회를 다시 허용");
        });
    }

    #[test]
    #[ignore]
    fn overlay_cond_render() {
        use crate::search::Dir;
        let Ok(dir) = std::env::var("OVERLAY_SHOT_DIR") else { return };
        assert!(Overlay::create(1.0));
        with(|o| {
            let mods: Vec<(String, String, bool, &'static str)> = vec![
                ("mod:0".into(), "물리 피해 150% 증가".into(), true, "explicit"),
                ("mod:1".into(), "근접 치명타 피해 배율 +65%".into(), true, "explicit"),
                ("mod:2".into(), "받는 물리 피해 40% 증가".into(), true, "explicit"),
                ("mod:3".into(), "능력치 요구사항 30% 감소".into(), true, "explicit"),
                ("mod:4".into(), "스킬의 총 마나 소모 -9".into(), true, "explicit"),
                ("mod:5".into(), "모든 능력치 +13".into(), false, "explicit"),
            ];
            let conds: HashMap<String, crate::search::Cond> = [
                ("mod:0", "150", Dir::Up, 1.0),
                ("mod:1", "65", Dir::Up, 1.0),
                ("mod:2", "40", Dir::Any, 1.0),
                ("mod:3", "30", Dir::Up, -1.0),
                ("mod:4", "-9", Dir::Down, 1.0),
                ("mod:5", "13", Dir::Up, 1.0),
            ]
            .iter()
            .map(|(k, n, d, s)| (k.to_string(), crate::search::Cond {
                    nums: (n.to_string(), n.to_string()),
                    dir: *d,
                    mem: (format!("test|{k}"), *s),
                    nums_now: (n.to_string(), n.to_string()),
                    now: *k == "mod:4",
                    toggle: (false, *k == "mod:4"), // mod:4는 ↓ 줄
                }))
            .collect();
            o.set_title_color(title_color("고유")); // 깊은 심연은 고유 투구
            o.show_options((100, 100), "깊은 심연", None, &[], &[], &[], &mods, &[], &conds, &HashSet::new(), None);
            o.hide();
            let shot = |o: &Overlay, name: &str| save_bmp(o, &std::path::Path::new(&dir).join(name));
            shot(o, "cond_default.bmp");
            // 조건 칸 가운데를 누른다 (실제 클릭 처리 그대로)
            // 조건 칸의 화살표 자리 (방향) / 수 자리 (기준값)
            let spot = |o: &Overlay, key: &str, num: bool| {
                o.items
                    .iter()
                    .find_map(|it| match &it.kind {
                        Kind::Cond { key: k, .. } if k == key => {
                            Some((if num { it.rect.left + 1 } else { it.rect.right - 2 }, (it.rect.top + it.rect.bottom) / 2))
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            let center = |o: &Overlay, key: &str| spot(o, key, false);
            let (x, y) = center(o, "mod:1");
            o.click(x, y);
            assert_eq!(o.dirs["mod:1"], Dir::Down);
            // 바꾼 방향은 기억하러 메인에 넘긴다 (거래소 값 기준: '+65%' 줄의 ↓ = 최대값)
            assert!(matches!(o.take_actions().as_slice(), [Action::RememberDir(k, crate::optdirs::TradeDir::Max)] if k == "test|mod:1"));
            let (x3, y3) = center(o, "mod:3");
            o.click(x3, y3);
            // '30% 감소' 줄(부호 반대)의 ↓ = 거래소 최소값 -30 ('30% 이하 감소')
            assert!(matches!(o.take_actions().as_slice(), [Action::RememberDir(_, crate::optdirs::TradeDir::Min)]));
            o.click(x3, y3);
            o.click(x3, y3);
            o.take_actions();
            shot(o, "cond_down.bmp");
            o.click(x, y);
            assert_eq!(o.dirs["mod:1"], Dir::Any);
            shot(o, "cond_any.bmp");
            // 체크 안 한 줄의 조건 칸 자리는 눌러도 바뀌지 않는다
            let (x5, y5) = center(o, "mod:5");
            o.click(x5, y5);
            assert_eq!(o.dirs["mod:5"], Dir::Up);
            // 수 자리: 두 기준의 수가 다른 줄(mod:4)만 현재 수치 ↔ 같은 계층이 바뀌고 기억하러 넘긴다
            let (nx, ny) = spot(o, "mod:4", true);
            assert!(o.bases["mod:4"]);
            o.take_actions(); // 위에서 바꾼 방향들
            o.click(nx, ny);
            assert!(!o.bases["mod:4"] && o.dirs["mod:4"] == Dir::Down);
            assert!(matches!(o.take_actions().as_slice(), [Action::RememberBase(k, false)] if k == "test|mod:4"));
            shot(o, "cond_base.bmp");
            // 수가 같은 줄(mod:3)은 눌러도 그대로, 방향도 그대로
            let (d3, (mx, my)) = (o.dirs["mod:3"], spot(o, "mod:3", true));
            o.click(mx, my);
            assert!(o.dirs["mod:3"] == d3 && o.take_actions().is_empty());
            // 고른 것: 옵션 키 + 방향 + 기준값
            let chosen = o.chosen();
            assert!(chosen.contains("dir:mod:1=any") && chosen.contains("dir:mod:4=down") && !chosen.iter().any(|k| k.starts_with("dir:mod:5")));
            assert!(chosen.contains("base:mod:4=tier") && !chosen.contains("base:mod:3=now"));
            o.scale = 1.3;
            o.build_fonts();
            o.layout();
            shot(o, "cond_big.bmp");
        });
    }
}

/// 한글 글자를 많이 그릴 때 글꼴 캐시가 메모리를 얼마나 잡는지 (화면에 띄우지 않는다).
#[cfg(test)]
mod font_memory_test {
    use super::*;
    use crate::util::memory_mb;

    #[test]
    #[ignore]
    fn font_memory() {
        let m0 = memory_mb().1;
        assert!(Overlay::create(1.0));
        let m1 = memory_mb().1;
        // 실제 옵션·매물 문구에 나올 만한 한글을 넓게: 가~힣 중 2,000자를 크기 4가지로
        let hangul: String = (0xAC00u32..0xAC00 + 2000).filter_map(char::from_u32).collect();
        let lines: Vec<String> = hangul.chars().collect::<Vec<_>>().chunks(40).map(|c| c.iter().collect()).collect();
        with(|o| {
            for scale in [1.0, 1.1, 1.2, 1.3] {
                o.scale = scale;
                o.build_fonts();
                o.content = lines.iter().map(|l| Line::Text(l.clone(), Font::Body, FG)).collect();
                o.content.extend(lines.iter().take(10).map(|l| Line::Text(l.clone(), Font::Title, GOLD)));
                o.layout();
                unsafe {
                    let screen = GetDC(null_mut());
                    let mem = CreateCompatibleDC(screen);
                    let bmp = CreateCompatibleBitmap(screen, o.size.0, o.size.1);
                    let old = SelectObject(mem, bmp as _);
                    o.paint(mem);
                    SelectObject(mem, old);
                    DeleteObject(bmp as _);
                    DeleteDC(mem);
                    ReleaseDC(null_mut(), screen);
                }
                println!("배율 {scale}: 커밋 {:.1} MB", memory_mb().1);
            }
        });
        println!("오버레이 만들기 {:+.1} MB, 한글 2,000자×4크기 그린 뒤 총 {:+.1} MB", m1 - m0, memory_mb().1 - m0);
    }
}

#[cfg(test)]
mod icon_sizes {
    use super::*;
    /// 그림 크기 확인용: 글꼴별 줄 높이 → 띠 안 그림 크기 (배율 1, 지금 화면 DPI)
    #[test]
    #[ignore]
    fn icon_sizes() {
        assert!(Overlay::create(1.0));
        with(|o| unsafe {
            let dc = GetDC(o.hwnd);
            let h = |f: Font| o.measure(dc, "가", f, None).1;
            let (body, sm, title) = (h(Font::Body), h(Font::Sm), h(Font::Title));
            println!("DPI {} · 줄 높이 본문 {body} · 작은 글 {sm} · 제목 {title}", o.dpi);
            println!("가격 상자 그림 {} · 작은 그림(환산·거래 규모) {} · 제목 옆 그림 {} · 오른쪽 위 묶음 값 그림 {}",
                (body as f32 * 1.35).round(), (sm as f32 * 1.3).round(), title + sm, (body as f32 * 1.35).round());
            ReleaseDC(o.hwnd, dc);
        });
    }
}

#[cfg(test)]
mod paint_cost {
    use super::*;
    /// 그리기 한 번에 드는 시간 (결과 창 10줄 + 그림). `ICON_DIR=… cargo test --release paint_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn paint_cost() {
        use crate::search::{Listing, SearchResult};
        use crate::watcher::Game;
        if let Ok(icons) = std::env::var("ICON_DIR") {
            for (c, f) in [("chaos", "currencyrerollrare"), ("divine", "currencymodvalues")] {
                crate::icons::install_for_test(Game::Poe1, c, &std::path::Path::new(&icons).join("p1").join(format!("{f}.dds")));
            }
        }
        assert!(Overlay::create(1.0));
        let l = |a: f64, c: &str, pv: Option<f64>| Listing {
            amount: a, currency: c.into(), indexed: "2026-12-01T05:00:00Z".into(), type_line: String::new(),
            pivot_amount: pv, pivot_ko: "카오스", pivot_cur: "chaos", currency_name: "카오스 오브".into(), detail: None,
        };
        let r = SearchResult {
            ninja: None,
            game: Game::Poe1, label: "죄인 삼각모".into(), league: "Covens".into(), total: 128,
            listings: (0..10).map(|i| if i % 3 == 2 { l(1.0, "divine", Some(180.0)) } else { l(3.0 + i as f64, "chaos", Some(3.0)) }).collect(),
            web_url: String::new(), note: String::new(), status_text: "온라인".into(), criteria: vec!["최대 생명력 +80 이상".into()],
        };
        with(|o| unsafe {
            let t = std::time::Instant::now();
            for _ in 0..20 { o.show_results(&r); }
            let lay = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
            let (w, h) = o.size;
            let screen = GetDC(null_mut());
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp as _);
            let t = std::time::Instant::now();
            for _ in 0..50 { o.paint(mem); }
            let pt = t.elapsed().as_secs_f64() * 1000.0 / 50.0;
            SelectObject(mem, old); DeleteObject(bmp as _); DeleteDC(mem); ReleaseDC(null_mut(), screen);
            o.hide();
            println!("결과 창 10줄: 배치(띄우기) {lay:.2}ms · 그리기 {pt:.2}ms ({w}×{h})");
        });
    }
}
