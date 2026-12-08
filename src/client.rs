//! 게임 클라이언트(Content.ggpk)에서 한글 베이스 이름 → 메타데이터 id (화폐거래소 이름 다리).
//!
//! 화폐거래소 집계는 품목을 클라이언트 베이스 표의 Id(`Metadata/Items/Currency/...`)로 준다.
//! 클라이언트의 한글 베이스 표에는 그 Id마다 한글 이름이 붙어 있다 → 한글 이름에서 바로 잇는다.
//! (전에는 한글 → 영문(글로벌 거래소) → RePoE → 단어/가격 짐작으로 이었다. 지금은 클라이언트를 못 읽을 때만.)
//!
//! 읽기 전용. 76~150GB 파일이지만 필요한 곳만 읽는다:
//!   ggpk 목차에서 Bundles2/_.index.bin → 번들 색인(Oodle 압축) → 경로 해시로 한글 베이스 표가 든 번들
//!   → 그 번들에서 필요한 블록만 풀기 → datc64 표에서 Id·이름 칸.
//! 결과는 게임별 client_cache_{poe1,poe2}.json에 두고, ggpk의 크기·수정 시각이 바뀌었을 때(패치)만 다시 뽑는다.
//!
//! 같이 뽑는 것 (검색 파서용):
//!   ClientStrings 표 — 클립보드 문구('타락', '경로석 등급' …) → labels.rs
//!   옵션 문구 틀(.csd)의 한글 문장 → statdesc.rs

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache::Cache;
use crate::statdesc::Desc;
use crate::watcher::Game;

/// 예전(두 게임을 한 파일에) 캐시 — 저장된 ggpk 경로만 한 번 옮겨 쓰고, 두 게임이 다 옮겨지면 지운다
const OLD_FILE: &str = "client_cache.json";
/// 캐시 형식 번호. 담는 것이 바뀌면 올린다 → 예전 캐시는 한 번 다시 뽑는다.
/// 11: 클립보드 문구 id 추가 (중첩 개수·두 번 타락·부여된·삿된·흔적·인챈트 머리말 …) — 한 번 다시 뽑아 게임 원문을 쓴다
const VERSION: u64 = 11;

/// 게임별 캐시 파일 이름. 한 게임을 읽을 때 다른 게임 것까지 읽지 않게 나눈다 (메모리·시간)
pub fn file_name(game: Game) -> String {
    format!("client_cache_{}.json", game_key(game))
}

/// 캐시 파일 한 개의 내용 (범용 JSON 트리를 거치지 않고 구조체로 바로 읽고 쓴다 — 트리는 파일의 몇 배 메모리)
#[derive(Deserialize, Default)]
struct Entry {
    #[serde(default)]
    v: u64,
    #[serde(default)]
    ggpk: Option<String>,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    mtime: f64,
    #[serde(default)]
    names: Names,
    #[serde(default)]
    labels: HashMap<String, String>,
    #[serde(default)]
    stats: Vec<Desc>,
    #[serde(default)]
    classes: HashMap<String, String>,
}

/// 쓸 때는 빌려서 (뽑은 것을 복사하지 않는다)
#[derive(Serialize)]
struct EntryRef<'a> {
    v: u64,
    ggpk: &'a str,
    size: u64,
    mtime: f64,
    names: &'a Names,
    labels: &'a HashMap<String, String>,
    stats: &'a [Desc],
    classes: &'a HashMap<String, String>,
}

/// 한글 이름 → 메타데이터 id 후보 (파일 순서)
pub type Names = HashMap<String, Vec<String>>;

/// 게임 데이터에서 뽑은 것
#[derive(Default)]
pub struct ClientData {
    pub names: Names,
    /// ClientStrings id → 문구 (labels::CLIENT_IDS만)
    pub labels: HashMap<String, String>,
    /// 옵션 문구 틀의 한글 문장들
    pub stats: Vec<Desc>,
    /// 아이템 종류 한글 이름 → 영어 id ('쇠뇌' → 'Crossbow'). 거래소 카테고리 이름과 번역이 다를 때 id로 잇는다
    pub classes: HashMap<String, String>,
}

impl ClientData {
    fn from_entry(e: Entry) -> Option<ClientData> {
        if e.names.is_empty() {
            return None;
        }
        Some(ClientData { names: e.names, labels: e.labels, stats: e.stats, classes: e.classes })
    }
}

