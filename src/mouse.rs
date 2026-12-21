//! 마우스 조합: 조회 버튼 단독 / + 휠 / + 휠 클릭.
//!
//!   보조 버튼 단독      → WM_APP_SEARCH  (뗄 때, 조합으로 쓰이지 않았을 때만.
//!                          '누를 때 바로 조회'면 누를 때 — 그 뒤 휠은 방금 뜬 창의 글자 크기, 휠 클릭은 설정 창)
//!   보조 버튼 + 휠 굴림 → WM_APP_FONT    (wparam 1 = 위, 0 = 아래)
//!   보조 버튼 + 휠 클릭 → WM_APP_LEAGUE
//!
//! 후크(WH_MOUSE_LL)가 아니라 Raw Input으로 입력을 '받아 보기만' 한다 (2026-12-10). 후크는 받을 이벤트를 고를 수
//! 없어 마우스 이동까지 전부 우리 응답을 기다렸고, 우리 프로그램이나 Windows가 잠깐만 밀려도 PC 전체 마우스가
//! 멈췄다. Raw Input은 입력의 사본을 메시지로 받을 뿐이라 우리가 멈춰도 마우스는 멈추지 않는다.
//! 대신 이벤트를 막지 못한다 — 보조 버튼을 누른 채 굴린 휠·휠 클릭도 게임에 그대로 간다.
//!
//! 받는 곳은 전용 스레드의 메시지 전용 창이다 — 마우스 이동마다 오는 WM_INPUT이 메인 스레드 큐를 채우지 않게,
//! 메인 스레드가 바빠도 버튼을 놓치지 않게. 결과는 PostMessage로 메인 창에 보낸다.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK,
    RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, HWND_MESSAGE, MSG, WM_CLOSE, WM_INPUT, WNDCLASSW,
};

use crate::{WM_APP_FONT, WM_APP_LEAGUE, WM_APP_SEARCH};

const XBUTTON1: u32 = 1;
const XBUTTON2: u32 = 2;

// RAWMOUSE.usButtonFlags (windows-sys 0.59에 상수가 없다)
const RI_MOUSE_MIDDLE_BUTTON_DOWN: u16 = 0x0010;
const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
const RI_MOUSE_BUTTON_4_UP: u16 = 0x0080;
const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
const RI_MOUSE_BUTTON_5_UP: u16 = 0x0200;
const RI_MOUSE_WHEEL: u16 = 0x0400;

static WIN: AtomicPtr<c_void> = AtomicPtr::new(null_mut()); // 입력을 받는 메시지 전용 창 (켜져 있을 때만)
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static TARGET: AtomicPtr<c_void> = AtomicPtr::new(null_mut()); // 결과를 보낼 메인 창
static BUTTON: AtomicU32 = AtomicU32::new(XBUTTON1);
static DOWN: AtomicBool = AtomicBool::new(false);
static USED: AtomicBool = AtomicBool::new(false); // 이번 누름이 조합으로 쓰였는가
static ON_PRESS: AtomicBool = AtomicBool::new(false); // 누를 때 바로 조회 (끄면 뗄 때)
/// 받은 마우스 입력 수 (시험에서 입력이 실제로 들어오는지 본다)
static EVENTS: AtomicU32 = AtomicU32::new(0);

pub fn set_button(name: &str) {
    let b = if name.eq_ignore_ascii_case("mouse5") { XBUTTON2 } else { XBUTTON1 };
    BUTTON.store(b, Ordering::Relaxed);
}

/// 조회를 누를 때 보낼지 (false면 뗄 때, 조합으로 쓰이지 않았을 때만)
pub fn set_on_press(on: bool) {
    ON_PRESS.store(on, Ordering::Relaxed);
}

pub fn button_label(name: &str) -> &'static str {
    if name.eq_ignore_ascii_case("mouse5") { "마우스 앞으로 버튼" } else { "마우스 뒤로 버튼" }
}

pub fn is_on() -> bool {
    !WIN.load(Ordering::Relaxed).is_null()
}

/// 입력 받기를 시작한다 (이미 켜져 있으면 그대로). 전용 스레드가 창을 만들고 등록할 때까지 기다린다.
pub fn start(target: HWND) -> bool {
    let mut thread = THREAD.lock().unwrap();
    if is_on() {
        return true;
    }
    TARGET.store(target, Ordering::Relaxed);
    DOWN.store(false, Ordering::Relaxed);
    USED.store(false, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new().name("mouse-input".into()).spawn(move || run(tx));
    let Ok(handle) = handle else { return false };
    match rx.recv() {
        Ok(true) => {
            *thread = Some(handle);
            true
        }
        _ => {
            let _ = handle.join();
            false
        }
    }
}

/// 입력 받기를 멈춘다. 게임이 없을 땐 마우스 이동마다 깨어날 필요가 없으니 꺼 둔다.
pub fn stop() {
    let mut thread = THREAD.lock().unwrap();
    let win = WIN.swap(null_mut(), Ordering::Relaxed);
    let closing = !win.is_null() && unsafe { PostMessageW(win, WM_CLOSE, 0, 0) } != 0;
    if let Some(h) = thread.take() {
        // 창을 닫고 등록을 푸는 것뿐이라 바로 끝난다. 닫으라는 메시지를 못 보냈으면 기다리지 않는다 (영영 안 끝난다) —
        // 스레드는 프로세스가 끝날 때 같이 정리된다
        if closing || h.is_finished() {
            let _ = h.join();
        }
    }
}

/// 전용 스레드: 메시지 전용 창을 만들고 마우스 Raw Input을 받는다 (창이 앞에 없어도 받게 INPUTSINK)
fn run(ready: std::sync::mpsc::Sender<bool>) {
    unsafe {
        let class: Vec<u16> = "PoeMarketMouseInput\0".encode_utf16().collect();
        let hinst = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc); // 두 번째부터는 이미 있다고 실패한다 — 그대로 쓴다
        let hwnd = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), hinst, std::ptr::null());
        if hwnd.is_null() {
            let _ = ready.send(false);
            return;
        }
        // 일반 데스크톱 마우스 (Usage Page 1, Usage 2)
        let dev = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        if RegisterRawInputDevices(&dev, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
            DestroyWindow(hwnd);
            let _ = ready.send(false);
            return;
        }
        WIN.store(hwnd, Ordering::Relaxed);
        let _ = ready.send(true);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
        // 뜻밖에 끝났으면 꺼진 걸로 해 둔다 (다음 게임 확인 때 다시 켠다)
        let _ = WIN.compare_exchange(hwnd, null_mut(), Ordering::Relaxed, Ordering::Relaxed);
    }
}

