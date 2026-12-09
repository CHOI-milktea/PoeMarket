//! 업데이트: GitHub 릴리스(공개 저장소)의 최신 버전을 보고, 새 버전이면 물어서 실행 파일을 바꾼다.
//!
//! - 시작할 때 한 번(작업 스레드), 트레이 메뉴 '업데이트 확인'으로 언제든.
//! - 릴리스에 붙은 PoeMarket.exe를 받아 옆에 `PoeMarket.exe.new`로 두고 서명을 확인한다:
//!   서명 뒤로 파일이 바뀌지 않았고(해시) 서명자가 배포 인증서(지문 SIGNER)일 때만 설치한다.
//!   GitHub 계정을 도둑맞아도 개인키 없이는 이 확인을 통과하는 빌드를 만들 수 없다.
//! - 실행 중인 exe는 지울 수 없지만 이름은 바꿀 수 있다 → 지금 것을 `.old`로 비키고 `.new`를 제자리에 놓은 뒤
//!   새 exe를 `--after-update <pid>`로 띄우고 이 프로세스는 평소처럼 종료한다. 새 프로세스는 옛 프로세스가
//!   끝나길 기다렸다가(중복 실행 방지 뮤텍스) 시작하고 `.old`를 지운다.
//! - 설정·캐시·그림은 건드리지 않는다 (exe 하나만 바뀐다).

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CERT_E_CHAINING, CERT_E_UNTRUSTEDROOT, HWND, TRUST_E_BAD_DIGEST, TRUST_E_NOSIGNATURE};
use windows_sys::Win32::Security::Cryptography::{CertGetCertificateContextProperty, CERT_SHA1_HASH_PROP_ID};
use windows_sys::Win32::Security::WinTrust::{
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, PostMessageW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
};

use crate::net::Http;
use crate::util::wide;

/// 릴리스를 올리는 저장소 (공개여야 로그인 없이 볼 수 있다)
pub const REPO: &str = "CHOI-milktea/PoeMarket";
/// 릴리스에 붙이는 파일 이름
const ASSET: &str = "PoeMarket.exe";
/// 배포 서명 인증서 지문 (SHA-1, build.bat이 서명에 쓰는 인증서). 인증서를 바꾸면 여기도 바꾼다 —
/// 그 전 버전들은 새 인증서로 서명한 빌드를 받지 않으므로, 한 번은 손으로 새 exe를 넣어야 한다
const SIGNER: &str = "EDF65275B5A957CC6E86785D6902F8E67A422F88";
/// 업데이트 뒤 새 프로세스에 주는 인수: `--after-update <옛 pid>`
const AFTER_UPDATE: &str = "--after-update";
const TITLE: &str = "POE 시세검색 업데이트";

/// 확인이 진행 중인가 (시작 확인과 메뉴 확인이 겹치지 않게)
static BUSY: AtomicBool = AtomicBool::new(false);
/// 시작할 때의 실행 파일 경로 — 이름을 바꾼 뒤에도 '제자리'를 가리킨다
static EXE: OnceLock<PathBuf> = OnceLock::new();

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn exe() -> Option<&'static PathBuf> {
    if EXE.get().is_none() {
        if let Ok(p) = std::env::current_exe() {
            let _ = EXE.set(p);
        }
    }
    EXE.get()
}

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

/// 프로그램 시작 맨 앞에서: 업데이트로 띄워졌으면 옛 프로세스가 끝나길 기다리고 남은 `.old`를 치운다.
/// 업데이트로 띄워졌으면 true
pub fn after_start() -> bool {
    let Some(exe) = exe() else { return false };
    let args: Vec<String> = std::env::args().collect();
    let old_pid = args.iter().position(|a| a == AFTER_UPDATE).and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok());
    if let Some(pid) = old_pid {
        wait_exit(pid, 20_000);
    }
    // 옛 exe가 막 끝났으면 잠깐 잠겨 있을 수 있다
    let old = with_ext(exe, "old");
    for _ in 0..10 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let _ = std::fs::remove_file(with_ext(exe, "new")); // 받다 만 것
    old_pid.is_some()
}

/// 프로세스가 끝나길 기다린다 (최대 ms). 이미 없으면 바로
fn wait_exit(pid: u32, ms: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, ms);
            CloseHandle(h);
        }
    }
}

