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

/// 로그 파일을 새로 연다. 지난 실행의 로그는 poemarket.prev.log로 하나 남긴다 — 업데이트 때 꺼진 쪽(옛 버전)의
/// 기록을 보려고 (2026-12-09). 업데이트면 옛 프로세스가 끝난 뒤에 불러야 한다 (쓰는 중인 파일은 옮길 수 없다)
pub fn log_init() {
    let path = log_path();
    let _ = std::fs::rename(&path, app_dir().join("poemarket.prev.log"));
    if let Ok(f) = File::create(path) {
        *LOG.lock().unwrap() = Some(f);
    }
}

/// 줄마다 시각(시:분:초.밀리초)을 붙인다 — 단계마다 몇 ms 걸렸는지 보이게
pub fn log_line(text: &str) {
    let t = unsafe {
        let mut st = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        st
    };
    if let Ok(mut guard) = LOG.lock() {
        if let Some(f) = guard.as_mut() {
            let stamp = format!("{:02}:{:02}:{:02}.{:03}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
            for (i, line) in text.lines().enumerate() {
                // 여러 줄이면 둘째 줄부터는 시각 자리를 비워 둔다
                let _ = writeln!(f, "{} {line}", if i == 0 { stamp.as_str() } else { "            " });
            }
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

/// 전용 작업 집합 MB — 작업 관리자 '프로세스' 탭의 '메모리' 칸이 이 값이다 (이 앱만 RAM에 올려 둔 양).
/// 작업 집합(memory_mb의 앞 값)은 다른 프로그램과 같이 쓰는 DLL 페이지까지 세어 훨씬 크게 나온다.
/// 윈도 10 1809 이전이면 None
pub fn private_ws_mb() -> Option<f64> {
    use windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2;
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS, pmc.cb) == 0 {
            return None;
        }
        Some(pmc.PrivateWorkingSetSize as f64 / (1024.0 * 1024.0))
    }
}

/// 비어 있는 힙 메모리를 운영체제에 돌려준다 — 게임을 꺼 시세 데이터를 내린 뒤.
/// HeapCompact만으로는 시세를 받던 스레드들이 남긴 빈 칸(수~수십 MB)이 커밋으로 남는다:
/// 힙에서 실제로 쓰는 것은 0.3 MB인데 커밋 6–17 MB (2026-12-15 재 봄). HeapOptimizeResources(윈도 8.1+)는
/// 모든 힙의 빈 메모리를 최대한 돌려준다. 못 하는 윈도면 HeapCompact만
pub fn give_back_heap() {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact, HeapOptimizeResources, HeapSetInformation};
    #[repr(C)]
    struct OptimizeInfo {
        version: u32,
        flags: u32,
    }
    let info = OptimizeInfo { version: 1, flags: 0 };
    unsafe {
        HeapCompact(GetProcessHeap(), 0);
        HeapSetInformation(std::ptr::null_mut(), HeapOptimizeResources, &info as *const _ as *const _, std::mem::size_of::<OptimizeInfo>());
    }
}

/// 프로세스의 모든 힙에서 실제로 쓰는 양 (MB): (전체, 기본 힙). 남은 커밋이 살아 있는 데이터인지 빈 공간인지 가르려고
/// 쉬는 상태로 바뀔 때 로그에 적는다 — 그때는 힙이 작아 훑는 데 몇 ms
pub fn heap_in_use_mb() -> (f64, f64) {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, GetProcessHeaps, HeapLock, HeapUnlock, HeapWalk, PROCESS_HEAP_ENTRY};
    let (mut all, mut main_busy) = (0usize, 0usize);
    unsafe {
        let mut hs = vec![std::ptr::null_mut(); 64];
        let n = (GetProcessHeaps(hs.len() as u32, hs.as_mut_ptr()) as usize).min(hs.len());
        let main = GetProcessHeap();
        for &h in &hs[..n] {
            if HeapLock(h) == 0 {
                continue;
            }
            let mut busy = 0usize;
            let mut e: PROCESS_HEAP_ENTRY = std::mem::zeroed();
            while HeapWalk(h, &mut e) != 0 {
                if e.wFlags & 0x0004 != 0 {
                    busy += e.cbData as usize; // PROCESS_HEAP_ENTRY_BUSY
                }
            }
            HeapUnlock(h);
            all += busy;
            if h == main {
                main_busy = busy;
            }
        }
    }
    (all as f64 / 1048576.0, main_busy as f64 / 1048576.0)
}

/// 작업 집합(지금 RAM에 올라와 있는 쪽)을 비운다 — 게임을 꺼 쉬는 상태가 될 때 한 번.
/// 작업 관리자 '메모리'(전용 작업 집합)가 이 안에 든다. 비운 쪽은 다시 쓰일 때 디스크에서 다시 올라온다 (게임을 다시 켤 때 수 ms)
pub fn trim_working_set() {
    unsafe {
        windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(GetCurrentProcess());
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

/// 스레드 우선순위. 메인 스레드는 가벼운 메시지 처리(창·알림)만 하니 높여 두고, 기다리는 사람이 없는 배경 준비는 낮춘다
/// (예전 마우스 후크 시절 응답이 밀려 마우스가 버벅였던 일에서, 2026-12-09).
/// 조회·검색 스레드는 보통 그대로 (게임과 CPU를 다투다 결과가 늦게 뜨지 않게)
pub fn main_thread_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

/// 배경 준비 스레드 (시세·정의 준비, 품목 그림 꺼내기, 업데이트 받기) — main_thread_priority 참고
pub fn background_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}
