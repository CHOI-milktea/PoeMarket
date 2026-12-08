//! 화폐 그림 — 검색 결과의 가격 옆에 그린다 ('3× [그림] 카오스 오브').
//!
//! 어느 그림인지는 거래소 정의(static)의 image 주소에 들어 있다: '/gen/image/{base64 JSON}/…' 안의
//! "f":"2DItems/Currency/CurrencyRerollRare" → 클라이언트의 'art/2ditems/currency/currencyrerollrare.dds'.
//! 화폐마다 손으로 잇지 않는다 — 새 화폐가 생겨도 정의에 주소가 오면 그대로 잇는다.
//!
//! 정의의 모든 품목(화폐·조각·에센스·룬 …) 그림을 미리 꺼내 둔다 — 조회할 때 기다리지 않게 (반응성 우선).
//! 실행 파일 옆 icons/{poe1,poe2}/에 가장 큰 그림만 BGRA 그대로 ('BGRA' + 너비 + 높이 + 픽셀) —
//! 2026-12-02 실측 POE1 520장 13.1MB · POE2 638장 29.7MB, 꺼내기 1.3초 · 2.5초.
//! 없을 때만 클라이언트(Content.ggpk)에서 꺼낸다 (보통 처음 한 번, 새 품목이 생기면 그것만).
//! 꺼내지 못한 그림은 tried.txt에 적어 다시 찾지 않는다. 그림이 없으면 화면은 이름만 쓴다.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::defs::Defs;
use crate::watcher::Game;

/// 그림 한 장 (BGRA, 알파는 곱하지 않은 값) — 파일에서 읽어 줄이는 동안만 잠깐 든다
struct Icon {
    w: u32,
    h: u32,
    bgra: Vec<u8>,
}

/// 화면에 넘기는 그림 이름표 — 픽셀은 들지 않는다. 메모리에는 화면 크기로 줄인 그림(Prepared)만 두고,
/// 원본은 새 크기가 필요할 때 파일에서 다시 읽는다 (2026-12-07: 원본 평균 49KB ↔ 줄인 것 2~16KB,
/// 다시 읽기 0.14ms + 줄이기 0.05~0.11ms)
pub struct IconRef {
    game: Game,
    art: String,
}

fn game_key(game: Game) -> &'static str {
    crate::defs::game_key(game)
}

fn dir(game: Game) -> PathBuf {
    // 시험 실행 폴더는 빌드 출력 폴더라 그림이 없다 — 화면 시험은 배포 폴더의 그림을 읽는다
    #[cfg(test)]
    if let Ok(d) = std::env::var("ICONS_DIR") {
        return PathBuf::from(d).join(game_key(game));
    }
    crate::util::app_dir().join("icons").join(game_key(game))
}

/// 'art/2ditems/currency/currencyrerollrare.dds' → 'currencyrerollrare.bgra'
/// (같은 이름의 그림이 다른 폴더에 있을 수 있어 폴더도 이름에 넣는다: '2ditems_currency_currencyrerollrare.bgra')
fn file_of(art: &str) -> String {
    let stem = art.strip_prefix("art/").unwrap_or(art).trim_end_matches(".dds");
    format!("{}.bgra", stem.replace('/', "_"))
}

/// 저장 형식: 'BGRA' + 너비(u32) + 높이(u32) + 픽셀
fn to_file(i: &Icon) -> Vec<u8> {
    let mut b = Vec::with_capacity(12 + i.bgra.len());
    b.extend_from_slice(b"BGRA");
    b.extend_from_slice(&i.w.to_le_bytes());
    b.extend_from_slice(&i.h.to_le_bytes());
    b.extend_from_slice(&i.bgra);
    b
}

fn from_file(b: &[u8]) -> Option<Icon> {
    if b.get(0..4)? != b"BGRA" {
        return None;
    }
    let w = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
    let h = u32::from_le_bytes(b.get(8..12)?.try_into().ok()?);
    let px = b.get(12..12 + (w * h * 4) as usize)?.to_vec();
    Some(Icon { w, h, bgra: px })
}

/// 거래소 image 주소 → 클라이언트 그림 경로 (소문자). 형식이 다르면 None
pub fn art_of_image(url: &str) -> Option<String> {
    let seg = url.split("/gen/image/").nth(1)?.split('/').next()?;
    let json = base64url(seg)?;
    let v: serde_json::Value = serde_json::from_slice(&json).ok()?;
    let f = v.as_array()?.iter().find_map(|x| x["f"].as_str())?;
    Some(format!("art/{}.dds", f.to_lowercase()))
}