/// 새 버전 확인 (작업 스레드). manual이면 '최신 버전입니다'·실패도 알린다
pub fn check(main: HWND, manual: bool) {
    if BUSY.swap(true, Ordering::SeqCst) {
        if manual {
            show("이미 업데이트를 확인하는 중입니다.", MB_ICONINFORMATION);
        }
        return;
    }
    let main = main as isize;
    std::thread::spawn(move || {
        crate::util::background_priority();
        run(main as HWND, manual);
        BUSY.store(false, Ordering::SeqCst);
    });
}

/// 메인 스레드: 설치가 끝났다 → 새 exe를 띄운다. 띄웠으면 true (부른 쪽이 종료한다)
pub fn restart() -> bool {
    let Some(exe) = exe() else { return false };
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    match std::process::Command::new(exe).arg(AFTER_UPDATE).arg(std::process::id().to_string()).current_dir(dir).spawn() {
        Ok(_) => true,
        Err(e) => {
            crate::log!("새 버전을 띄우지 못했습니다: {e}");
            show(&format!("새 버전은 설치했지만 다시 띄우지 못했습니다.\n프로그램을 종료한 뒤 다시 실행해 주세요.\n\n{e}"), MB_ICONWARNING);
            false
        }
    }
}

fn show(text: &str, flags: u32) -> i32 {
    let (t, c) = (wide(text), wide(TITLE));
    unsafe { MessageBoxW(null_mut(), t.as_ptr(), c.as_ptr(), flags | MB_TOPMOST | MB_SETFOREGROUND) }
}

struct Release {
    tag: String,
    url: String,
    size: u64,
    notes: String,
}

/// 'v1.2.10' → [1, 2, 10]
fn parts(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect()
}

