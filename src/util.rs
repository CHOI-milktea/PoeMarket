//! 공통 도우미: Win32 문자열 변환, 실행 폴더, 로그, 메모리 측정.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;

/// 러스트 문자열 → 끝에 0이 붙은 UTF-16 (Win32 `PCWSTR`용).
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 고정 길이 UTF-16 칸(NOTIFYICONDATAW.szTip 등)에 넣는다. 넘치면 자른다.
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for c in s.encode_utf16() {
        if n + 1 >= dst.len() {
            break;
        }
        dst[n] = c;
        n += 1;
    }
    dst[n] = 0;
}

pub fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// 설정·캐시·로그를 둘 곳 = 실행 파일이 있는 폴더 (파이썬판 paths.APP_DIR와 같다).
pub fn app_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
    })
}

pub fn log_path() -> PathBuf {
    app_dir().join("poemarket.log")
}

static LOG: Mutex<Option<File>> = Mutex::new(None);

/// 로그 파일을 새로 연다 (실행할 때마다 덮어쓴다).
pub fn log_init() {
    if let Ok(f) = File::create(log_path()) {
        *LOG.lock().unwrap() = Some(f);
    }
}

pub fn log_line(text: &str) {
    if let Ok(mut guard) = LOG.lock() {
        if let Some(f) = guard.as_mut() {
            let _ = writeln!(f, "{text}");
            let _ = f.flush();
        }
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::util::log_line(&format!($($arg)*)) };
}

/// (작업 집합 MB, 전용 커밋 MB). 작업 관리자 '세부 정보'의 '커밋 크기'가 후자다.
pub fn memory_mb() -> (f64, f64) {
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) == 0 {
            return (0.0, 0.0);
        }
        let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
        (mb(pmc.WorkingSetSize), mb(pmc.PagefileUsage))
    }
}
