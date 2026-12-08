//! 디스크 캐시 — 파이썬판과 같은 파일 이름·같은 형식 (캐시 파일을 그대로 옮겨 쓸 수 있게).
//!
//!   meta_cache.json / ninja_types_cache.json : {키: {"ts": 초, "data": ...}}
//!   ninja_cache.json                         : {키: {"ts": 초, "lines": {...}}}
//!   defs_cache.json                          : {"poe1|items": {"ts", "league", "result": [...]}, ...}
//!   digest_cache.json                        : {"poe1|리그|시각": [[a, b, va, vb], ...], ...}
//!
//! 큰 파일(정의 4MB, 집계 12MB)은 통째로 객체로 올리지 않는다 — 필요한 키만 골라 읽는다.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::de::{DeserializeOwned, IgnoredAny, MapAccess, Visitor};
use serde::Deserializer;
use serde_json::value::RawValue;
use serde_json::{json, Value};

use crate::net::now;

pub struct Cache {
    dir: PathBuf,
}

/// 쓰는 도중 꺼져도 파일이 깨지지 않게: 임시 파일에 쓰고 바꿔 끼운다.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) {
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

impl Cache {
    pub fn new(dir: PathBuf) -> Cache {
        Cache { dir }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn read_object(&self, name: &str) -> serde_json::Map<String, Value> {
        std::fs::read(self.path(name))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// {키: {"ts", field}} 형식의 작은 파일에서 한 항목. ttl=None이면 기한을 보지 않는다.
    pub fn load(&self, name: &str, key: &str, field: &str, ttl: Option<f64>) -> Option<Value> {
        let mut blob = self.read_object(name);
        let entry = blob.remove(key)?;
        let ts = entry.get("ts").and_then(Value::as_f64).unwrap_or(0.0);
        if ttl.is_some_and(|t| now() - ts >= t) {
            return None;
        }
        match entry {
            Value::Object(mut m) => m.remove(field),
            _ => None,
        }
    }

    pub fn save(&self, name: &str, key: &str, field: &str, data: Value) {
        let mut blob = self.read_object(name);
        blob.insert(key.to_string(), json!({ "ts": now(), field: data }));
        if let Ok(text) = serde_json::to_vec(&Value::Object(blob)) {
            write_atomic(&self.path(name), &text);
        }
    }

    // ---------- 게임별로 나눈 파일 (예전에는 두 게임이 한 파일) ----------

    /// 예전 통합 파일에서 이 게임 것(키가 '게임|'으로 시작)을 게임별 파일로 옮긴다. 게임별 파일이 이미 있으면 아무것도 안 한다.
    /// `keep`이 거짓인 항목은 옮기지 않고 버린다 (지난 시간대 등). 예전 파일이 비면 지운다.
    fn split_old(&self, old: &str, new: &str, game_key: &str, keep: impl Fn(&str) -> bool) {
        let (old_p, new_p) = (self.path(old), self.path(new));
        if new_p.exists() || !old_p.exists() {
            return;
        }
        let Some(mut all) = std::fs::read(&old_p).ok().and_then(|b| serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(&b).ok())
        else {
            return;
        };
        let prefix = format!("{game_key}|");
        let mine: BTreeMap<String, Box<RawValue>> = all.iter().filter(|(k, _)| k.starts_with(&prefix) && keep(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        if let Ok(text) = serde_json::to_vec(&mine) {
            write_atomic(&new_p, &text);
        }
        all.retain(|k, _| !k.starts_with(&prefix));
        if all.is_empty() {
            let _ = std::fs::remove_file(&old_p);
        } else if let Ok(text) = serde_json::to_vec(&all) {
            write_atomic(&old_p, &text);
        }
    }

    // ---------- defs_cache_{poe1,poe2}.json ----------

    fn defs_file(&self, game_key: &str) -> String {
        let name = format!("defs_cache_{game_key}.json");
        self.split_old("defs_cache.json", &name, game_key, |_| true);
        name
    }

    /// 한 게임의 정의 전부 → 키('poe1|stats' …)마다 (받은 시각, 받을 때의 리그, 원문 JSON). 파일을 한 번만 읽는다.
    /// 원문으로 주는 건 필요한 것만 골라 파싱하게 하려고.
    pub fn load_defs(&self, game_key: &str) -> HashMap<String, (f64, Option<String>, Box<RawValue>)> {
        #[derive(serde::Deserialize)]
        struct Entry {
            #[serde(default)]
            ts: f64,
            #[serde(default)]
            league: Option<String>,
            result: Box<RawValue>,
        }
        let Some(bytes) = std::fs::read(self.path(&self.defs_file(game_key))).ok() else { return HashMap::new() };
        let all: HashMap<String, Entry> = serde_json::from_slice(&bytes).unwrap_or_default();
        all.into_iter().map(|(k, e)| (k, (e.ts, e.league, e.result))).collect()
    }

    /// 한 게임 정의의 항목마다 (받은 시각, 리그)만 — 내용은 건너뛴다 (새로 받을지 판단용)
    pub fn def_stamps(&self, game_key: &str) -> HashMap<String, (f64, Option<String>)> {
        #[derive(serde::Deserialize)]
        struct Stamp {
            #[serde(default)]
            ts: f64,
            #[serde(default)]
            league: Option<String>,
        }
        let Some(bytes) = std::fs::read(self.path(&self.defs_file(game_key))).ok() else { return HashMap::new() };
        let all: HashMap<String, Stamp> = serde_json::from_slice(&bytes).unwrap_or_default();
        all.into_iter().map(|(k, s)| (k, (s.ts, s.league))).collect()
    }

    pub fn save_def(&self, key: &str, league: Option<&str>, result: &RawValue) {
        self.save_def_at(key, league, result, now())
    }

    /// 받은 시각을 정해서 남긴다 (못 받았을 때 '한 시간 뒤 다시'를 기한으로 나타낸다). 키 앞부분('poe1|')이 파일을 정한다.
    pub fn save_def_at(&self, key: &str, league: Option<&str>, result: &RawValue, ts: f64) {
        let game_key = key.split('|').next().unwrap_or(key);
        let path = self.path(&self.defs_file(game_key));
        let mut all: BTreeMap<String, Box<RawValue>> = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let entry = format!(
            "{{\"ts\":{},\"league\":{},\"result\":{}}}",
            ts,
            serde_json::to_string(&league).unwrap_or_else(|_| "null".into()),
            result.get()
        );
        if let Ok(raw) = RawValue::from_string(entry) {
            all.insert(key.to_string(), raw);
        }
        if let Ok(text) = serde_json::to_vec(&all) {
            write_atomic(&path, &text);
        }
    }

    // ---------- digest_cache_{poe1,poe2}.json ----------

    /// 시간대 키 'poe1|리그|시각'의 게임별 파일. 예전 통합 파일에서 옮길 때 30시간 지난 시간대는 버린다.
    fn digest_file(&self, key_or_prefix: &str) -> String {
        let game_key = key_or_prefix.split('|').next().unwrap_or("");
        let name = format!("digest_cache_{game_key}.json");
        self.split_old("digest_cache.json", &name, game_key, |k| hour_fresh(k));
        name
    }

    /// 이 접두어(게임|리그|)로 시작하는 시간대만 읽는다. 나머지 키는 건너뛴다(메모리에 안 올림).
    pub fn load_hours(&self, prefix: &str) -> Vec<(String, Vec<(String, String, f64, f64)>)> {
        let Ok(bytes) = std::fs::read(self.path(&self.digest_file(prefix))) else { return Vec::new() };
        let mut de = serde_json::Deserializer::from_slice(&bytes);
        de.deserialize_map(PrefixMap::<Vec<(String, String, f64, f64)>> { prefix, _t: Default::default() })
            .unwrap_or_default()
    }

    /// 이 접두어의 시간대를 `hours`로 갈아 끼운다. 같은 게임의 다른 리그 것은 30시간이 지나면 지운다
    /// (앱은 최근 30시간만 쓴다 — 지난 리그 집계가 계속 쌓여 저장할 때마다 함께 읽고 쓰던 것).
    pub fn save_hours(&self, prefix: &str, hours: &[(String, Vec<(&str, &str, u64, u64)>)]) {
        let path = self.path(&self.digest_file(prefix));
        let mut all: BTreeMap<String, Box<RawValue>> = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        all.retain(|k, _| !k.starts_with(prefix) && hour_fresh(k));
        for (key, rows) in hours {
            if let Ok(text) = serde_json::to_string(rows) {
                if let Ok(raw) = RawValue::from_string(text) {
                    all.insert(key.clone(), raw);
                }
            }
        }
        if let Ok(text) = serde_json::to_vec(&all) {
            write_atomic(&path, &text);
        }
    }
}

/// 시간대 키 '게임|리그|시각(초)'이 최근 30시간 안인가 (모르는 모양이면 남긴다)
fn hour_fresh(key: &str) -> bool {
    key.rsplit('|').next().and_then(|t| t.parse::<f64>().ok()).is_none_or(|t| now() - t < 30.0 * 3600.0)
}

/// {키: 값} 객체에서 키가 접두어로 시작하는 것만 T로 읽고 나머지는 건너뛰는 방문자.
/// 접두어를 비우면 전부 읽되 파일에 적힌 순서를 지킨다 (HashMap으로 읽으면 순서가 사라진다).
pub struct PrefixMap<'a, T> {
    pub prefix: &'a str,
    pub _t: std::marker::PhantomData<T>,
}

/// 객체를 순서대로 읽는다 → [(키, 값)]
pub fn ordered_map<T: DeserializeOwned>(bytes: &[u8]) -> Option<Vec<(String, T)>> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    de.deserialize_map(PrefixMap::<T> { prefix: "", _t: Default::default() }).ok()
}

impl<'de, T: DeserializeOwned> Visitor<'de> for PrefixMap<'_, T> {
    type Value = Vec<(String, T)>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if key.starts_with(self.prefix) {
                out.push((key, map.next_value::<T>()?));
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(out)
    }
}