fn is_newer(tag: &str, current: &str) -> bool {
    let (a, b) = (parts(tag), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn latest(http: &Http) -> Result<Release, String> {
    let r = http.get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), 15).map_err(|e| e.to_string())?;
    match r.status {
        200 => {}
        404 => return Err("릴리스를 찾지 못했습니다 (저장소가 비공개이거나 아직 릴리스가 없음)".into()),
        s => return Err(format!("GitHub 응답 오류 ({s})")),
    }
    let v = r.json().ok_or("응답을 읽지 못했습니다")?;
    let tag = v["tag_name"].as_str().ok_or("릴리스에 버전 표시(tag)가 없습니다")?.to_string();
    let asset = v["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(ASSET)));
    let Some(a) = asset else { return Err(format!("{tag} 릴리스에 {ASSET} 파일이 붙어 있지 않습니다")) };
    Ok(Release {
        tag,
        url: a["browser_download_url"].as_str().unwrap_or_default().to_string(),
        size: a["size"].as_u64().unwrap_or(0),
        notes: v["body"].as_str().unwrap_or_default().to_string(),
    })
}

/// 릴리스 설명 앞부분 (묻는 창에 보일 만큼)
fn summary(notes: &str) -> String {
    let lines: Vec<&str> = notes.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let mut s: String = lines.iter().take(12).map(|l| format!("{l}\n")).collect();
    if lines.len() > 12 {
        s.push_str("…\n");
    }
    s
}

fn run(main: HWND, manual: bool) {
    let cur = current();
    let http = match Http::new() {
        Ok(h) => h,
        Err(e) => {
            crate::log!("업데이트 확인 실패: {e}");
            if manual {
                show(&format!("업데이트를 확인하지 못했습니다.\n\n{e}"), MB_ICONWARNING);
            }
            return;
        }
    };
    let rel = match latest(&http) {
        Ok(r) => r,
        Err(e) => {
            crate::log!("업데이트 확인 실패: {e}");
            if manual {
                show(&format!("업데이트를 확인하지 못했습니다.\n\n{e}"), MB_ICONWARNING);
            }
            return;
        }
    };
    if !is_newer(&rel.tag, cur) {
        crate::log!("업데이트: 최신 버전입니다 (지금 v{cur}, 최신 릴리스 {})", rel.tag);
        if manual {
            show(&format!("최신 버전입니다 (v{cur})."), MB_ICONINFORMATION);
        }
        return;
    }
    crate::log!("업데이트: 새 버전 {} (지금 v{cur})", rel.tag);
    let notes = summary(&rel.notes);
    let q = format!(
        "새 버전 {}이 나왔습니다. (지금 v{cur})\n\n{notes}{}지금 업데이트할까요?\n프로그램이 잠깐 꺼졌다가 다시 켜집니다. 설정과 시세 데이터는 그대로입니다.{}",
        rel.tag,
        if notes.is_empty() { "" } else { "\n" },
        // 켤 때 저절로 물은 것이면: '아니요'는 앞으로 켤 때 묻지 않기
        if manual { "" } else { "\n\n아니요를 누르면 앞으로 켤 때는 확인하지 않습니다.\n(알림 영역 메뉴의 '업데이트 확인'으로는 언제든 확인할 수 있습니다)" }
    );
    if show(&q, MB_YESNO | MB_ICONQUESTION) != IDYES {
        crate::log!("  업데이트하지 않음");
        if !manual {
            unsafe { PostMessageW(main, crate::WM_APP_UPDATE_OFF, 0, 0) };
        }
        return;
    }
    match install(&http, &rel) {
        Ok(()) => {
            crate::log!("업데이트 설치: {} — 다시 시작합니다", rel.tag);
            unsafe { PostMessageW(main, crate::WM_APP_UPDATED, 0, 0) };
        }
        Err(e) => {
            crate::log!("업데이트 실패: {e}");
            show(&format!("업데이트하지 못했습니다. 지금 버전을 그대로 씁니다.\n\n{e}"), MB_ICONWARNING);
        }
    }
}

/// 받아서 서명 확인 → 지금 exe를 .old로 비키고 새 것을 제자리에
fn install(http: &Http, rel: &Release) -> Result<(), String> {
    install_at(http, rel, exe().ok_or("실행 파일 위치를 알 수 없습니다")?)
}

fn install_at(http: &Http, rel: &Release, exe: &Path) -> Result<(), String> {
    let (new, old) = (with_ext(exe, "new"), with_ext(exe, "old"));
    let r = http.download(&rel.url, 120).map_err(|e| e.to_string())?;
    if r.status != 200 {
        return Err(format!("내려받기 실패 ({})", r.status));
    }
    if rel.size > 0 && r.body.len() as u64 != rel.size {
        return Err(format!("내려받은 크기가 다릅니다 ({} / {} 바이트)", r.body.len(), rel.size));
    }
    crate::util::write_fresh(&new, &r.body).map_err(|e| format!("새 파일을 쓰지 못했습니다: {e}"))?;
    if let Err(e) = verify(&new) {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("지금 실행 파일을 비키지 못했습니다: {e}"));
    }
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe); // 되돌린다
        let _ = std::fs::remove_file(&new);
        return Err(format!("새 실행 파일을 놓지 못했습니다: {e}"));
    }
    Ok(())
}

/// 서명 확인: 해시가 맞고(서명 뒤로 안 바뀜) 서명자가 배포 인증서여야 한다.
/// 자체 서명 인증서라 Windows 기준으로는 '신뢰할 수 없는 루트'가 정상이다 (해시는 확인된 상태)
fn verify(path: &Path) -> Result<(), String> {
    let (status, thumb) = signature(path);
    let thumb = thumb.unwrap_or_default();
    let intact = matches!(status, 0 | CERT_E_UNTRUSTEDROOT | CERT_E_CHAINING);
    if intact && thumb == SIGNER {
        return Ok(());
    }
    let why = match status {
        TRUST_E_NOSIGNATURE => "서명이 없습니다".to_string(),
        TRUST_E_BAD_DIGEST => "서명한 뒤에 파일이 바뀌었습니다".to_string(),
        _ if intact => "다른 인증서로 서명돼 있습니다".to_string(),
        s => format!("서명을 확인하지 못했습니다 (0x{:08X})", s as u32),
    };
    Err(format!(
        "받은 파일의 서명이 맞지 않아 설치하지 않았습니다: {why}\n서명자: {}\n기대값: {SIGNER}\n\n배포 계정이 도용됐을 수 있습니다. 확인하기 전에는 설치하지 마세요.",
        if thumb.is_empty() { "(없음)" } else { &thumb }
    ))
}