fn read_entry(cache: &Cache, game: Game) -> Option<Entry> {
    let bytes = std::fs::read(cache.path(&file_name(game))).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// 예전 통합 캐시에 남은 이 게임의 ggpk 경로 (게임이 안 켜져 있어도 옮긴 뒤 바로 다시 뽑을 수 있게)
fn old_ggpk(cache: &Cache, game: Game) -> Option<PathBuf> {
    let entry = cache.load(OLD_FILE, game_key(game), "data", None)?;
    entry["ggpk"].as_str().map(PathBuf::from)
}

/// 예전 통합 캐시에서 이 게임 것을 지우고, 비면 파일째 지운다
fn drop_old(cache: &Cache, game: Game) {
    let path = cache.path(OLD_FILE);
    let Ok(bytes) = std::fs::read(&path) else { return };
    let Ok(Value::Object(mut all)) = serde_json::from_slice::<Value>(&bytes) else { return };
    if all.remove(game_key(game)).is_none() {
        return;
    }
    if all.is_empty() {
        let _ = std::fs::remove_file(&path);
    } else if let Ok(text) = serde_json::to_vec(&Value::Object(all)) {
        crate::cache::write_atomic(&path, &text);
    }
}

fn game_key(game: Game) -> &'static str {
    match game {
        Game::Poe1 => "poe1",
        Game::Poe2 => "poe2",
    }
}

// ---------------- 게임 폴더 ----------------

/// 켜진 게임 프로세스의 실행 파일 폴더. 게임이 관리자 권한이어도 '제한된 조회'는 열린다.
pub fn game_dir_of_pid(pid: u32) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(h) };
    if ok == 0 {
        return None;
    }
    let exe = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    exe.parent().map(Path::to_path_buf)
}

// ---------------- 캐시 ----------------

/// 파일이 바뀌었는지 볼 표시: (크기, 수정 시각 초)
fn stamp(ggpk: &Path) -> Option<(u64, f64)> {
    let m = std::fs::metadata(ggpk).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
    Some((m.len(), t))
}

pub enum Lookup {
    /// 캐시가 지금 ggpk와 맞다 (ggpk 경로를 알면 같이 — 화폐 그림을 꺼낼 때 쓴다)
    Fresh(ClientData, Option<PathBuf>),
    /// 다시 뽑아야 한다. 예전 캐시가 있으면 그동안 그걸 쓴다.
    Stale { cached: Option<ClientData>, ggpk: PathBuf },
    /// 게임 폴더도 캐시도 없다
    Missing,
}

/// 캐시부터 본다. `dir`은 켜진 게임에서 얻은 폴더 (없으면 지난번에 쓴 ggpk 경로).
pub fn lookup(cache: &Cache, game: Game, dir: Option<&Path>) -> Lookup {
    let entry = read_entry(cache, game);
    let (v, size_saved, mtime_saved) = entry.as_ref().map_or((0, 0, 0.0), |e| (e.v, e.size, e.mtime));
    let saved = match &entry {
        Some(e) => e.ggpk.as_deref().map(PathBuf::from),
        None => old_ggpk(cache, game),
    };
    let cached = entry.and_then(ClientData::from_entry);
    let ggpk = dir.map(|d| d.join("Content.ggpk")).filter(|p| p.is_file()).or(saved.clone());
    let Some(ggpk) = ggpk else {
        return cached.map_or(Lookup::Missing, |c| Lookup::Fresh(c, None));
    };
    let Some((size, mtime)) = stamp(&ggpk) else {
        // 파일을 못 본다 (드라이브 빠짐 등) → 있는 캐시를 그대로
        return cached.map_or(Lookup::Missing, |c| Lookup::Fresh(c, None));
    };
    let same = saved.as_deref() == Some(ggpk.as_path()) && v == VERSION && size_saved == size && (mtime_saved - mtime).abs() < 1.0;
    match cached {
        Some(n) if same => Lookup::Fresh(n, Some(ggpk)),
        cached => Lookup::Stale { cached, ggpk },
    }
}

