//! 알림 영역(트레이) 아이콘 — 아이콘·풍선 알림·오른쪽 클릭 메뉴.
//! 메시지는 메인 창(main.rs의 wndproc)이 받는다. 여기는 아이콘과 메뉴를 다루는 함수만 있다.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, HICON, IDI_APPLICATION, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::util::{copy_wide, wide};
use crate::WM_APP_TRAY;

pub const TIP: &str = "POE 시세검색";

pub const ID_STATUS: usize = 1001;
pub const ID_LOG: usize = 1002;
pub const ID_CONFIG: usize = 1003;
pub const ID_FOLDER: usize = 1004;
pub const ID_QUIT: usize = 1005;
pub const ID_UPDATE: usize = 1006;
pub const ID_LICENSE: usize = 1007;

fn icon() -> HICON {
    unsafe {
        // 실행 파일에 아이콘 리소스(1번)가 있으면 그것, 없으면 기본 아이콘
        let own = LoadIconW(GetModuleHandleW(null()), 1 as _);
        if !own.is_null() {
            return own;
        }
        LoadIconW(null_mut(), IDI_APPLICATION)
    }
}

fn base(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

pub fn add(hwnd: HWND) -> bool {
    let mut nid = base(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = icon();
    copy_wide(&mut nid.szTip, TIP);
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
}

pub fn remove(hwnd: HWND) {
    let nid = base(hwnd);
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

/// 풍선 알림 (Windows 10/11에선 토스트). 게임 중 방해 금지가 켜져 있으면 알림 센터로만 간다.
pub fn notify(hwnd: HWND, title: &str, text: &str) {
    let mut nid = base(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

/// 오른쪽 클릭 메뉴를 띄우고 고른 항목 번호를 돌려준다 (안 고르면 0).
/// TrackPopupMenu는 안에서 메시지를 돌리므로, 부르는 쪽은 상태를 빌린 채로 부르면 안 된다.
pub fn menu(hwnd: HWND, status: &str) -> usize {
    unsafe {
        let m = CreatePopupMenu();
        let update = format!("업데이트 확인 (지금 v{})", crate::update::current());
        let items: [(u32, usize, &str); 10] = [
            (MF_STRING | MF_GRAYED, 0, status),
            (MF_SEPARATOR, 0, ""),
            (MF_STRING, ID_STATUS, "상태·메모리 보기"),
            (MF_STRING, ID_LOG, "로그 보기"),
            (MF_STRING, ID_CONFIG, "설정 파일 열기 (config.json)"),
            (MF_STRING, ID_FOLDER, "프로그램 폴더 열기"),
            (MF_STRING, ID_UPDATE, &update),
            (MF_STRING, ID_LICENSE, "라이선스 정보"),
            (MF_SEPARATOR, 0, ""),
            (MF_STRING, ID_QUIT, "종료"),
        ];
        let texts: Vec<Vec<u16>> = items.iter().map(|(_, _, t)| wide(t)).collect();
        for ((flags, id, _), text) in items.iter().zip(&texts) {
            AppendMenuW(m, *flags, *id, text.as_ptr());
        }
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd); // 없으면 메뉴 밖을 눌러도 메뉴가 안 닫힌다
        let cmd = TrackPopupMenu(
            m,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(m);
        cmd.max(0) as usize
    }
}

/// 라이선스 고지: 이 프로그램(MIT)과 함께 들어간 오픈소스 라이브러리들.
/// exe 안에 넣어 두어, 실행 파일만 배포해도 업데이트로 exe만 바뀌어도 고지가 늘 함께 간다.
const LICENSE: &str = include_str!("../LICENSE");
const NOTICES: &str = include_str!("../THIRD-PARTY-NOTICES.txt");

/// 라이선스 고지를 임시 폴더에 써서 연다 (프로그램 폴더에 파일을 늘리지 않게).
pub fn open_licenses() {
    let path = std::env::temp_dir().join("PoeMarket-licenses.txt");
    let text = format!("PoeMarket v{}\r\n\r\n{LICENSE}\r\n\r\n{NOTICES}", crate::update::current());
    match crate::util::write_fresh(&path, text.as_bytes()) {
        Ok(()) => open(&path),
        Err(e) => crate::log!("라이선스 정보를 쓰지 못했습니다: {e}"),
    }
}

/// 파일이나 폴더를 기본 프로그램으로 연다.
pub fn open(path: &std::path::Path) {
    open_str(&path.to_string_lossy());
}

/// 파일·폴더·웹 주소를 연다 (웹 주소는 기본 브라우저).
///
/// 바탕화면을 맡은 탐색기에게 COM으로 "이걸 열어 줘"라고 부탁한다 (탐색기 안에서 ShellExecute).
/// - 이 프로그램은 관리자 권한이라, 직접 ShellExecute로 열면 브라우저·메모장이 관리자 권한으로 뜰
///   수 있다. 탐색기가 열면 탐색기와 같은 일반 권한이다.
/// - 주소를 명령줄로 넘기지 않으니 잘리지 않는다. explorer.exe에 인자로 넘기면 약 260자에서
///   잘려서, 옵션을 넣은 거래소 검색(id가 조건을 압축한 긴 문자열)이 '더 이상 유효하지 않은
///   검색'이 됐다 (실측: 745자 보내 237자 도착).
/// 메인 스레드(마우스 후크가 도는 곳)를 막지 않게 짧은 작업 스레드에서 한다.
pub fn open_str(target: &str) {
    // 연 창이 앞으로 나오게 허락을 넘겨 둔다. Windows는 방금 사용자가 조작한 프로그램만 창을 앞으로
    // 가져올 수 있게 막는데(포커스 도둑질 방지), 버튼 클릭을 받은 건 이 프로그램이고 실제로 여는 건
    // 탐색기라서, 허락 없이는 브라우저가 작업 표시줄에서 깜빡이기만 한다. 클릭 직후(메인 스레드)에 부른다.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        );
    }
    let target = target.to_string();
    let _ = std::thread::Builder::new().name("open".into()).spawn(move || {
        let web = target.starts_with("http://") || target.starts_with("https://");
        if web {
            browser_front::prepare();
        }
        let opened = shell_open_unelevated(&target);
        if web && opened.is_ok() {
            // 허락(AllowSetForegroundWindow)만으로는 실제로 앞으로 안 나왔다 (사용자 확인, 2026-11-18) —
            // 브라우저 창을 직접 찾아 끌어온다
            browser_front::bring();
        }
        if let Err(e) = opened {
            crate::log!("탐색기로 열지 못했습니다 ({e}) — explorer.exe로 다시 시도");
            let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
            let explorer = std::path::Path::new(&windir).join("explorer.exe");
            if std::process::Command::new(&explorer).arg(&target).spawn().is_err() {
                let p = wide(&target);
                let verb = wide("open");
                unsafe {
                    ShellExecuteW(null_mut(), verb.as_ptr(), p.as_ptr(), null(), null(), SW_SHOWNORMAL);
                }
            }
        }
    });
}

/// 바탕화면 탐색기의 IShellDispatch2::ShellExecute로 연다 (Raymond Chen, "How can I launch an
/// unelevated process from my elevated process?"의 방법).
fn shell_open_unelevated(target: &str) -> windows::core::Result<()> {
    use windows::core::{BSTR, VARIANT};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = desktop_shell().and_then(|shell| {
            shell.ShellExecute(
                &BSTR::from(target),
                &VARIANT::from(""),
                &VARIANT::from(""),
                &VARIANT::from("open"),
                &VARIANT::from(1i32), // SW_SHOWNORMAL
            )
        });
        CoUninitialize();
        result
    }
}

/// 연 브라우저를 앞으로. 실제로 여는 건 탐색기 → (이미 떠 있으면) 브라우저 본 프로세스라서
/// Windows의 포커스 도둑질 방지에 걸려 브라우저는 작업 표시줄에서 깜빡이기만 한다
/// (AllowSetForegroundWindow(ASFW_ANY)로 허락을 넘겨도 사용자 실측에서 안 됐다).
/// → 기본 브라우저의 맨 위 창을 직접 찾아, 지금 앞 창(게임)의 입력 큐에 잠깐 붙어
/// (AttachThreadInput) 앞으로 가져온다. 열기를 부른 'open' 작업 스레드에서 돈다.
mod browser_front {
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HWND};
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextLengthW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PeekMessageW, SetForegroundWindow, ShowWindow, GWL_EXSTYLE,
        GW_OWNER, MSG, PM_NOREMOVE, SW_RESTORE, WS_EX_TOOLWINDOW,
    };

    use crate::util::wide;

    /// 이 스레드에 메시지 큐를 만들어 둔다 (AttachThreadInput은 큐가 있는 스레드끼리만 된다)
    pub fn prepare() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
        }
    }

    /// https를 여는 기본 프로그램의 실행 파일 이름 (소문자, 'chrome.exe')
    fn default_browser_exe() -> Option<String> {
        let assoc = wide("https");
        let verb = wide("open");
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let hr = unsafe {
            AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, assoc.as_ptr(), verb.as_ptr(), buf.as_mut_ptr(), &mut len)
        };
        if hr != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let path = String::from_utf16_lossy(&buf[..end]);
        std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().to_lowercase())
    }

    /// 창을 띄운 프로세스의 실행 파일 이름 (소문자)
    pub(super) fn window_exe(h: HWND) -> Option<String> {
        if h.is_null() {
            return None;
        }
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, &mut pid);
            let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(proc);
            if ok == 0 {
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().to_lowercase())
        }
    }

    /// 그 브라우저의 보이는 일반 창 중 맨 위 (EnumWindows는 위에서부터 돈다 = 방금 탭이 열린 창)
    fn top_window_of(exe: &str) -> Option<HWND> {
        struct Ctx<'a> {
            exe: &'a str,
            found: HWND,
        }
        unsafe extern "system" fn each(h: HWND, lp: isize) -> i32 {
            let ctx = &mut *(lp as *mut Ctx);
            let plain = IsWindowVisible(h) != 0
                && GetWindow(h, GW_OWNER).is_null()
                && GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
                && GetWindowTextLengthW(h) > 0;
            if plain && window_exe(h).as_deref() == Some(ctx.exe) {
                ctx.found = h;
                return 0; // 찾았다 — 그만
            }
            1
        }
        let mut ctx = Ctx { exe, found: null_mut() };
        unsafe { EnumWindows(Some(each), &mut ctx as *mut Ctx as isize) };
        if ctx.found.is_null() { None } else { Some(ctx.found) }
    }

    /// 앞 창의 입력 큐에 잠깐 붙어서 앞으로 가져온다 (포커스 도둑질 방지를 비켜 가는 표준 방법)
    pub(super) fn force_front(h: HWND) {
        unsafe {
            if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            let fg = GetForegroundWindow();
            let me = GetCurrentThreadId();
            let fg_thread = if fg.is_null() { 0 } else { GetWindowThreadProcessId(fg, null_mut()) };
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0;
            BringWindowToTop(h);
            SetForegroundWindow(h);
            if attached {
                AttachThreadInput(me, fg_thread, 0);
            }
        }
    }

    pub fn bring() {
        let Some(exe) = default_browser_exe() else {
            crate::log!("기본 브라우저를 알아내지 못해 앞으로 가져오지 못했습니다");
            return;
        };
        let start = Instant::now();
        // 새 탭이 자리 잡을 시간을 조금 준다 (이미 떠 있는 브라우저면 금방, 새로 켜면 창이 생길 때까지)
        let settle = Duration::from_millis(700);
        while start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
            if window_exe(unsafe { GetForegroundWindow() }).as_deref() == Some(exe.as_str()) {
                crate::log!("  브라우저({exe})가 스스로 앞에 나왔습니다");
                return;
            }
            if start.elapsed() < settle {
                continue;
            }
            let Some(h) = top_window_of(&exe) else { continue };
            force_front(h);
            std::thread::sleep(Duration::from_millis(150));
            let ok = unsafe { GetForegroundWindow() } == h;
            crate::log!("  브라우저({exe}) 창을 앞으로 가져오기: {}", if ok { "성공" } else { "실패" });
            return;
        }
        crate::log!("  브라우저({exe}) 창을 찾지 못했습니다");
    }
}

