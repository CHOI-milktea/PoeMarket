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

/// 설정·캐시·로그를 둘 곳 = 실행 파일이 있는 폴더.
pub fn app_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
    })
}

/// 파일을 새로 만들어 쓴다: 그 자리에 있던 것(링크 포함)은 먼저 지우고, 새 파일로만 만든다.
/// 이 프로그램은 관리자 권한이라, 일반 권한으로도 쓸 수 있는 곳(임시 폴더 등)에 이름이 정해진 파일을
/// 그냥 쓰면 미리 놓아 둔 링크를 따라 엉뚱한 파일을 덮어쓸 수 있다. create_new는 링크를 따라가지 않고,
/// 지운 사이에 누가 다시 놓아 두면 실패한다.
pub fn write_fresh(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(bytes)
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

#[cfg(test)]
mod tests {
    /// 있던 파일은 새것으로 바뀌고, 그 자리가 다른 파일로 이어진 링크여도 링크 너머는 건드리지 않는다
    /// (심볼릭 링크는 만들 권한이 필요해 하드 링크로 본다 — 둘 다 '그 이름을 지우고 새로 만든다'로 막힌다)
    #[test]
    fn write_fresh_does_not_follow_links() {
        let dir = std::env::temp_dir().join(format!("poemarket_write_fresh_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (target, link) = (dir.join("target.txt"), dir.join("link.txt"));
        std::fs::write(&target, b"keep").unwrap();
        std::fs::hard_link(&target, &link).unwrap();
        super::write_fresh(&link, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        assert_eq!(std::fs::read(&link).unwrap(), b"new");
        super::write_fresh(&link, b"again").unwrap(); // 있던 파일 다시 쓰기
        assert_eq!(std::fs::read(&link).unwrap(), b"again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