/// base64url (패딩 없어도 됨)
fn base64url(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s.as_bytes().iter().filter(|&&c| c != b'=') {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// 게임별: 품목 id('chaos') → 그림 경로
fn table() -> &'static Mutex<HashMap<(Game, String), String>> {
    static T: OnceLock<Mutex<HashMap<(Game, String), String>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 파일이 있다고 확인한 그림의 이름표 (게임, 그림 경로) — 없는 것은 나중에 꺼내질 수 있어 기억하지 않는다
fn refs() -> &'static Mutex<HashMap<(Game, String), Arc<IconRef>>> {
    static L: OnceLock<Mutex<HashMap<(Game, String), Arc<IconRef>>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 시험: 파일 대신 쓰는 그림 (그림 경로 → 픽셀)
#[cfg(test)]
fn test_pixels() -> &'static Mutex<HashMap<String, Arc<Icon>>> {
    static T: OnceLock<Mutex<HashMap<String, Arc<Icon>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 그림 파일이 있는지
fn exists(game: Game, art: &str) -> bool {
    #[cfg(test)]
    if test_pixels().lock().unwrap().contains_key(art) {
        return true;
    }
    dir(game).join(file_of(art)).is_file()
}

/// 원본 픽셀 (파일에서 — 줄인 그림을 만들 때만 잠깐)
fn pixels(r: &IconRef) -> Option<Icon> {
    #[cfg(test)]
    if let Some(i) = test_pixels().lock().unwrap().get(&r.art) {
        return Some(Icon { w: i.w, h: i.h, bgra: i.bgra.clone() });
    }
    from_file(&std::fs::read(dir(r.game).join(file_of(&r.art))).ok()?)
}

/// 꺼내는 중인지 (게임별)
fn busy(game: Game) -> &'static AtomicBool {
    static B: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
    &B[matches!(game, Game::Poe2) as usize]
}

/// 그림을 붙일 품목들: 정의의 모든 품목 중 그림 주소가 있는 것 (POE1 점술 카드·지도 등은 주소가 없다)
fn item_arts(defs: &Defs) -> Vec<(String, String)> {
    defs.statics.iter().filter_map(|s| Some((s.id.clone(), s.art.clone()?))).collect()
}

/// 정의가 준비되면: 화폐 → 그림 표를 채우고, 파일이 없는 그림은 클라이언트에서 꺼낸다 (따로 스레드에서).
/// ggpk가 없으면(게임을 한 번도 못 찾음) 표만 채운다 — 그림이 없으면 이름만 나온다.
pub fn setup(game: Game, defs: &Defs, ggpk: Option<&Path>) {
    let arts = item_arts(defs);
    {
        let mut t = table().lock().unwrap();
        for (id, art) in &arts {
            t.insert((game, id.clone()), art.clone());
        }
    }
    let Some(ggpk) = ggpk else { return };
    let d = dir(game);
    let tried: HashSet<String> =
        std::fs::read_to_string(d.join("tried.txt")).unwrap_or_default().lines().map(str::to_string).collect();
    let mut missing: Vec<String> =
        arts.into_iter().map(|(_, a)| a).filter(|a| !tried.contains(a) && !d.join(file_of(a)).is_file()).collect();
    // 예전(화폐만 DDS 그대로) 파일은 지운다 — 지금은 가장 큰 그림만 BGRA로
    if let Ok(rd) = std::fs::read_dir(&d) {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "dds") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    missing.sort();
    missing.dedup();
    if missing.is_empty() || busy(game).swap(true, Ordering::AcqRel) {
        return;
    }
    let ggpk = ggpk.to_path_buf();
    std::thread::spawn(move || {
        extract(game, &ggpk, &missing);
        busy(game).store(false, Ordering::Release);
    });
}

fn extract(game: Game, ggpk: &Path, arts: &[String]) {
    let t0 = std::time::Instant::now();
    let d = dir(game);
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    let files = match crate::client::read_files(ggpk, arts) {
        Ok(f) => f,
        Err(e) => {
            crate::log!("  화폐 그림을 꺼내지 못했습니다: {e}");
            return; // 적지 않는다 — 다음에 다시
        }
    };
    let (mut ok, mut gone) = (0, Vec::new());
    for (art, bytes) in arts.iter().zip(files) {
        match bytes.as_deref().and_then(decode_dds) {
            Some(icon) => {
                let p = d.join(file_of(art));
                let tmp = p.with_extension("tmp");
                if std::fs::write(&tmp, to_file(&icon)).is_ok() && std::fs::rename(&tmp, &p).is_ok() {
                    ok += 1;
                }
            }
            // 색인에 없거나 모르는 형식 → 다시 찾지 않게 적는다
            _ => gone.push(art.clone()),
        }
    }
    if !gone.is_empty() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("tried.txt")) {
            for a in &gone {
                let _ = writeln!(f, "{a}");
            }
        }
    }
    crate::log!("  품목 그림 꺼냄: {} {ok}개 (못 꺼냄 {}개, {:.1}초)", game.label(), gone.len(), t0.elapsed().as_secs_f64());
}