/// 바탕화면 탐색기의 셸 자동화 객체 (이걸로 ShellExecute하면 탐색기 안에서 실행된다).
/// COM이 초기화된 스레드에서 부른다.
unsafe fn desktop_shell() -> windows::core::Result<windows::Win32::UI::Shell::IShellDispatch2> {
    use windows::core::{Interface, VARIANT};
    use windows::Win32::System::Com::{CoCreateInstance, IDispatch, IServiceProvider, CLSCTX_LOCAL_SERVER};
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellFolderViewDual, IShellView, IShellWindows, ShellWindows, SID_STopLevelBrowser,
        SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
    };
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
    let desktop_loc = VARIANT::from(0i32); // CSIDL_DESKTOP
    let empty = VARIANT::default();
    let mut hwnd = 0i32;
    let disp = windows.FindWindowSW(&desktop_loc, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
    let browser: IShellBrowser = disp.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
    let view: IShellView = browser.QueryActiveShellView()?;
    // 바로 IShellFolderViewDual로 달라고 하면 E_NOINTERFACE — IDispatch로 받아서 바꾼다
    let folder: IShellFolderViewDual = view.GetItemObject::<IDispatch>(SVGIO_BACKGROUND)?.cast()?;
    folder.Application()?.cast()
}

/// 긴 주소가 잘리지 않고 가는지 (OPEN_URL 환경 변수의 주소를 탐색기 방식으로 연다).
#[cfg(test)]
mod open_test {
    #[test]
    #[ignore]
    fn open_long_url() {
        let Ok(url) = std::env::var("OPEN_URL") else { return };
        super::shell_open_unelevated(&url).expect("탐색기로 열기");
    }

