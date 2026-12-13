//! 커서 아래 아이템 복사: 게임에 Ctrl+C를 보내고 클립보드가 바뀌기를 기다린다.
//!
//! 작업 스레드에서 부른다 — 최대 수백 ms 기다리므로 메인 스레드에서 부르면 그동안 창·알림이 멈춘다.

use std::ptr::{copy_nonoverlapping, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    MAPVK_VK_TO_VSC, VK_CONTROL,
};

use crate::item::looks_like_item;
use crate::watcher::foreground_game;

/// 우리가 보낸 키에 남기는 표식 (키보드 후크가 생기면 이 값을 보고 무시한다)
pub const INJECT_TAG: usize = 0x504F_4531;
const VK_C: u16 = 0x43;

// ---------------- 클립보드 ----------------

fn open() -> bool {
    // 게임이 클립보드를 잠깐 점유할 수 있어 재시도
    for _ in 0..10 {
        if unsafe { OpenClipboard(null_mut()) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

pub fn read_text() -> String {
    if !open() {
        return String::new();
    }
    let mut out = String::new();
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT as u32) != 0 {
            let h = GetClipboardData(CF_UNICODETEXT as u32);
            if !h.is_null() {
                let p = GlobalLock(h) as *const u16;
                if !p.is_null() {
                    let mut n = 0usize;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    out = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                    GlobalUnlock(h);
                }
            }
        }
        CloseClipboard();
    }
    out
}

/// 사용자의 원래 클립보드를 되돌릴 때 쓴다.
pub fn set_text(text: &str) {
    if text.is_empty() || !open() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                GlobalUnlock(h);
                EmptyClipboard();
                SetClipboardData(CF_UNICODETEXT as u32, h); // 성공하면 클립보드가 메모리를 가진다
            }
        }
        CloseClipboard();
    }
}

// ---------------- Ctrl+C 보내기 ----------------

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: INJECT_TAG,
            },
        },
    }
}

fn send(events: &[INPUT]) {
    unsafe { SendInput(events.len() as u32, events.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
}

/// 키 사이 간격 ms (설정 copy_key_gap_ms, 0 = 한 번에) — 게임이 한 프레임 안에 눌렀다 뗀 C를 놓치거나,
/// C를 볼 때 Ctrl을 아직 못 본 경우를 막는다
static GAP_MS: AtomicU32 = AtomicU32::new(0);
/// 설정 창 숫자 칸의 최대 (한 프레임이 길어도 30ms면 넉넉하다)
pub const KEY_GAP_MAX: i32 = 30;

/// 설정 '복사 키 사이 간격' (copy_key_gap_ms, 기본 0)
pub fn set_key_gap(ms: f64) {
    GAP_MS.store(ms.clamp(0.0, KEY_GAP_MAX as f64) as u32, Ordering::Relaxed);
}

/// 게임에 아이템 복사(Ctrl+C)를 보낸다: Ctrl↓ C↓ C↑ (기본은 한 번에, copy_key_gap_ms가 있으면 사이마다 그만큼).
/// 게임이 앞에 없으면 아무것도 보내지 않는다 (다른 창에 Ctrl+C가 들어가면 위험). 돌려준 값이 true면 Ctrl을
/// 우리가 눌렀다 — 복사가 끝난 뒤(클립보드가 바뀌거나 대기가 끝나면) release_ctrl로 뗀다.
///
/// 예전엔 Ctrl↓ C↓ C↑ Ctrl↑를 한 번에 보내 게임이 잠깐 늦으면(입력 칸 포커스 처리 등) C를 처리하는 때에
/// Ctrl이 이미 떼어져 맨 C로 받거나 복사가 가끔 씹혔다 → Ctrl은 복사가 끝날 때까지 누른 채로 (2026-12-13).
/// 키 사이 간격은 그래도 씹힐 때 켜는 설정으로 (사용자 결정 — 기본은 대기 없이).
/// Ctrl은 사용자가 누르고 있어도 항상 같이 보낸다 — '누르고 있으면 C만'으로 하면 그 찰나에 손을 떼는 순간
/// 맨 C가 들어간다. Ctrl↑는 우리가 눌러 준 경우에만 — 사용자가 누르고 있는데 떼 주면 그 뒤로 Ctrl+클릭이 먹지 않는다.
fn send_ctrl_c() -> Option<bool> {
    foreground_game()?;
    let held = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } as u16 & 0x8000 != 0;
    let gap = GAP_MS.load(Ordering::Relaxed);
    if gap > 0 {
        let gap = Duration::from_millis(gap as u64);
        send(&[key(VK_CONTROL, false)]);
        std::thread::sleep(gap);
        send(&[key(VK_C, false)]);
        std::thread::sleep(gap);
        send(&[key(VK_C, true)]);
    } else {
        send(&[key(VK_CONTROL, false), key(VK_C, false), key(VK_C, true)]);
    }
    Some(!held)
}

fn release_ctrl(pressed: bool) {
    if pressed {
        send(&[key(VK_CONTROL, true)]);
    }
}

// ---------------- 복사 대기 ----------------

/// 게임이 복사에 답하는 데 걸린 시간 (최근 10번). 대기 시간을 여기에 맞춘다 —
/// 빈 공간에서는 이 대기가 곧 반응 속도다.
static SEEN: Mutex<Vec<f64>> = Mutex::new(Vec::new());
const COPY_MIN: f64 = 0.02;
const COPY_MAX: f64 = 0.12;
const COPY_START: f64 = 0.06;

fn copy_timeout() -> f64 {
    let seen = SEEN.lock().unwrap();
    match seen.iter().cloned().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v)))) {
        None => COPY_START,
        Some(max) => (max * 2.0).clamp(COPY_MIN, COPY_MAX),
    }
}

