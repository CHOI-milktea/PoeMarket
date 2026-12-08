//! 게임 켜짐·꺼짐 감지 (파이썬판 GameWatcher와 같은 방식).
//!
//! 켜짐: 셸 훅. 최상위 창이 생기거나/앞으로 나오거나/제목이 바뀌면 메인 창으로 메시지가
//!       하나 온다 → 그 창 제목만 보고 POE가 아니면 버린다 (main.rs의 wndproc).
//! 꺼짐: 게임 프로세스 핸들을 잡고 WaitForSingleObject로 잠드는 스레드. 끝나면 OS가 깨우고,
//!       메인 창에 WM_APP_GAME_EXIT를 보낸다.
//! 안전망: 셸 훅이 놓친 경우(탐색기 재시작 등)를 위해 메인 창 타이머로 10초마다 `look()`.

use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
};

use crate::util::window_title;
use crate::WM_APP_GAME_EXIT;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Game {
    Poe1,
    Poe2,
}

impl Game {
    pub fn label(self) -> &'static str {
        match self {
            Game::Poe1 => "POE1",
            Game::Poe2 => "POE2",
        }
    }
    pub fn code(self) -> isize {
        match self {
            Game::Poe1 => 1,
            Game::Poe2 => 2,
        }
    }
    pub fn from_code(c: isize) -> Option<Game> {
        match c {
            1 => Some(Game::Poe1),
            2 => Some(Game::Poe2),
            _ => None,
        }
    }
}

pub fn game_of_title(title: &str) -> Option<Game> {
    match title {
        "Path of Exile" => Some(Game::Poe1),
        "Path of Exile 2" => Some(Game::Poe2),
        _ => None,
    }
}

/// 앞에 있는 창이 POE면 그 게임.
pub fn foreground_game() -> Option<(HWND, Game)> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    game_of_title(&window_title(hwnd)).map(|g| (hwnd, g))
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd) != 0 {
        if let Some(g) = game_of_title(&window_title(hwnd)) {
            let out = &mut *(lparam as *mut Vec<(HWND, Game)>);
            out.push((hwnd, g));
        }
    }
    1
}

/// 지금 하고 있는 게임. 앞에 있는 게임이 가장 확실하고, 아니면 켜져 있는 게임 하나.
/// 둘 다 켜져 있는데 어느 쪽도 앞에 없으면 고르지 않는다.
pub fn look() -> Option<(HWND, Game)> {
    if let Some(hit) = foreground_game() {
        return Some(hit);
    }
    let mut found: Vec<(HWND, Game)> = Vec::new();
    unsafe { EnumWindows(Some(collect), &mut found as *mut _ as LPARAM) };
    let first = *found.first()?;
    if found.iter().all(|(_, g)| *g == first.1) {
        Some(first)
    } else {
        None
    }
}

pub fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

/// 그 프로세스가 끝날 때까지 기다렸다가 메인 창에 알리는 스레드를 띄운다.
/// 폴링이 없다 — 스레드는 WaitForSingleObject 안에서 잠들어 있고 OS가 깨운다.
pub fn watch_exit(pid: u32, game: Game, notify: HWND) -> bool {
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    // 포인터는 스레드 사이에 못 넘기므로 정수로 넘긴다
    let (h, target) = (handle as isize, notify as isize);
    std::thread::Builder::new()
        .name("game-exit".into())
        .stack_size(64 * 1024) // 기다리기만 하는 스레드라 작게
        .spawn(move || unsafe {
            let ended = WaitForSingleObject(h as _, INFINITE) == WAIT_OBJECT_0;
            CloseHandle(h as _);
            if ended {
                PostMessageW(target as HWND, WM_APP_GAME_EXIT, pid as usize, game.code());
            }
        })
        .is_ok()
}