/// (WinVerifyTrust 결과, 서명자 인증서 지문)
fn signature(path: &Path) -> (i32, Option<String>) {
    let wpath: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: wpath.as_ptr(),
            hFile: null_mut(),
            pgKnownSubject: null_mut(),
        };
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = WinVerifyTrust(null_mut(), &mut action, &mut data as *mut _ as _);
        let mut thumb = None;
        if !data.hWVTStateData.is_null() {
            let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
            let sgnr = if prov.is_null() { null_mut() } else { WTHelperGetProvSignerFromChain(prov, 0, 0, 0) };
            if !sgnr.is_null() && (*sgnr).csCertChain > 0 && !(*sgnr).pasCertChain.is_null() {
                let cert = (*(*sgnr).pasCertChain).pCert;
                let mut buf = [0u8; 20];
                let mut n = buf.len() as u32;
                if !cert.is_null() && CertGetCertificateContextProperty(cert, CERT_SHA1_HASH_PROP_ID, buf.as_mut_ptr() as _, &mut n) != 0 {
                    thumb = Some(buf[..n as usize].iter().map(|b| format!("{b:02X}")).collect());
                }
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(null_mut(), &mut action, &mut data as *mut _ as _);
        (status, thumb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("v0.2", "0.1.9"));
        assert!(is_newer("1.0.0", "0.9.12"));
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.1", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
    }

    #[test]
    fn notes_summary() {
        assert_eq!(summary(""), "");
        assert_eq!(summary("- 고침 1\n\n- 고침 2\n"), "- 고침 1\n- 고침 2\n");
        let long: String = (0..20).map(|i| format!("줄 {i}\n")).collect();
        assert!(summary(&long).ends_with("…\n"));
    }

    /// 실제 파일로 서명 확인: 배포 exe(서명됨) → 통과, 한 바이트 바꾼 복사본 → 거부, 서명 없는 빌드 → 거부
    /// `cargo test --profile fast signature_check -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn signature_check() {
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist").join("PoeMarket").join("PoeMarket.exe");
        let (s, t) = signature(&dist);
        println!("배포 exe: 0x{:08X} {t:?}", s as u32);
        assert!(verify(&dist).is_ok(), "{:?}", verify(&dist));

        let tmp = std::env::temp_dir().join("poemarket_sig_test.exe");
        let mut b = std::fs::read(&dist).unwrap();
        let i = b.len() / 2;
        b[i] ^= 0xFF;
        std::fs::write(&tmp, &b).unwrap();
        let (s, _) = signature(&tmp);
        println!("바꾼 복사본: 0x{:08X} → {}", s as u32, verify(&tmp).unwrap_err().lines().next().unwrap());
        assert!(verify(&tmp).is_err());
        let _ = std::fs::remove_file(&tmp);

        // 받기 → 확인 → 바꿔 놓기 (통신 대신 재생, 임시 폴더의 가짜 'PoeMarket.exe'에)
        let good = std::fs::read(&dist).unwrap();
        let mut bad = good.clone();
        bad[i] ^= 0xFF;
        let dir = std::env::temp_dir().join("poemarket_update_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("PoeMarket.exe");
        for (label, body) in [("변조", bad), ("정상", good.clone())] {
            std::fs::write(&target, b"old exe").unwrap();
            let size = body.len() as u64;
            let http = Http::replay(std::sync::Arc::new(move |_m: &str, url: &str, _b: Option<&serde_json::Value>| {
                url.ends_with("/PoeMarket.exe").then(|| (200u16, body.clone()))
            }));
            let rel = Release { tag: "v9.9.9".into(), url: "https://example.invalid/v9.9.9/PoeMarket.exe".into(), size, notes: String::new() };
            let r = install_at(&http, &rel, &target);
            let now = std::fs::read(&target).unwrap();
            let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
            println!("{label}: {:?} → 남은 파일 {left:?}", r.as_ref().map_err(|e| e.lines().next().unwrap().to_string()));
            if label == "변조" {
                assert!(r.is_err() && now == b"old exe" && !with_ext(&target, "new").exists());
            } else {
                assert!(r.is_ok() && now == good && std::fs::read(with_ext(&target, "old")).unwrap() == b"old exe");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);

        let me = std::env::current_exe().unwrap(); // 시험 실행 파일 — 서명 없음
        let (s, _) = signature(&me);
        println!("서명 없는 exe: 0x{:08X} → {}", s as u32, verify(&me).unwrap_err().lines().next().unwrap());
        assert_eq!(s, TRUST_E_NOSIGNATURE);
    }
}