pub enum Copied {
    /// 커서 아래에 아이템이 있다
    Item(String),
    /// 클립보드가 그대로 = 빈 공간
    Empty,
    /// 판정 보류 (게임이 앞에 없거나, 바뀐 내용이 아이템 텍스트가 아님)
    Unknown,
}

fn copy_once() -> Copied {
    let before = unsafe { GetClipboardSequenceNumber() };
    let Some(pressed) = send_ctrl_c() else {
        return Copied::Unknown;
    };
    let got = wait_copy(before);
    release_ctrl(pressed);
    got
}

/// 클립보드가 바뀌기를 기다린다 (Ctrl은 누른 채로)
fn wait_copy(before: u32) -> Copied {
    let start = Instant::now();
    let deadline = Duration::from_secs_f64(copy_timeout());
    while start.elapsed() < deadline {
        // 내용을 열지 않고 '변경 번호'만 본다 — 1ms 간격으로 봐도 부담이 없다
        if unsafe { GetClipboardSequenceNumber() } != before {
            {
                let mut seen = SEEN.lock().unwrap();
                seen.push(start.elapsed().as_secs_f64());
                let n = seen.len();
                if n > 10 {
                    seen.drain(..n - 10);
                }
            }
            let text = read_text();
            return if looks_like_item(&text) { Copied::Item(text) } else { Copied::Unknown };
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Copied::Empty
}

// ---------------- 컨트롤러 사용 (config.json controller_copy — 설정 창엔 없고 파일에서만 켠다) ----------------

/// 컨트롤러로 게임 입력 포커스가 다른 곳(검색 칸 등)에 가 있으면 게임이 커서 아래 아이템 정보를 내려 두어
/// 복사에 답하지 않는다 — 마우스를 움직여 아이템 정보를 다시 띄워야 복사된다 (2026-12-13 사용자 확인).
/// 켜 두면 복사가 안 됐을 때 커서를 화면 왼쪽 위(0, 0)로 보냈다가 제자리로 돌려놓고 한 번 더 복사한다
/// (조금 옮기는 것으로는 아이템 정보가 다시 뜨지 않는다 — 아이템에서 완전히 벗어나야).
static NUDGE: AtomicBool = AtomicBool::new(false);
/// 옮긴 뒤·돌려놓은 뒤 게임이 커서를 보고 아이템 정보를 다시 띄울 때까지
const NUDGE_WAIT: Duration = Duration::from_millis(50);

pub fn set_nudge(on: bool) {
    NUDGE.store(on, Ordering::Relaxed);
}

/// 커서를 (0, 0)에 보냈다가 제자리로 — SetCursorPos로 위치만 바꾼다 (2026-12-13 사용자 시험에서 이걸로 됨)
fn nudge_cursor() {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return;
    }
    unsafe { SetCursorPos(0, 0) };
    std::thread::sleep(NUDGE_WAIT);
    unsafe { SetCursorPos(pt.x, pt.y) };
    std::thread::sleep(NUDGE_WAIT);
}

/// 복사해 본다 (게임이 늦게 답하면 보류일 때만 잠깐 더)
fn try_copy() -> Option<String> {
    for _ in 0..4 {
        match copy_once() {
            Copied::Item(t) => return Some(t),
            Copied::Empty => return None,
            Copied::Unknown => std::thread::sleep(Duration::from_millis(40)),
        }
    }
    None
}

/// 커서 아래 아이템 텍스트. 사용자의 클립보드는 원래대로 돌려 둔다.
pub fn item_under_cursor() -> Option<String> {
    if foreground_game().is_none() {
        return None; // 게임이 앞에 있을 때만 (다른 창에 Ctrl+C 금지)
    }
    let saved = read_text();
    let mut got = try_copy();
    if got.is_none() && NUDGE.load(Ordering::Relaxed) && foreground_game().is_some() {
        nudge_cursor();
        got = try_copy();
        crate::log!("컨트롤러 복사: 커서를 구석에 보냈다가 다시 복사 → {}", if got.is_some() { "됨" } else { "안 됨" });
    }
    if !saved.is_empty() {
        set_text(&saved);
    }
    got
}