/// ggpk에서 다시 뽑아 캐시에 둔다. 실패하면 None (캐시는 그대로 — 다음에 다시 시도).
pub fn rebuild(cache: &Cache, game: Game, ggpk: &Path) -> Option<ClientData> {
    let t0 = std::time::Instant::now();
    let before = stamp(ggpk)?; // 뽑는 도중 바뀌면 다음에 다시 뽑게, 시작할 때의 표시를 적는다
    let data = match extract(ggpk, game) {
        Ok(r) => r,
        Err(e) => {
            crate::log!("  게임 데이터를 읽지 못했습니다 ({}): {e}", ggpk.display());
            return None;
        }
    };
    crate::log!(
        "  게임 데이터 뽑음: {} — 이름 {}개 · 문구 {}개 · 옵션 문구 틀 {}개 ({:.1}초)",
        game.label(),
        data.names.len(),
        data.labels.len(),
        data.stats.len(),
        t0.elapsed().as_secs_f64()
    );
    let ggpk_s = ggpk.to_string_lossy();
    let entry = EntryRef {
        v: VERSION,
        ggpk: &ggpk_s,
        size: before.0,
        mtime: before.1,
        names: &data.names,
        labels: &data.labels,
        stats: &data.stats,
        classes: &data.classes,
    };
    if let Ok(text) = serde_json::to_vec(&entry) {
        crate::cache::write_atomic(&cache.path(&file_name(game)), &text);
        drop_old(cache, game);
    }
    Some(data)
}

fn names_of(rows: Vec<(String, String)>) -> Names {
    let mut names: Names = HashMap::new();
    for (id, name) in rows {
        if name.is_empty() {
            continue;
        }
        let v = names.entry(name).or_default();
        if !v.contains(&id) {
            v.push(id);
        }
    }
    names
}

// ---------------- ggpk ----------------

type R<T> = Result<T, String>;

fn u32_at(b: &[u8], p: usize) -> R<u32> {
    b.get(p..p + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "짧은 데이터".into())
}
fn u64_at(b: &[u8], p: usize) -> R<u64> {
    b.get(p..p + 8)
        .and_then(|s| s.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| "짧은 데이터".into())
}

struct Ggpk {
    f: File,
    utf32: bool, // 버전 4부터 이름이 UTF-32
}

impl Ggpk {
    fn open(path: &Path) -> R<(Ggpk, u64)> {
        let f = File::open(path).map_err(|e| e.to_string())?;
        let mut g = Ggpk { f, utf32: false };
        let b = g.read_at(0, 28)?;
        if b.get(4..8) != Some(b"GGPK") {
            return Err("GGPK 파일이 아닙니다".into());
        }
        g.utf32 = u32_at(&b, 8)? >= 4;
        // 머리 레코드의 두 오프셋 중 디렉터리(PDIR)인 것이 뿌리
        for p in [12, 20] {
            let off = u64_at(&b, p)?;
            if g.head(off)?.1 == *b"PDIR" {
                return Ok((g, off));
            }
        }
        Err("뿌리 디렉터리를 못 찾음".into())
    }

    fn read_at(&mut self, off: u64, len: usize) -> R<Vec<u8>> {
        let mut v = vec![0; len];
        self.f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
        self.f.read_exact(&mut v).map_err(|e| e.to_string())?;
        Ok(v)
    }

    fn head(&mut self, off: u64) -> R<(u32, [u8; 4])> {
        let b = self.read_at(off, 8)?;
        Ok((u32_at(&b, 0)?, [b[4], b[5], b[6], b[7]]))
    }

    fn name(&self, b: &[u8], p: usize, chars: usize) -> R<String> {
        let n = chars.saturating_sub(1); // 끝의 0 빼고
        if self.utf32 {
            (0..n).map(|i| u32_at(b, p + i * 4).map(|c| char::from_u32(c).unwrap_or('?'))).collect()
        } else {
            let u: R<Vec<u16>> =
                (0..n).map(|i| b.get(p + i * 2..p + i * 2 + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| "짧은 이름".to_string())).collect();
            Ok(String::from_utf16_lossy(&u?))
        }
    }

    fn char_bytes(&self) -> usize {
        if self.utf32 { 4 } else { 2 }
    }

    /// 레코드의 이름 (PDIR: 길이·태그·이름길이·개수·해시32 뒤 / FILE: 길이·태그·이름길이·해시32 뒤)
    fn record_name(&mut self, off: u64, tag: &[u8; 4]) -> R<String> {
        let start = if tag == b"PDIR" { 16 + 32 } else { 12 + 32 };
        let b = self.read_at(off, 12)?;
        let chars = u32_at(&b, 8)? as usize;
        if chars > 512 {
            return Err("이름이 너무 깁니다".into());
        }
        let b = self.read_at(off, start + chars * self.char_bytes())?;
        self.name(&b, start, chars)
    }

