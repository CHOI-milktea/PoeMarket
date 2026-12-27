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
/// 12: 옵션 문구 틀 항목에 '지도 스탯인지' 추가 (지도 아닌 아이템에서 지도 번호 후보를 거른다)
const VERSION: u64 = 12;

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

/// 캐시 파일 그대로 (게임 폴더·ggpk를 보지 않는다 — 패치 전후 비교 시험용)
#[cfg(test)]
pub fn read_cached(cache: &Cache, game: Game) -> Option<ClientData> {
    read_entry(cache, game).and_then(ClientData::from_entry)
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
pub(crate) fn stamp(ggpk: &Path) -> Option<(u64, f64)> {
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

}

// ---------------- 번들 ----------------

/// ggpk 안의 번들 하나. 머리(블록 크기 표)만 읽어 두고, 쓸 블록만 그때그때 ggpk에서 읽어 푼다 —
/// 번들을 통째로 메모리에 올리지 않는다 (색인 번들은 압축 116MB · 풀면 151MB나 된다).
struct Bundle {
    total: usize,    // 풀린 전체 크기
    gran: usize,     // 블록 하나가 풀린 크기
    starts: Vec<u64>, // 블록마다 ggpk 안 위치
    sizes: Vec<u32>, // 블록마다 압축된 크기
}

impl Bundle {
    fn open(g: &mut Ggpk, off: u64, size: u64) -> R<Bundle> {
        if size < 60 {
            return Err("번들이 잘림".into());
        }
        let h = g.read_at(off, 60)?;
        let total = u64_at(&h, 20)? as usize;
        let blocks = u32_at(&h, 36)? as usize;
        let gran = u32_at(&h, 40)? as usize;
        if gran == 0 || blocks == 0 || blocks > 1 << 24 || blocks.saturating_mul(gran) < total {
            return Err("번들 머리가 이상합니다".into());
        }
        let table = 60 + blocks as u64 * 4;
        if table > size {
            return Err("번들이 잘림".into());
        }
        let t = g.read_at(off + 60, blocks * 4)?;
        let sizes: Vec<u32> = t.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let mut starts = Vec::with_capacity(blocks);
        let mut p = off + table;
        for &s in &sizes {
            starts.push(p);
            p += s as u64;
        }
        if p > off + size {
            return Err("번들이 잘림".into());
        }
        Ok(Bundle { total, gran, starts, sizes })
    }

    /// i번째 블록을 풀어 buf에 담는다
    fn block(&self, g: &mut Ggpk, ex: &mut oozextract::Extractor, i: usize, buf: &mut Vec<u8>) -> R<()> {
        let n = self.gran.min(self.total.saturating_sub(i * self.gran));
        let src = g.read_at(self.starts[i], self.sizes[i] as usize)?;
        buf.clear();
        buf.resize(n, 0);
        ex.read_from_slice(&src, buf).map_err(|e| format!("압축 풀기: {e:?}"))?;
        Ok(())
    }

    /// [from, from+len) 구간만 푼다 (그 구간이 걸친 블록만)
    fn range(&self, g: &mut Ggpk, from: usize, len: usize) -> R<Vec<u8>> {
        if len == 0 {
            return Ok(Vec::new());
        }
        if from + len > self.total || len > 1 << 30 {
            return Err("번들 범위 밖".into());
        }
        let (first, last) = (from / self.gran, (from + len - 1) / self.gran);
        let mut out = Vec::with_capacity((last - first + 1) * self.gran);
        let (mut ex, mut buf) = (oozextract::Extractor::new(), Vec::new());
        for i in first..=last {
            self.block(g, &mut ex, i, &mut buf)?;
            out.extend_from_slice(&buf);
        }
        // 복사본을 만들지 않고 제자리에서 앞뒤를 잘라 낸다
        out.drain(..from - first * self.gran);
        if out.len() < len {
            return Err("번들 범위 밖".into());
        }
        out.truncate(len);
        Ok(out)
    }
}

/// 번들을 앞에서부터 블록 하나씩 풀며 읽는 것 (색인처럼 큰 번들을 다 올리지 않고 훑을 때)
struct Stream<'a> {
    g: &'a mut Ggpk,
    b: Bundle,
    ex: oozextract::Extractor,
    next: usize, // 다음에 풀 블록
    buf: Vec<u8>,
    pos: usize,
}

impl<'a> Stream<'a> {
    fn new(g: &'a mut Ggpk, b: Bundle) -> Self {
        Stream { g, b, ex: oozextract::Extractor::new(), next: 0, buf: Vec::new(), pos: 0 }
    }