fn post(msg: u32, wparam: WPARAM) {
    let hwnd = TARGET.load(Ordering::Relaxed);
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, msg, wparam, 0) };
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => {
            let mut raw: RAWINPUT = std::mem::zeroed();
            let mut size = std::mem::size_of::<RAWINPUT>() as u32;
            let got = GetRawInputData(
                lparam as HRAWINPUT,
                RID_INPUT,
                &mut raw as *mut RAWINPUT as *mut c_void,
                &mut size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            );
            if got != u32::MAX && got > 0 && raw.header.dwType == RIM_TYPEMOUSE {
                let b = raw.data.mouse.Anonymous.Anonymous;
                on_buttons(b.usButtonFlags, b.usButtonData);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam) // WM_INPUT은 정리를 위해 넘겨야 한다
        }
        WM_CLOSE => {
            let dev = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_REMOVE, hwndTarget: null_mut() };
            RegisterRawInputDevices(&dev, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
            DestroyWindow(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 한 번의 입력에 버튼 변화가 여러 개 겹쳐 올 수 있다 (예: 뗌과 휠). 누름 → 휠·휠 클릭 → 뗌 순으로 본다
fn on_buttons(flags: u16, data: u16) {
    EVENTS.fetch_add(1, Ordering::Relaxed);
    if flags == 0 {
        return; // 이동만
    }
    let (down_flag, up_flag) = if BUTTON.load(Ordering::Relaxed) == XBUTTON2 {
        (RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP)
    } else {
        (RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP)
    };
    if flags & down_flag != 0 {
        DOWN.store(true, Ordering::Relaxed);
        USED.store(false, Ordering::Relaxed);
        if ON_PRESS.load(Ordering::Relaxed) {
            post(WM_APP_SEARCH, 0);
        }
    }
    if DOWN.load(Ordering::Relaxed) {
        if flags & RI_MOUSE_WHEEL != 0 {
            let delta = data as i16;
            if delta != 0 {
                USED.store(true, Ordering::Relaxed);
                post(WM_APP_FONT, if delta > 0 { 1 } else { 0 });
            }
        }
        if flags & RI_MOUSE_MIDDLE_BUTTON_DOWN != 0 {
            USED.store(true, Ordering::Relaxed);
            post(WM_APP_LEAGUE, 0);
        }
    }
    if flags & up_flag != 0 {
        if DOWN.load(Ordering::Relaxed) && !USED.load(Ordering::Relaxed) && !ON_PRESS.load(Ordering::Relaxed) {
            post(WM_APP_SEARCH, 0);
        }
        DOWN.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 버튼 판정: 단독 / + 휠 / + 휠 클릭 (메인 창이 없으니 보내기는 건너뛰고 상태만 본다)
    #[test]
    fn combos() {
        TARGET.store(null_mut(), Ordering::Relaxed);
        BUTTON.store(XBUTTON1, Ordering::Relaxed);
        on_buttons(RI_MOUSE_BUTTON_4_DOWN, 0);
        assert!(DOWN.load(Ordering::Relaxed) && !USED.load(Ordering::Relaxed));
        on_buttons(0, 0); // 이동
        assert!(!USED.load(Ordering::Relaxed));
        on_buttons(RI_MOUSE_WHEEL, 120);
        assert!(USED.load(Ordering::Relaxed));
        on_buttons(RI_MOUSE_BUTTON_4_UP, 0);
        assert!(!DOWN.load(Ordering::Relaxed));
        // 다른 보조 버튼은 무시
        on_buttons(RI_MOUSE_BUTTON_5_DOWN, 0);
        assert!(!DOWN.load(Ordering::Relaxed));
    }

    /// 실제로 켜고 끄기: 등록이 되는지, 0만큼 움직이는 가짜 입력이 들어오는지, 다시 켤 수 있는지.
    /// 커서는 움직이지 않는다. cargo test -- --ignored raw_input_live
    #[test]
    #[ignore]
    fn raw_input_live() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE, MOUSEEVENTF_MOVE};
        for round in 0..2 {
            assert!(start(null_mut()), "{round}번째 켜기");
            assert!(is_on());
            let before = EVENTS.load(Ordering::Relaxed);
            let mut input: INPUT = unsafe { std::mem::zeroed() };
            input.r#type = INPUT_MOUSE;
            input.Anonymous.mi.dwFlags = MOUSEEVENTF_MOVE; // dx = dy = 0
            unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
            let t = std::time::Instant::now();
            while EVENTS.load(Ordering::Relaxed) == before && t.elapsed().as_millis() < 1000 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(EVENTS.load(Ordering::Relaxed) > before, "{round}번째: 입력이 안 들어옴");
            stop();
            assert!(!is_on());
        }
    }
}
