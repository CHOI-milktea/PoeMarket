//! 커서 아래 아이템 복사: 게임에 Ctrl+C를 보내고 클립보드가 바뀌기를 기다린다
//! (파이썬판 copy_item_text / send_ctrl_c / search_once와 같은 규칙).
//!
//! 작업 스레드에서 부른다 — 최대 수백 ms 기다리므로 메인 스레드(마우스 후크가 도는 곳)에서
//! 부르면 그동안 컴퓨터 전체의 마우스가 멈춘다.

use std::ptr::{copy_nonoverlapping, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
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

/// 게임에 아이템 복사(Ctrl+C)를 보낸다. 게임이 앞에 없으면 아무것도 보내지 않는다
/// (다른 창에 Ctrl+C가 들어가면 위험).
///
/// Ctrl은 사용자가 누르고 있어도 항상 같이 보낸다 — '누르고 있으면 C만'으로 하면 그 찰나에
/// 손을 떼는 순간 맨 C가 들어가 상태창이 열린다. 한 번의 SendInput에 Ctrl↓ C↓ C↑를 함께
/// 넣으면 끼어들 틈이 없다. Ctrl↑는 우리가 눌러 준 경우에만 — 사용자가 누르고 있는데 떼 주면
/// 그 뒤로 Ctrl+클릭이 먹지 않는다. 판단은 주입 '전' 상태로 한다.
fn send_ctrl_c() -> bool {
    if foreground_game().is_none() {
        return false;
    }
    let held = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } as u16 & 0x8000 != 0;
    let mut events = vec![key(VK_CONTROL, false), key(VK_C, false), key(VK_C, true)];
    if !held {
        events.push(key(VK_CONTROL, true));
    }
    unsafe { SendInput(events.len() as u32, events.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    true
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
    if !send_ctrl_c() {
        return Copied::Unknown;
    }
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

/// 커서 아래 아이템 텍스트. 사용자의 클립보드는 원래대로 돌려 둔다.
pub fn item_under_cursor() -> Option<String> {
    if foreground_game().is_none() {
        return None; // 게임이 앞에 있을 때만 (다른 창에 Ctrl+C 금지)
    }
    let saved = read_text();
    let mut got = None;
    for _ in 0..4 {
        // 게임이 늦게 답하는 경우가 있어 잠깐 더 본다 (보류일 때만 다시)
        match copy_once() {
            Copied::Item(t) => {
                got = Some(t);
                break;
            }
            Copied::Empty => break,
            Copied::Unknown => std::thread::sleep(Duration::from_millis(40)),
        }
    }
    if !saved.is_empty() {
        set_text(&saved);
    }
    got
}
