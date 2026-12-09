//! 마우스 조합: 조회 버튼 단독 / + 휠 / + 휠 클릭.
//!
//!   보조 버튼 단독      → WM_APP_SEARCH  (뗄 때, 조합으로 쓰이지 않았을 때만)
//!   보조 버튼 + 휠 굴림 → WM_APP_FONT    (wparam 1 = 위, 0 = 아래)
//!   보조 버튼 + 휠 클릭 → WM_APP_LEAGUE
//!
//! 보조 버튼을 누른 동안의 휠·휠 클릭은 게임에 보내지 않는다. 보조 버튼 자체는 흘려보낸다.
//!
//! 후크는 메인 스레드에 건다 — 저수준 후크 콜백은 건 스레드의 메시지 루프에서 불린다.
//! 메인 스레드는 메시지만 처리하고 무거운 일(통신·파싱)은 작업 스레드가 하므로, 콜백이
//! 밀려 컴퓨터 전체의 마우스가 늦어지는 일이 없다. 콜백은 원자 변수와 PostMessage만 쓴다.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, MSLLHOOKSTRUCT,
    WH_MOUSE_LL, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEWHEEL, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::{WM_APP_FONT, WM_APP_LEAGUE, WM_APP_SEARCH};

const XBUTTON1: u32 = 1;
const XBUTTON2: u32 = 2;

static HOOK: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static TARGET: AtomicPtr<c_void> = AtomicPtr::new(null_mut()); // 결과를 보낼 메인 창
static BUTTON: AtomicU32 = AtomicU32::new(XBUTTON1);
static DOWN: AtomicBool = AtomicBool::new(false);
static USED: AtomicBool = AtomicBool::new(false); // 이번 누름이 조합으로 쓰였는가
/// 마우스 이벤트가 생긴 뒤 이 후크에 오기까지 가장 오래 걸린 시간(ms) — 메인 스레드가 밀리면 PC 전체 마우스가 버벅인다
static MAX_LAG: AtomicU32 = AtomicU32::new(0);

/// 지난번 이후 가장 늦은 후크 응답(ms)을 꺼내고 0으로 (메인 스레드 안전망 타이머가 로그에 남긴다)
pub fn take_max_lag() -> u32 {
    MAX_LAG.swap(0, Ordering::Relaxed)
}

pub fn set_button(name: &str) {
    let b = if name.eq_ignore_ascii_case("mouse5") { XBUTTON2 } else { XBUTTON1 };
    BUTTON.store(b, Ordering::Relaxed);
}

pub fn button_label(name: &str) -> &'static str {
    if name.eq_ignore_ascii_case("mouse5") { "마우스 앞으로 버튼" } else { "마우스 뒤로 버튼" }
}

pub fn is_on() -> bool {
    !HOOK.load(Ordering::Relaxed).is_null()
}

/// 후크를 건다 (이미 걸려 있으면 그대로). 메인 스레드에서만 부른다.
pub fn start(target: HWND) -> bool {
    if is_on() {
        return true;
    }
    TARGET.store(target, Ordering::Relaxed);
    DOWN.store(false, Ordering::Relaxed);
    USED.store(false, Ordering::Relaxed);
    let h = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(proc), GetModuleHandleW(std::ptr::null()), 0) };
    HOOK.store(h, Ordering::Relaxed);
    !h.is_null()
}

/// 후크를 푼다. 걸려 있는 동안엔 컴퓨터 전체의 마우스 이동이 전부 이 콜백을 거친다
/// (받을 이벤트를 고를 수 없다) — 게임이 없을 땐 풀어 둔다.
pub fn stop() {
    let h = HOOK.swap(null_mut(), Ordering::Relaxed);
    if !h.is_null() {
        unsafe { UnhookWindowsHookEx(h) };
    }
}

fn post(msg: u32, wparam: WPARAM) {
    let hwnd = TARGET.load(Ordering::Relaxed);
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, msg, wparam, 0) };
    }
}

unsafe extern "system" fn proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam != 0 {
        let info = &*(lparam as *const MSLLHOOKSTRUCT);
        // 이벤트 시각(info.time)도 GetTickCount 기준이다
        let lag = windows_sys::Win32::System::SystemInformation::GetTickCount().wrapping_sub(info.time);
        if lag < 60_000 {
            MAX_LAG.fetch_max(lag, Ordering::Relaxed);
        }
        let msg = wparam as u32;
        let data = info.mouseData;
        let down = DOWN.load(Ordering::Relaxed);
        match msg {
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                if (data >> 16) == BUTTON.load(Ordering::Relaxed) {
                    if msg == WM_XBUTTONDOWN {
                        DOWN.store(true, Ordering::Relaxed);
                        USED.store(false, Ordering::Relaxed);
                    } else {
                        if down && !USED.load(Ordering::Relaxed) {
                            post(WM_APP_SEARCH, 0);
                        }
                        DOWN.store(false, Ordering::Relaxed);
                    }
                }
            }
            WM_MOUSEWHEEL if down => {
                let delta = (data >> 16) as u16 as i16;
                if delta != 0 {
                    USED.store(true, Ordering::Relaxed);
                    post(WM_APP_FONT, if delta > 0 { 1 } else { 0 });
                }
                return 1; // 게임에 보내지 않는다
            }
            WM_MBUTTONDOWN | WM_MBUTTONUP if down => {
                if msg == WM_MBUTTONDOWN {
                    USED.store(true, Ordering::Relaxed);
                    post(WM_APP_LEAGUE, 0);
                }
                return 1;
            }
            _ => {}
        }
    }
    CallNextHookEx(HOOK.load(Ordering::Relaxed), code, wparam, lparam)
}