/// 화면에 쓸 크기로 줄여 둔 그림 (곱한 알파 BGRA DIB) — 그릴 때마다 줄이지 않고 이것을 그대로 찍는다.
/// 그리기 한 번 6.0ms 중 3.5ms가 그림을 매번 고품질로 줄이는 데 들었다 (2026-12-06, 결과 창 10줄)
pub struct Prepared {
    pub px: i32,
    bmp: usize, // HBITMAP
}

impl Drop for Prepared {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Graphics::Gdi::DeleteObject(self.bmp as _) };
    }
}

/// (게임, 그림 경로, 크기) → 줄여 둔 그림
type PrepKey = (Game, String, i32);
fn prepared_cache() -> &'static Mutex<HashMap<PrepKey, Arc<Prepared>>> {
    static P: OnceLock<Mutex<HashMap<PrepKey, Arc<Prepared>>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 글자 배율·DPI가 바뀌면 줄여 둔 그림을 모두 버린다 — 예전 크기는 다시 쓸 일이 드물다.
/// 떠 있는 창이 들고 있는 것은 Arc라 그 창을 다시 배치할 때까지 그대로 산다
pub fn forget_prepared() {
    prepared_cache().lock().unwrap().clear();
}

/// 이 그림을 px×px로 줄여 둔 것 (크기마다 처음 한 번만 파일을 읽어 줄인다)
pub fn prepared(icon: &IconRef, px: i32) -> Option<Arc<Prepared>> {
    use windows_sys::Win32::Graphics::Gdi::{CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
    if px <= 0 {
        return None;
    }
    let key = (icon.game, icon.art.clone(), px);
    if let Some(p) = prepared_cache().lock().unwrap().get(&key) {
        return Some(p.clone());
    }
    let pixels = resample(&pixels(icon)?, px as usize);
    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = px;
        bi.bmiHeader.biHeight = -px; // 위에서 아래로
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(std::ptr::null_mut(), &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        let p = Arc::new(Prepared { px, bmp: bmp as usize });
        prepared_cache().lock().unwrap().insert(key, p.clone());
        Some(p)
    }
}

/// 줄여 둔 그림을 (x, y)에 그대로 찍는다 (알파 섞기)
pub fn draw(dc: *mut std::ffi::c_void, p: &Prepared, x: i32, y: i32) {
    use windows_sys::Win32::Graphics::Gdi::{AlphaBlend, CreateCompatibleDC, DeleteDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
    unsafe {
        let mdc = CreateCompatibleDC(dc as _);
        let old = SelectObject(mdc, p.bmp as _);
        let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        AlphaBlend(dc as _, x, y, p.px, p.px, mdc, 0, 0, p.px, p.px, bf);
        SelectObject(mdc, old);
        DeleteDC(mdc);
    }
}

/// 면적 평균으로 n×n까지 줄인다 (키울 때는 선형) → 곱한 알파 BGRA (AlphaBlend가 받는 형식)
fn resample(i: &Icon, n: usize) -> Vec<u8> {
    let (w, h) = (i.w as usize, i.h as usize);
    let src: Vec<[f32; 4]> = i
        .bgra
        .chunks_exact(4)
        .map(|p| {
            let a = p[3] as f32 / 255.0;
            [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, p[3] as f32]
        })
        .collect();
    // 한 축의 원본 칸 → (원본 위치, 가중치) 목록
    let weights = |from: usize, to: usize| -> Vec<Vec<(usize, f32)>> {
        let s = from as f32 / to as f32;
        (0..to)
            .map(|d| {
                if s < 1.0 {
                    let c = ((d as f32 + 0.5) * s - 0.5).max(0.0);
                    let i0 = (c.floor() as usize).min(from - 1);
                    let i1 = (i0 + 1).min(from - 1);
                    let t = c - i0 as f32;
                    vec![(i0, 1.0 - t), (i1, t)]
                } else {
                    let (a, b) = (d as f32 * s, (d + 1) as f32 * s);
                    let mut v = Vec::new();
                    let mut k = a.floor() as usize;
                    while (k as f32) < b && k < from {
                        let cover = ((k + 1) as f32).min(b) - (k as f32).max(a);
                        if cover > 0.0 {
                            v.push((k, cover));
                        }
                        k += 1;
                    }
                    let sum: f32 = v.iter().map(|x| x.1).sum();
                    v.into_iter().map(|(k, c)| (k, c / sum)).collect()
                }
            })
            .collect()
    };
    let (wx, wy) = (weights(w, n), weights(h, n));
    // 가로 먼저 (h × n), 그다음 세로 (n × n)
    let mut mid = vec![[0f32; 4]; h * n];
    for y in 0..h {
        for (x, ws) in wx.iter().enumerate() {
            let mut acc = [0f32; 4];
            for &(k, wt) in ws {
                let p = src[y * w + k];
                for c in 0..4 {
                    acc[c] += p[c] * wt;
                }
            }
            mid[y * n + x] = acc;
        }
    }
    let mut out = vec![0u8; n * n * 4];
    for (y, ws) in wy.iter().enumerate() {
        for x in 0..n {
            let mut acc = [0f32; 4];
            for &(k, wt) in ws {
                let p = mid[k * n + x];
                for c in 0..4 {
                    acc[c] += p[c] * wt;
                }
            }
            for c in 0..4 {
                out[(y * n + x) * 4 + c] = acc[c].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// 게임을 끄거나 바꿀 때 그 게임의 그림 캐시(이름표·줄여 둔 것)를 내린다. 파일은 그대로
pub fn release(game: Game) {
    refs().lock().unwrap().retain(|k, _| k.0 != game);
    prepared_cache().lock().unwrap().retain(|k, _| k.0 != game);
}

/// 품목 id('chaos')의 그림 (파일이 아직 없으면 None)
pub fn get(game: Game, currency: &str) -> Option<Arc<IconRef>> {
    let key = (game, currency.to_string());
    let art = {
        let t = table().lock().unwrap();
        // 거래소 매물은 엑잘을 'exalted'·'exalt' 두 가지로 준다
        let alias = match currency {
            "exalt" => "exalted",
            "exalted" => "exalt",
            other => other,
        };
        t.get(&key).or_else(|| t.get(&(game, alias.to_string()))).cloned()?
    };
    let rk = (game, art);
    if let Some(r) = refs().lock().unwrap().get(&rk) {
        return Some(r.clone());
    }
    if !exists(game, &rk.1) {
        return None;
    }
    let r = Arc::new(IconRef { game, art: rk.1.clone() });
    refs().lock().unwrap().insert(rk, r.clone());
    Some(r)
}

/// DDS의 가장 큰 그림만 (압축 안 된 32비트 RGBA/BGRA). 다른 형식은 None → 이름만 쓴다
fn decode_dds(b: &[u8]) -> Option<Icon> {
    let u32_at = |p: usize| b.get(p..p + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    if b.get(0..4)? != b"DDS " {
        return None;
    }
    let (h, w) = (u32_at(12)?, u32_at(16)?);
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let fourcc = b.get(84..88)?;
    // (데이터 시작, R가 앞인지)
    let (start, rgba) = if fourcc == b"DX10" {
        match u32_at(128)? {
            28 | 29 => (148, true),  // R8G8B8A8_UNORM(_SRGB)
            87 | 91 => (148, false), // B8G8R8A8_UNORM(_SRGB)
            _ => return None,
        }
    } else {
        // 옛 머리: RGB+알파 32비트, 빨강 마스크로 순서
        let flags = u32_at(80)?;
        if flags & 0x40 == 0 || u32_at(88)? != 32 || flags & 0x1 == 0 {
            return None;
        }
        match u32_at(92)? {
            0x0000_00ff => (128, true),
            0x00ff_0000 => (128, false),
            _ => return None,
        }
    };
    let n = (w * h * 4) as usize;
    let px = b.get(start..start + n)?;
    let mut bgra = px.to_vec();
    if rgba {
        for p in bgra.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
    }
    Some(Icon { w, h, bgra })
}

/// 시험: DDS 파일을 화폐 id의 그림으로 바로 넣는다 (정의·게임 데이터 없이 그림 그리기를 보려고)
#[cfg(test)]
pub fn install_for_test(game: Game, currency: &str, dds: &Path) -> bool {
    let Some(i) = std::fs::read(dds).ok().and_then(|b| decode_dds(&b)) else { return false };
    let art = format!("test/{}/{currency}", game_key(game));
    test_pixels().lock().unwrap().insert(art.clone(), Arc::new(i));
    table().lock().unwrap().insert((game, currency.to_string()), art);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_url() {
        // 거래소 정의의 카오스 오브 그림 주소 (POE1·POE2)
        let p1 = "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lSZXJvbGxSYXJlIiwic2NhbGUiOjF9XQ/46a2347805/CurrencyRerollRare.png";
        assert_eq!(art_of_image(p1).as_deref(), Some("art/2ditems/currency/currencyrerollrare.dds"));
        let p2 = "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lJZGVudGlmaWNhdGlvbiIsInNjYWxlIjoxLCJyZWFsbSI6InBvZTIifV0/884f7bc58b/CurrencyIdentification.png";
        assert_eq!(art_of_image(p2).as_deref(), Some("art/2ditems/currency/currencyidentification.dds"));
        assert_eq!(art_of_image("/image/x.png"), None);
    }

    /// 실제 게임 데이터: 정의의 화폐 그림을 전부 꺼내 풀리는지 (형식 확인)
    /// `CACHE_DIR=… POE1_GGPK=… POE2_GGPK=… cargo test --release live_icons -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_icons() {
        let Ok(cache_dir) = std::env::var("CACHE_DIR") else { return };
        let cache = crate::cache::Cache::new(PathBuf::from(cache_dir));
        for (game, env) in [(Game::Poe1, "POE1_GGPK"), (Game::Poe2, "POE2_GGPK")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let defs = Defs::load(None, &cache, game, None).expect("정의");
            let mut arts: Vec<String> = item_arts(&defs).into_iter().map(|(_, a)| a).collect();
            arts.sort();
            arts.dedup();
            let t0 = std::time::Instant::now();
            let files = crate::client::read_files(Path::new(&ggpk), &arts).unwrap();
            let mut bad = Vec::new();
            let mut fmt: HashMap<String, usize> = HashMap::new();
            for (a, f) in arts.iter().zip(&files) {
                match f {
                    Some(b) => {
                        let k = if b.get(84..88) == Some(b"DX10") {
                            format!("dxgi {}", u32::from_le_bytes(b[128..132].try_into().unwrap()))
                        } else {
                            format!("{:?}", String::from_utf8_lossy(&b[84..88]))
                        };
                        *fmt.entry(k).or_default() += 1;
                        if decode_dds(b).is_none() {
                            bad.push(a.clone());
                        }
                    }
                    None => bad.push(format!("{a} (색인에 없음)")),
                }
            }
            println!("{} 화폐 그림 {}개, {:.1}초, 형식 {fmt:?}, 못 푼 것 {bad:?}", game.label(), arts.len(), t0.elapsed().as_secs_f64());
            for code in ["chaos", "divine", "exalted"] {
                let s = defs.statics.iter().find(|s| s.id == code);
                println!("  {code} → {:?} {:?}", s.map(|s| &s.name), s.and_then(|s| s.art.as_ref()));
            }
        }
    }

    /// 정의의 모든 품목(화폐 말고도) 그림을 다 꺼내면 몇 개·몇 MB인지 (쓰지 않고 재기만)
    /// `CACHE_DIR=… POE1_GGPK=… POE2_GGPK=… cargo test --release live_icons_all -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_icons_all() {
        let Ok(cache_dir) = std::env::var("CACHE_DIR") else { return };
        let cache = crate::cache::Cache::new(PathBuf::from(cache_dir));
        for (game, env) in [(Game::Poe1, "POE1_GGPK"), (Game::Poe2, "POE2_GGPK")] {
            let Ok(ggpk) = std::env::var(env) else { continue };
            let defs = Defs::load(None, &cache, game, None).expect("정의");
            // 묶음별 (품목 수, 그림 경로들)
            let mut by_cat: Vec<(String, usize, HashSet<String>)> = Vec::new();
            let mut no_art = 0;
            for s in &defs.statics {
                let Some(a) = &s.art else {
                    no_art += 1;
                    continue;
                };
                match by_cat.iter_mut().find(|c| c.0 == s.cat) {
                    Some(c) => {
                        c.1 += 1;
                        c.2.insert(a.clone());
                    }
                    None => by_cat.push((s.cat.clone(), 1, [a.clone()].into())),
                }
            }
            let mut arts: Vec<String> = by_cat.iter().flat_map(|c| c.2.iter().cloned()).collect();
            arts.sort();
            arts.dedup();
            let t0 = std::time::Instant::now();
            let files = crate::client::read_files(Path::new(&ggpk), &arts).unwrap();
            let secs = t0.elapsed().as_secs_f64();
            let size: HashMap<&String, (usize, usize, bool)> = arts
                .iter()
                .zip(&files)
                .filter_map(|(a, f)| {
                    let b = f.as_ref()?;
                    let top = decode_dds(b).map(|i| (i.w * i.h * 4) as usize);
                    Some((a, (b.len(), top.unwrap_or(0), top.is_some())))
                })
                .collect();
            let missing = arts.len() - size.len();
            let bad = size.values().filter(|v| !v.2).count();
            let total: usize = size.values().map(|v| v.0).sum();
            let top: usize = size.values().map(|v| v.1).sum();
            println!(
                "\n{} 정의 품목 {}개 (그림 주소 없음 {no_art}) → 그림 {}개, 꺼내기 {secs:.1}초: DDS 그대로 {:.1}MB · 가장 큰 그림만 {:.1}MB, 색인에 없음 {missing} · 모르는 형식 {bad}",
                game.label(),
                defs.statics.len(),
                arts.len(),
                total as f64 / 1048576.0,
                top as f64 / 1048576.0
            );
            by_cat.sort_by_key(|c| std::cmp::Reverse(c.2.iter().filter_map(|a| size.get(a)).map(|v| v.0).sum::<usize>()));
            for (cat, n, set) in &by_cat {
                let b: usize = set.iter().filter_map(|a| size.get(a)).map(|v| v.0).sum();
                let dims: HashSet<String> = set
                    .iter()
                    .zip(0..3)
                    .filter_map(|(a, _)| arts.iter().position(|x| x == a))
                    .filter_map(|i| files[i].as_ref())
                    .filter_map(|b| decode_dds(b).map(|i| format!("{}x{}", i.w, i.h)))
                    .collect();
                println!("  {cat:<22} 품목 {n:>4} · 그림 {:>4} · {:>6.2}MB  {dims:?}", set.len(), b as f64 / 1048576.0);
            }
        }
    }

    #[test]
    fn dds_rgba() {
        // 2×1 R8G8B8A8 DX10 머리
        let mut b = vec![0u8; 148];
        b[0..4].copy_from_slice(b"DDS ");
        b[12..16].copy_from_slice(&1u32.to_le_bytes());
        b[16..20].copy_from_slice(&2u32.to_le_bytes());
        b[84..88].copy_from_slice(b"DX10");
        b[128..132].copy_from_slice(&28u32.to_le_bytes());
        b.extend_from_slice(&[10, 20, 30, 255, 1, 2, 3, 128]);
        let i = decode_dds(&b).unwrap();
        assert_eq!((i.w, i.h), (2, 1));
        assert_eq!(i.bgra, vec![30, 20, 10, 255, 3, 2, 1, 128]);
        // 줄이기: 2×1 → 1×1이면 두 칸의 (곱한 알파) 평균
        let one = resample(&Icon { w: 2, h: 2, bgra: [i.bgra.clone(), i.bgra.clone()].concat() }, 1);
        assert_eq!(one[3], 192); // 알파 (255+128)/2
        let back = from_file(&to_file(&i)).unwrap();
        assert_eq!((back.w, back.h, back.bgra.clone()), (2, 1, i.bgra.clone()));
        assert_eq!(file_of("art/2ditems/currency/currencyrerollrare.dds"), "2ditems_currency_currencyrerollrare.bgra");
        b[128..132].copy_from_slice(&71u32.to_le_bytes()); // BC1 — 모르는 형식
        assert!(decode_dds(&b).is_none());
    }
}