    fn read(&mut self, out: &mut [u8]) -> R<()> {
        let mut done = 0;
        while done < out.len() {
            if self.pos == self.buf.len() {
                if self.next >= self.b.sizes.len() {
                    return Err("번들이 잘림".into());
                }
                self.b.block(self.g, &mut self.ex, self.next, &mut self.buf)?;
                self.next += 1;
                self.pos = 0;
            }
            let n = (out.len() - done).min(self.buf.len() - self.pos);
            out[done..done + n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            done += n;
            self.pos += n;
        }
        Ok(())
    }

    fn u32(&mut self) -> R<u32> {
        let mut b = [0; 4];
        self.read(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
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

/// 번들 색인에서 번들 이름들과, 찾는 경로 해시의 (번들 번호, 번들 안 위치, 크기)만 뽑는다.
/// 색인에는 파일이 400만 개 넘게 있다 — 다 담지 않고 블록 하나씩 풀며 훑고, 파일 목록 뒤의
/// 경로 표는 쓰지 않으니 풀지도 않는다.
type Found = HashMap<u64, (u32, u32, u32)>;

fn read_index(s: &mut Stream, want: &std::collections::HashSet<u64>) -> R<(Vec<String>, Found)> {
    let nb = s.u32()? as usize;
    let mut bundles = Vec::with_capacity(nb.min(1 << 20));
    let mut name = Vec::new();
    for _ in 0..nb {
        let l = s.u32()? as usize;
        if l > 4096 {
            return Err("색인의 번들 이름이 너무 깁니다".into());
        }
        name.resize(l, 0);
        s.read(&mut name)?;
        bundles.push(String::from_utf8_lossy(&name).into_owned());
        s.u32()?; // 풀린 크기
    }
    let nf = s.u32()? as usize;
    let mut found = HashMap::new();
    let mut rec = [0u8; 20];
    for _ in 0..nf {
        s.read(&mut rec)?;
        let hash = u64_at(&rec, 0)?;
        if want.contains(&hash) {
            found.insert(hash, (u32_at(&rec, 8)?, u32_at(&rec, 12)?, u32_at(&rec, 16)?));
        }
    }
    Ok((bundles, found))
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
    bundles: Vec<String>,
    by_hash: Found,
}

impl Reader {
    fn open(ggpk: &Path, wanted: &[String]) -> R<Reader> {
        let (mut g, root) = Ggpk::open(ggpk)?;
        let (off, size) = g.find(root, "Bundles2/_.index.bin")?;
        let index = Bundle::open(&mut g, off, size)?;
        // 찾을 경로들의 해시만 골라 둔다 (색인 400만 개를 한 번만 훑는다)
        let want: std::collections::HashSet<u64> = wanted.iter().map(|p| path_hash(p)).collect();
        let (bundles, by_hash) = read_index(&mut Stream::new(&mut g, index), &want)?;
        Ok(Reader { g, root, bundles, by_hash })
    }

    /// 경로의 파일 (색인에 없으면 None)
    fn file(&mut self, path: &str) -> R<Option<Vec<u8>>> {
        let Some(&(bi, from, size)) = self.by_hash.get(&path_hash(path)) else { return Ok(None) };
        let name = self.bundles.get(bi as usize).ok_or("번들 번호가 범위 밖")?;
        let (off, len) = self.g.find(self.root, &format!("Bundles2/{name}.bundle.bin"))?;
        let bundle = Bundle::open(&mut self.g, off, len)?;
        bundle.range(&mut self.g, from as usize, size as usize).map(Some)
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
        // 중간 u16 배열 없이 바로 글자로 (가장 큰 파일이 30MB라 사본 한 벌이 크다), 원본은 바로 버린다
        let mut text = String::with_capacity(b.len());
        let units = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        text.extend(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
        drop(b);
        stats.extend(crate::statdesc::parse_csd(text.trim_start_matches('\u{feff}')));
    }
    Ok(ClientData { names, labels, stats, classes })
}

/// 고유 아이템 한글 이름 → 그림 경로 ('art/2ditems/….dds', 소문자).
/// 고유 보관함 표(UniqueStashLayout)의 앞 두 칸이 이름(Words)과 겉모습(ItemVisualIdentity)의 줄 번호다.
/// 칸 자리가 바뀌었으면(패치) 엉뚱한 그림 대신 오류 — 이름의 한글·그림 경로 모양으로 확인한다
pub(crate) fn unique_arts(ggpk: &Path, game: Game) -> R<HashMap<String, String>> {
    let paths = |name: &str| -> Vec<String> {
        table_dirs(game).iter().copied().chain(["data/balance/", "data/"]).map(|d| format!("{d}{name}.datc64")).collect()
    };
    let (lp, wp, vp) = (paths("uniquestashlayout"), paths("words"), paths("itemvisualidentity"));
    let mut r = Reader::open(ggpk, &[lp.clone(), wp.clone(), vp.clone()].concat())?;
    let mut read = |p: &[String]| r.first(p)?.ok_or_else(|| format!("표가 색인에 없음: {}", p[0]));
    let (layout, words, looks) = (read(&lp)?, read(&wp)?, read(&vp)?);
    let (layout, words, looks) = (Table::new(&layout)?, Table::new(&words)?, Table::new(&looks)?);
    if layout.width < 32 || words.width < 56 || looks.width < 16 {
        return Err("고유 표 구조가 바뀜".into());
    }
    let mut out = HashMap::new();
    let mut bad = 0;
    for row in 0..layout.rows {
        let name = layout.key(row, 0).filter(|&k| k < words.rows as u64).and_then(|k| words.string(k as usize, 48));
        let art = layout.key(row, 16).filter(|&k| k < looks.rows as u64).and_then(|k| looks.string(k as usize, 8)).map(|a| a.to_lowercase());
        match (name, art) {
            (Some(n), Some(a)) if has_hangul(&n) && a.starts_with("art/") && a.ends_with(".dds") => {
                out.entry(n).or_insert(a);
            }
            _ => bad += 1,
        }
    }
    if out.is_empty() || bad * 2 > layout.rows {
        return Err(format!("고유 표 구조가 바뀜 ({}줄 중 {bad}줄을 못 읽음)", layout.rows));
    }
    Ok(out)
}

/// 경로들의 파일을 하나씩 꺼내 `each`에 넘긴다 (색인은 한 번만 훑는다). 색인에 없는 경로는 None.
/// 다 모아 두지 않으니 한 번에 하나만 메모리에 있다. 읽다 실패하면 거기서 멈추고 오류를 돌려준다.
pub(crate) fn read_each(ggpk: &Path, paths: &[String], mut each: impl FnMut(&String, Option<Vec<u8>>)) -> R<()> {
    let mut r = Reader::open(ggpk, paths)?;
    for p in paths {
        each(p, r.file(p)?);
    }
    Ok(())
}

/// 경로들의 파일을 한 번에 (시험용 — 앱은 read_each로 하나씩)
#[cfg(test)]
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

/// 베이스 한글 이름 → (아이템 종류 한글 이름, 종류 id) — 모든 아이템 검색 점검 시험용.
/// BaseItemTypes의 둘째 칸(8바이트째)이 ItemClasses 줄 번호다 (커뮤니티 표 정의). 표 구조가 바뀌었으면 오류
#[cfg(test)]
pub(crate) fn base_classes(ggpk: &Path, game: Game) -> R<HashMap<String, (String, String)>> {
    let bases_p: Vec<String> = table_dirs(game).iter().map(|d| format!("{d}baseitemtypes.datc64")).collect();
    let classes_p: Vec<String> = table_dirs(game).iter().map(|d| format!("{d}itemclasses.datc64")).collect();
    let mut all = bases_p.clone();
    all.extend(classes_p.iter().cloned());
    let mut r = Reader::open(ggpk, &all)?;
    let bases = r.first(&bases_p)?.ok_or("베이스 표가 색인에 없음")?;
    let classes = r.first(&classes_p)?.ok_or("아이템 종류 표가 색인에 없음")?;
    // 표 모양: 줄 수, 줄 너비, 가변 영역
    let layout = |dat: &[u8]| -> R<(usize, usize, usize)> {
        let rows = u32_at(dat, 0)? as usize;
        let magic = (4..dat.len().saturating_sub(8)).find(|&p| (p - 4) % rows.max(1) == 0 && dat[p..p + 8] == [0xBB; 8]).ok_or("가변 영역 표시가 없음")?;
        Ok((rows, (magic - 4) / rows.max(1), magic))
    };
    let string_at = |dat: &[u8], (_, width, magic): (usize, usize, usize), row: usize, col: usize| -> Option<String> {
        let p = u64_at(dat, 4 + row * width + col).ok()? as usize;
        let var = &dat[magic..];
        if p < 8 || p >= var.len() {
            return None;
        }
        utf16z(var, p)
    };
    // 한글이 가장 다양하게 나오는 칸 = 이름 칸
    let name_col = |dat: &[u8], l: (usize, usize, usize)| -> usize {
        let sample: Vec<usize> = (0..l.0).step_by((l.0 / 400).max(1)).collect();
        (8..l.1.saturating_sub(7).min(160))
            .max_by_key(|&c| {
                let d: std::collections::HashSet<String> = sample.iter().filter_map(|&r| string_at(dat, l, r, c)).filter(|s| has_hangul(s)).collect();
                (d.len(), std::cmp::Reverse(c))
            })
            .unwrap_or(8)
    };
    let (bl, cl) = (layout(&bases)?, layout(&classes)?);
    let cname = name_col(&classes, cl);
    let class_rows: Vec<(String, String)> =
        (0..cl.0).map(|r| (string_at(&classes, cl, r, 0).unwrap_or_default(), string_at(&classes, cl, r, cname).unwrap_or_default())).collect();
    // 종류 칸 확인: 거의 모든 줄이 종류 줄 수보다 작은 번호여야 한다
    let key_at = |row: usize| u64_at(&bases, 4 + row * bl.1 + 8).ok();
    let valid = (0..bl.0).filter(|&r| key_at(r).is_some_and(|k| (k as usize) < cl.0)).count();
    if valid * 100 < bl.0 * 95 {
        return Err(format!("베이스 표의 종류 칸이 맞지 않음 ({valid}/{}) — 표 구조가 바뀜", bl.0).into());
    }
    let bname = name_col(&bases, bl);
    let mut out = HashMap::new();
    for row in 0..bl.0 {
        let (Some(name), Some(k)) = (string_at(&bases, bl, row, bname), key_at(row)) else { continue };
        if let (false, Some((id, ko))) = (name.is_empty(), class_rows.get(k as usize)) {
            out.entry(name).or_insert((ko.clone(), id.clone()));
        }
    }
    Ok(out)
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

/// datc64 표 하나 (고정 너비 줄 + 가변 영역)
struct Table<'a> {
    dat: &'a [u8],
    rows: usize,
    width: usize,
    var: &'a [u8],
}

const NULL_KEY: u64 = 0xfefe_fefe_fefe_fefe;

impl<'a> Table<'a> {
    fn new(dat: &'a [u8]) -> R<Table<'a>> {
        let rows = u32_at(dat, 0)? as usize;
        // 끝까지 (문자열이 없는 표는 표시가 파일 맨 끝 8바이트)
        let magic = (4..=dat.len().saturating_sub(8))
            .find(|&p| (p - 4) % rows.max(1) == 0 && dat[p..p + 8] == [0xBB; 8])
            .ok_or("가변 영역 표시가 없음")?;
        Ok(Table { dat, rows, width: (magic - 4) / rows.max(1), var: &dat[magic..] })
    }
    fn at(&self, row: usize, col: usize) -> usize {
        4 + row * self.width + col
    }
    fn string(&self, row: usize, col: usize) -> Option<String> {
        let p = u64_at(self.dat, self.at(row, col)).ok()? as usize;
        if p < 8 || p >= self.var.len() {
            return None;
        }
        utf16z(self.var, p)
    }
    /// 다른 표의 줄 번호 (16바이트 중 앞 8바이트). 비어 있으면 None
    fn key(&self, row: usize, col: usize) -> Option<u64> {
        u64_at(self.dat, self.at(row, col)).ok().filter(|&k| k != NULL_KEY)
    }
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

    /// 게임 파일 뽑기의 최대 메모리 (POE_GGPK=…\Content.ggpk, POE_GAME=1|2)
    /// `cargo test --release extract_peak -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn extract_peak() {
        let Ok(path) = std::env::var("POE_GGPK") else { return };
        let game = if std::env::var("POE_GAME").as_deref() == Ok("1") { Game::Poe1 } else { Game::Poe2 };
        let mem = || {
            let (ws, commit) = crate::util::memory_mb();
            let (peak, _) = peak_mb();
            format!("작업 집합 {ws:.0}MB · 커밋 {commit:.0}MB · 최대 작업 집합 {peak:.0}MB")
        };
        println!("시작: {}", mem());
        let t = std::time::Instant::now();
        let r = Reader::open(Path::new(&path), &["data/balance/korean/baseitemtypes.datc64".to_string()]).unwrap();
        println!("색인 훑은 뒤: {} (번들 {}개, 찾은 파일 {}개, {:.2}초)", mem(), r.bundles.len(), r.by_hash.len(), t.elapsed().as_secs_f64());
        drop(r);
        // 옵션 문구 틀 파일마다 크기와 최대 메모리
        let paths: Vec<String> = crate::statdesc::FILES.iter().flat_map(|f| csd_dirs(game).map(|d| format!("{d}{f}.csd"))).collect();
        let mut r = Reader::open(Path::new(&path), &paths).unwrap();
        for p in &paths {
            if let Some(b) = r.file(p).unwrap() {
                println!("  {p}: {:.1}MB → {}", b.len() as f64 / 1e6, mem());
            }
        }
        drop(r);
        let t = std::time::Instant::now();
        let data = extract(Path::new(&path), game).unwrap();
        println!("뽑기 뒤: {} (이름 {}개, {:.2}초)", mem(), data.names.len(), t.elapsed().as_secs_f64());
    }

    fn peak_mb() -> (f64, f64) {
        use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        unsafe {
            let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
            (c.PeakWorkingSetSize as f64 / 1e6, c.PeakPagefileUsage as f64 / 1e6)
        }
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

#[cfg(test)]
pub(crate) mod mods_dump;