    fn children(&mut self, dir: u64) -> R<Vec<u64>> {
        let (len, _) = self.head(dir)?;
        let b = self.read_at(dir, len as usize)?;
        let chars = u32_at(&b, 8)? as usize;
        let count = u32_at(&b, 12)? as usize;
        let mut p = 16 + 32 + chars * self.char_bytes();
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(u64_at(&b, p + 4)?); // (이름 해시 u32, 오프셋 u64)
            p += 12;
        }
        Ok(out)
    }

    /// "Bundles2/_.index.bin" 같은 경로의 파일 → (데이터 위치, 크기). 지나는 디렉터리만 읽는다.
    fn find(&mut self, root: u64, path: &str) -> R<(u64, u64)> {
        let mut dir = root;
        let parts: Vec<&str> = path.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            let mut hit = None;
            for kid in self.children(dir)? {
                let (len, tag) = self.head(kid)?;
                let want: &[u8; 4] = if last { b"FILE" } else { b"PDIR" };
                if &tag != want {
                    continue;
                }
                if self.record_name(kid, &tag)?.eq_ignore_ascii_case(part) {
                    hit = Some((kid, len));
                    break;
                }
            }
            let (kid, len) = hit.ok_or_else(|| format!("{path} 없음"))?;
            if last {
                let chars = u32_at(&self.read_at(kid, 12)?, 8)? as u64;
                let data = kid + 12 + 32 + chars * self.char_bytes() as u64;
                return Ok((data, kid + len as u64 - data));
            }
            dir = kid;
        }
        Err(format!("{path} 없음"))
    }

    fn read_file(&mut self, root: u64, path: &str) -> R<Vec<u8>> {
        let (off, size) = self.find(root, path)?;
        if size > 1 << 30 {
            return Err("파일이 너무 큽니다".into());
        }
        self.read_at(off, size as usize)
    }
}

// ---------------- 번들 ----------------

/// 번들에서 [from, from+len) 구간만 푼다 (그 구간이 걸친 블록만)
fn unbundle(raw: &[u8], from: usize, len: Option<usize>) -> R<Vec<u8>> {
    let total = u64_at(raw, 20)? as usize; // 압축 풀린 전체 크기
    let blocks = u32_at(raw, 36)? as usize;
    let gran = u32_at(raw, 40)? as usize; // 블록 하나가 풀린 크기
    if gran == 0 || blocks == 0 {
        return Err("빈 번들".into());
    }
    let len = len.unwrap_or(total.saturating_sub(from));
    if from + len > total {
        return Err("번들 범위 밖".into());
    }
    let (first, last) = (from / gran, (from + len).saturating_sub(1) / gran);
    let mut p = 60 + blocks * 4;
    let mut out = Vec::with_capacity((last - first + 1) * gran);
    let mut ex = oozextract::Extractor::new();
    for i in 0..blocks.min(last + 1) {
        let size = u32_at(raw, 60 + i * 4)? as usize;
        if i >= first {
            let src = raw.get(p..p + size).ok_or("번들이 잘림")?;
            let n = gran.min(total - i * gran);
            let mut buf = vec![0u8; n];
            ex.read_from_slice(src, &mut buf).map_err(|e| format!("압축 풀기: {e:?}"))?;
            out.extend_from_slice(&buf);
        }
        p += size;
    }
    let skip = from - first * gran;
    out.get(skip..skip + len).map(<[u8]>::to_vec).ok_or_else(|| "번들 범위 밖".into())
}