    /// 앞 창이 아닌 프로세스(시험)에서 열어도 브라우저가 앞으로 나오는가. 결과는 표준 출력의 로그로.
    /// `OPEN_URL=주소 cargo test --release open_front -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn open_front() {
        let Ok(url) = std::env::var("OPEN_URL") else { return };
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        super::browser_front::prepare();
        // 게임 대신: FRONT_TITLE 제목의 다른 프로그램 창을 먼저 맨 앞에 둔다
        if let Ok(title) = std::env::var("FRONT_TITLE") {
            use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
            let t = crate::util::wide(&title);
            let h = unsafe { FindWindowW(std::ptr::null(), t.as_ptr()) };
            assert!(!h.is_null(), "시험 창을 못 찾음");
            super::browser_front::force_front(h);
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert_eq!(unsafe { GetForegroundWindow() }, h, "시험 창이 맨 앞이 아님");
        }
        let before = unsafe { GetForegroundWindow() };
        super::shell_open_unelevated(&url).expect("탐색기로 열기");
        super::browser_front::bring();
        let after = unsafe { GetForegroundWindow() };
        let exe = |h| super::browser_front::window_exe(h).unwrap_or_default();
        println!("앞 창: {} → {}", exe(before), exe(after));
    }
}

/// 탐색기와 COM으로 연결할 때 이 프로세스에 올라오는 메모리 (아무것도 열지 않는다).
#[cfg(test)]
mod com_memory_test {
    use crate::util::memory_mb;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    fn modules() -> usize {
        use windows_sys::Win32::System::ProcessStatus::K32EnumProcessModules;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut buf = vec![std::ptr::null_mut(); 1024];
        let mut needed = 0u32;
        unsafe {
            K32EnumProcessModules(GetCurrentProcess(), buf.as_mut_ptr(), (buf.len() * 8) as u32, &mut needed);
        }
        needed as usize / 8
    }

    #[test]
    #[ignore]
    fn com_memory() {
        let (m0, d0) = (memory_mb().1, modules());
        for n in 1..=3 {
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
                let shell = super::desktop_shell().expect("탐색기 연결");
                drop(shell);
                CoUninitialize();
            }
            println!("{n}번째 연결 뒤: 커밋 {:.1} MB ({:+.1}), DLL {}개 ({:+})", memory_mb().1, memory_mb().1 - m0, modules(), modules() as i64 - d0 as i64);
        }
    }
}