/// 번들 색인의 경로 해시 (3.21.2부터): 소문자 경로의 MurmurHash64A, 씨앗 0x1337b33f
fn path_hash(path: &str) -> u64 {
    const M: u64 = 0xc6a4a7935bd1e995;
    let data = path.to_lowercase().into_bytes();
    let mut h = 0x1337b33fu64 ^ (data.len() as u64).wrapping_mul(M);
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let mut k = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        k = k.wrapping_mul(M);
        k ^= k >> 47;
        k = k.wrapping_mul(M);
        h ^= k;
        h = h.wrapping_mul(M);
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        for (i, &b) in rem.iter().enumerate().rev() {
            h ^= (b as u64) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 47;
    h = h.wrapping_mul(M);
    h ^= h >> 47;
    h
}

struct Index {
    bundles: Vec<String>,
    files: Vec<(u64, u32, u32, u32)>, // (경로 해시, 번들 번호, 번들 안 위치, 크기)
}

fn parse_index(idx: &[u8]) -> R<Index> {
    let mut p = 0;
    let nb = u32_at(idx, p)? as usize;
    p += 4;
    let mut bundles = Vec::with_capacity(nb.min(1 << 20));
    for _ in 0..nb {
        let l = u32_at(idx, p)? as usize;
        let name = idx.get(p + 4..p + 4 + l).ok_or("색인이 잘림")?;
        bundles.push(String::from_utf8_lossy(name).into_owned());
        p += 4 + l + 4; // 이름 + 풀린 크기
    }
    let nf = u32_at(idx, p)? as usize;
    p += 4;
    let mut files = Vec::with_capacity(nf.min(1 << 24));
    for _ in 0..nf {
        files.push((u64_at(idx, p)?, u32_at(idx, p + 8)?, u32_at(idx, p + 12)?, u32_at(idx, p + 16)?));
        p += 20;
    }
    Ok(Index { bundles, files })
}

/// 한글 표가 있을 법한 폴더 (POE2는 data/balance/ 아래) · 옵션 문구 틀 폴더
fn table_dirs(game: Game) -> [&'static str; 2] {
    match game {
        Game::Poe1 => ["data/korean/", "data/balance/korean/"],
        Game::Poe2 => ["data/balance/korean/", "data/korean/"],
    }
}
fn csd_dirs(game: Game) -> [&'static str; 2] {
    match game {
        Game::Poe1 => ["metadata/statdescriptions/", "data/statdescriptions/"],
        Game::Poe2 => ["data/statdescriptions/", "metadata/statdescriptions/"],
    }
}

/// ggpk 안의 번들 파일을 경로로 읽는 것 (색인을 한 번만 푼다)
struct Reader {
    g: Ggpk,
    root: u64,
    index: Index,
    by_hash: HashMap<u64, (u32, u32, u32)>,
}

impl Reader {
    fn open(ggpk: &Path, wanted: &[String]) -> R<Reader> {
        let (mut g, root) = Ggpk::open(ggpk)?;
        let raw = g.read_file(root, "Bundles2/_.index.bin")?;
        let index = parse_index(&unbundle(&raw, 0, None)?)?;
        // 찾을 경로들의 해시만 골라 둔다 (색인 400만 개를 한 번만 훑는다)
        let want: std::collections::HashSet<u64> = wanted.iter().map(|p| path_hash(p)).collect();
        let by_hash = index.files.iter().filter(|f| want.contains(&f.0)).map(|f| (f.0, (f.1, f.2, f.3))).collect();
        Ok(Reader { g, root, index, by_hash })
    }

    /// 경로의 파일 (색인에 없으면 None)
    fn file(&mut self, path: &str) -> R<Option<Vec<u8>>> {
        let Some(&(bi, off, size)) = self.by_hash.get(&path_hash(path)) else { return Ok(None) };
        let bundle = self.index.bundles.get(bi as usize).ok_or("번들 번호가 범위 밖")?.clone();
        let raw = self.g.read_file(self.root, &format!("Bundles2/{bundle}.bundle.bin"))?;
        unbundle(&raw, off as usize, Some(size as usize)).map(Some)
    }

    /// 후보 경로 중 처음 있는 것
    fn first(&mut self, paths: &[String]) -> R<Option<Vec<u8>>> {
        for p in paths {
            if let Some(b) = self.file(p)? {
                return Ok(Some(b));
            }
        }
        Ok(None)
    }
}

/// ggpk → 베이스 이름 다리 + 클립보드 문구 + 옵션 문구 틀
pub(crate) fn extract(ggpk: &Path, game: Game) -> R<ClientData> {
    let in_tables = |name: &str| table_dirs(game).iter().map(|d| format!("{d}{name}")).collect::<Vec<_>>();
    let bases_p = in_tables("baseitemtypes.datc64");
    let classes_p = in_tables("itemclasses.datc64");
    let cs_p = [in_tables("clientstrings.datc64"), in_tables("clientstrings2.datc64")];
    let csd_p: Vec<Vec<String>> = crate::statdesc::FILES
        .iter()
        .map(|f| csd_dirs(game).iter().map(|d| format!("{d}{f}.csd")).collect())
        .collect();
    let mut all: Vec<String> = bases_p.clone();
    all.extend(classes_p.iter().cloned());
    all.extend(cs_p.iter().flatten().cloned());
    all.extend(csd_p.iter().flatten().cloned());
    let mut r = Reader::open(ggpk, &all)?;

    let dat = r.first(&bases_p)?.ok_or("한글 베이스 표가 색인에 없음")?;
    let names = names_of(parse_two_strings(&dat, |s| s.starts_with("Metadata/"))?);

    // 클립보드 문구: 없거나 못 읽어도 이름 다리는 쓴다 (문구는 기본값으로)
    let mut labels = HashMap::new();
    for p in &cs_p {
        let rows = match r.first(p) {
            Ok(Some(dat)) => parse_two_strings(&dat, |s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')),
            _ => continue,
        };
        for (id, text) in rows.unwrap_or_default() {
            if crate::labels::CLIENT_IDS.contains(&id.as_str()) && !text.is_empty() {
                labels.entry(id).or_insert(text);
            }
        }
    }

    // 아이템 종류: 없거나 못 읽어도 나머지는 쓴다 (종류 이름으로만 카테고리를 찾는다)
    let mut classes = HashMap::new();
    if let Ok(Some(dat)) = r.first(&classes_p) {
        for (id, ko) in parse_two_strings(&dat, |s| s.chars().all(|c| c.is_ascii_graphic() || c == ' ')).unwrap_or_default() {
            if !ko.is_empty() {
                classes.entry(ko).or_insert(id);
            }
        }
    }

    // 옵션 문구 틀 (UTF-16)
    let mut stats = Vec::new();
    for p in &csd_p {
        let Ok(Some(b)) = r.first(p) else { continue };
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16_lossy(&u);
        stats.extend(crate::statdesc::parse_csd(text.trim_start_matches('\u{feff}')));
    }
    Ok(ClientData { names, labels, stats, classes })
}

/// 경로들의 파일을 한 번에 (색인은 한 번만 푼다). 색인에 없는 경로는 None
pub(crate) fn read_files(ggpk: &Path, paths: &[String]) -> R<Vec<Option<Vec<u8>>>> {
    let mut r = Reader::open(ggpk, paths)?;
    paths.iter().map(|p| r.file(p)).collect()
}

/// 한글 표 하나를 (Id, 이름)으로 (점검 시험용: ItemClasses 등)
#[cfg(test)]
pub(crate) fn table_pairs(ggpk: &Path, game: Game, name: &str) -> R<Vec<(String, String)>> {
    let p: Vec<String> = table_dirs(game).iter().map(|d| format!("{d}{name}")).collect();
    let mut r = Reader::open(ggpk, &p)?;
    let dat = r.first(&p)?.ok_or("표가 색인에 없음")?;
    parse_two_strings(&dat, |s| s.chars().all(|c| c.is_ascii_graphic() || c == ' '))
}

// ---------------- datc64 표 ----------------

/// 가변 영역의 UTF-16 문자열 (0으로 끝남)
fn utf16z(b: &[u8], p: usize) -> Option<String> {
    let mut u = Vec::new();
    let mut i = p;
    loop {
        let s = b.get(i..i + 2)?;
        let c = u16::from_le_bytes([s[0], s[1]]);
        if c == 0 {
            break;
        }
        u.push(c);
        i += 2;
        if u.len() > 1024 {
            return None;
        }
    }
    String::from_utf16(&u).ok()
}

fn has_hangul(s: &str) -> bool {
    s.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
}

/// datc64: 줄 수(u32) + 고정 폭 줄들 + 0xBB×8 + 가변 영역(문자열은 가변 영역 안 위치 u64).
/// 칸 구성은 패치마다 바뀔 수 있어 고정 위치를 믿지 않는다: Id는 첫 칸(`id_ok`로 확인)이고,
/// 이름·문구 칸은 앞쪽에서 한글 문자열이 가장 많이 나오는 칸으로 찾는다.
fn parse_two_strings(dat: &[u8], id_ok: fn(&str) -> bool) -> R<Vec<(String, String)>> {
    let rows = u32_at(dat, 0)? as usize;
    if rows == 0 {
        return Err("빈 표".into());
    }
    let magic = (4..dat.len().saturating_sub(8))
        .find(|&p| (p - 4) % rows == 0 && dat[p..p + 8] == [0xBB; 8])
        .ok_or("가변 영역 표시가 없음")?;
    let width = (magic - 4) / rows;
    let var = &dat[magic..];
    let string_at = |row: usize, col: usize| -> Option<String> {
        let p = u64_at(dat, 4 + row * width + col).ok()? as usize;
        if p < 8 || p >= var.len() {
            return None;
        }
        utf16z(var, p)
    };
    let sample: Vec<usize> = (0..rows).step_by((rows / 400).max(1)).collect();
    let ids = sample.iter().filter(|&&r| string_at(r, 0).is_some_and(|s| !s.is_empty() && id_ok(&s))).count();
    if ids * 10 < sample.len() * 9 {
        return Err("Id 칸을 못 찾음 (표 구조가 바뀜)".into());
    }
    // 한글이 나온 줄 수가 아니라 '서로 다른' 한글 문자열 수로 고른다 — 모든 줄이 같은 값인 정수 칸을
    // 위치로 읽으면 모든 줄이 같은 한글 문장(의 중간)을 가리켜 1등이 된다 (POE2 ClientStrings에서 실제로)
    let (col, hits) = (8..width.saturating_sub(7).min(160))
        .map(|c| {
            let distinct: std::collections::HashSet<String> =
                sample.iter().filter_map(|&r| string_at(r, c)).filter(|s| has_hangul(s)).collect();
            (c, distinct.len())
        })
        .max_by_key(|&(c, n)| (n, std::cmp::Reverse(c)))
        .ok_or("이름 칸을 못 찾음")?;
    if hits * 10 < sample.len() * 3 {
        return Err("한글 이름 칸을 못 찾음 (표 구조가 바뀜)".into());
    }
    Ok((0..rows)
        .filter_map(|r| Some((string_at(r, 0)?, string_at(r, col).unwrap_or_default())))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn murmur_path_hash() {
        // 실제 POE2 색인에 있는 해시와 같아야 한다 (live_extract로 확인) — 여기선 결정성만
        assert_eq!(path_hash("Data/Balance/Korean/BaseItemTypes.datc64"), path_hash("data/balance/korean/baseitemtypes.datc64"));
        assert_ne!(path_hash("a"), path_hash("b"));
    }

    #[test]
    fn names_keep_candidates() {
        let n = names_of(vec![
            ("Metadata/Q".into(), "초대".into()),
            ("Metadata/C".into(), "초대".into()),
            ("Metadata/X".into(), "".into()),
        ]);
        assert_eq!(n["초대"], vec!["Metadata/Q".to_string(), "Metadata/C".to_string()]);
        assert_eq!(n.len(), 1);
    }

    /// 작은 가짜 datc64: 칸 = Id(8) + 숫자(4) + 이름(8)
    #[test]
    fn bases_find_name_column() {
        let names = [("Metadata/A", "카오스 오브"), ("Metadata/B", "신성한 오브"), ("Metadata/C", "")];
        let mut var = vec![0xBB; 8];
        let mut fixed = Vec::new();
        for (id, name) in names {
            let ip = var.len() as u64;
            var.extend(id.encode_utf16().flat_map(u16::to_le_bytes).chain([0, 0, 0, 0]));
            let np = var.len() as u64;
            var.extend(name.encode_utf16().flat_map(u16::to_le_bytes).chain([0, 0, 0, 0]));
            fixed.extend(ip.to_le_bytes());
            fixed.extend(7u32.to_le_bytes());
            fixed.extend(np.to_le_bytes());
        }
        let mut dat = (names.len() as u32).to_le_bytes().to_vec();
        dat.extend(fixed);
        dat.extend(var);
        let rows = parse_two_strings(&dat, |s| s.starts_with("Metadata/")).unwrap();
        assert_eq!(rows[0], ("Metadata/A".to_string(), "카오스 오브".to_string()));
        assert_eq!(rows[2].1, "");
    }

    /// 실제 설치된 게임에서 뽑기 (POE_GGPK=…\Content.ggpk, POE_GAME=1|2)
    #[test]
    #[ignore]
    fn live_extract() {
        let path = std::env::var("POE_GGPK").expect("POE_GGPK");
        let game = if std::env::var("POE_GAME").as_deref() == Ok("1") { Game::Poe1 } else { Game::Poe2 };
        let t = std::time::Instant::now();
        let data = extract(Path::new(&path), game).unwrap();
        let names = &data.names;
        println!(
            "이름 {} · 문구 {}/{} · 옵션 문구 틀 {} ({:.2}초)",
            names.len(),
            data.labels.len(),
            crate::labels::CLIENT_IDS.len(),
            data.stats.len(),
            t.elapsed().as_secs_f64()
        );
        let missing: Vec<&&str> = crate::labels::CLIENT_IDS.iter().filter(|i| !data.labels.contains_key(**i)).collect();
        println!("  없는 문구 id: {missing:?}");
        println!("  더해지는 문구: {:?}", crate::labels::Labels::with_client(&data.labels).added());
        for k in ["카오스 오브", "엑잘티드 오브", "불멸의 관측기", "야생 관측기", "왕실 관측기", "점토 덫"] {
            println!("  {k} → {:?}", names.get(k));
        }
        assert!(names.len() > 1000);
    }
}

/// 캐시 나누기 점검 (게임 파일을 실제로 읽는다)
#[cfg(test)]
mod split_cache {
    use super::*;

    /// 예전 통합 파일만 있을 때: 저장된 ggpk 경로로 게임별 파일을 다시 뽑고, 다 옮기면 예전 파일을 지운다
    /// `MIG_DIR=<빈 폴더> POE1_GGPK=… POE2_GGPK=… cargo test --release migrate_old_cache -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn migrate_old_cache() {
        let (Ok(dir), Ok(g1), Ok(g2)) = (std::env::var("MIG_DIR"), std::env::var("POE1_GGPK"), std::env::var("POE2_GGPK")) else { return };
        let cache = Cache::new(PathBuf::from(&dir));
        let old = serde_json::json!({
            "poe1": {"ts": 0, "data": {"v": 9, "ggpk": g1, "size": 1, "mtime": 0.0, "names": {"x": ["y"]}}},
            "poe2": {"ts": 0, "data": {"v": 9, "ggpk": g2, "size": 1, "mtime": 0.0, "names": {"x": ["y"]}}},
        });
        std::fs::write(cache.path(OLD_FILE), serde_json::to_vec(&old).unwrap()).unwrap();
        for (k, game) in [Game::Poe1, Game::Poe2].into_iter().enumerate() {
            let ggpk = match lookup(&cache, game, None) {
                Lookup::Stale { cached, ggpk } => {
                    assert!(cached.is_none(), "예전 파일 내용은 쓰지 않는다");
                    ggpk
                }
                _ => panic!("예전 파일의 ggpk 경로를 못 가져옴"),
            };
            rebuild(&cache, game, &ggpk).expect("다시 뽑기");
            assert!(cache.path(&file_name(game)).exists());
            assert!(matches!(lookup(&cache, game, None), Lookup::Fresh(..)), "옮긴 뒤엔 게임이 안 켜져 있어도 신선");
            let old_exists = cache.path(OLD_FILE).exists();
            println!("{}: 옮김, 예전 파일 남음 {old_exists}", game.label());
            assert_eq!(old_exists, k == 0, "두 게임 다 옮기면 예전 파일을 지운다");
        }
    }

    /// 캐시 한 게임 읽기의 최대 메모리: MODE=old(범용 JSON 트리 거쳐) / new(구조체로 바로)
    /// `CACHE_FILE=…/client_cache_poe2.json MODE=new cargo test --release cache_memory -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cache_memory() {
        let (Ok(file), Ok(mode)) = (std::env::var("CACHE_FILE"), std::env::var("MODE")) else { return };
        use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let peak = || unsafe {
            let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
            (c.PeakWorkingSetSize as f64 / 1e6, c.WorkingSetSize as f64 / 1e6)
        };
        let before = peak();
        let t = std::time::Instant::now();
        let bytes = std::fs::read(&file).unwrap();
        let data = if mode == "old" {
            let mut v: Value = serde_json::from_slice(&bytes).unwrap();
            drop(bytes);
            // 예전 통합 파일이면 그 게임 것만 (예전 코드처럼 꺼낸 뒤 부분마다 복사해 옮긴다)
            if let Ok(k) = std::env::var("KEY") {
                v = v[k.as_str()]["data"].take();
            }
            let e = Entry {
                names: serde_json::from_value(v["names"].clone()).unwrap_or_default(),
                labels: serde_json::from_value(v["labels"].clone()).unwrap_or_default(),
                stats: serde_json::from_value(v["stats"].clone()).unwrap_or_default(),
                classes: serde_json::from_value(v["classes"].clone()).unwrap_or_default(),
                ..Default::default()
            };
            drop(v);
            ClientData::from_entry(e).unwrap()
        } else {
            let e: Entry = serde_json::from_slice(&bytes).unwrap();
            drop(bytes);
            ClientData::from_entry(e).unwrap()
        };
        let took = t.elapsed();
        let after = peak();
        println!(
            "{mode}: 읽기 {:.3}초 · 최대 메모리 {:.0}MB → {:.0}MB (+{:.0}MB) · 다 읽은 뒤 사용 {:.0}MB · 항목 {}개",
            took.as_secs_f64(), before.0, after.0, after.0 - before.0, after.1, data.stats.len()
        );
    }
}
