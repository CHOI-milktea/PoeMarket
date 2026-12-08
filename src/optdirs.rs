//! 옵션 값 방향 기억 — 거래소 값을 최소로 걸지(클수록 좋음) 최대로 걸지(작을수록 좋음), 값 없이 걸지.
//!
//! 기본값 표(`option_dirs_default.json`)는 게임 데이터로 미리 만들어 앱에 묶어 둔 것이다
//! (옵션 종류 등급 사다리 + 스탯 하나짜리 비핵심 패시브 — 두 근거가 겹친 곳에서 POE1 106/106·POE2 80/80 일치.
//! 표를 만든 스크립트는 저장소에 없다). 표에 없는 옵션은 부르는 쪽의 기존 규칙을 쓴다.
//! 사용자가 옵션 창에서 화살표를 바꾸면 실행 파일 옆 `option_dirs.json`에 적고, 표보다 먼저 쓴다.
//! 키는 '게임|거래소 번호'('poe1|stat_3299347043') — 구역(explicit/implicit …)이 달라도 번호가 같으면 같은 옵션.
//! 옵션 창에서 수를 눌러 바꾼 기준값(현재 수치 / 같은 계층 최소값)도 같은 파일에 '키#base'로 적는다.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::watcher::Game;

/// 거래소 값 기준 방향
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeDir {
    /// 최소값으로 (클수록 좋음)
    Min,
    /// 최대값으로 (작을수록 좋음)
    Max,
    /// 값 조건 없음
    Any,
}

impl TradeDir {
    pub fn code(self) -> &'static str {
        match self {
            TradeDir::Min => "min",
            TradeDir::Max => "max",
            TradeDir::Any => "any",
        }
    }
    pub fn parse(s: &str) -> Option<TradeDir> {
        match s {
            "min" => Some(TradeDir::Min),
            "max" => Some(TradeDir::Max),
            "any" => Some(TradeDir::Any),
            _ => None,
        }
    }
}

const DEFAULT: &str = include_str!("option_dirs_default.json");

fn game_key(game: Game) -> &'static str {
    crate::defs::game_key(game)
}

/// 거래소 옵션 id('explicit.stat_123') → 기억 키 ('poe1|stat_123')
pub fn key_of(game: Game, sid: &str) -> String {
    let tail = sid.split_once('.').map_or(sid, |(_, t)| t);
    format!("{}|{tail}", game_key(game))
}

fn defaults() -> &'static HashMap<String, TradeDir> {
    static D: OnceLock<HashMap<String, TradeDir>> = OnceLock::new();
    D.get_or_init(|| {
        let v: HashMap<String, HashMap<String, i8>> = serde_json::from_str(DEFAULT).unwrap_or_default();
        v.into_iter()
            .flat_map(|(g, m)| m.into_iter().map(move |(k, d)| (format!("{g}|{k}"), if d < 0 { TradeDir::Max } else { TradeDir::Min })))
            .collect()
    })
}

fn user_path() -> PathBuf {
    crate::util::app_dir().join("option_dirs.json")
}

/// 사용자가 바꾼 방향 (처음 쓸 때 파일에서 읽는다)
fn user() -> &'static Mutex<Option<HashMap<String, String>>> {
    static U: OnceLock<Mutex<Option<HashMap<String, String>>>> = OnceLock::new();
    U.get_or_init(|| Mutex::new(None))
}

fn with_user<R>(f: impl FnOnce(&mut HashMap<String, String>) -> R) -> R {
    let mut g = user().lock().unwrap();
    let m = g.get_or_insert_with(|| {
        std::fs::read(user_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    });
    f(m)
}

/// 이 옵션의 방향: 사용자가 바꾼 것 → 기본값 표. 둘 다 없으면 None (부르는 쪽 기존 규칙)
pub fn get(key: &str) -> Option<TradeDir> {
    with_user(|m| m.get(key).and_then(|s| TradeDir::parse(s))).or_else(|| defaults().get(key).copied())
}

/// 기준값 기억 키: 방향과 같은 파일에 '옵션 키#base' = "now"(현재 수치) | "tier"(같은 계층 최소값)
fn base_of(key: &str) -> String {
    format!("{key}#base")
}

/// 사용자가 고른 기준값 (Some(true) = 현재 수치). 고른 적 없으면 None (부르는 쪽 규칙)
pub fn get_base(key: &str) -> Option<bool> {
    with_user(|m| match m.get(&base_of(key)).map(String::as_str) {
        Some("now") => Some(true),
        Some("tier") => Some(false),
        _ => None,
    })
}

/// 사용자가 바꾼 기준값을 적는다 (파일에 바로)
pub fn set_base(key: &str, now: bool) {
    put(base_of(key), if now { "now" } else { "tier" });
}

/// 사용자가 바꾼 방향을 적는다 (파일에 바로)
pub fn set_user(key: &str, d: TradeDir) {
    put(key.to_string(), d.code());
}

fn put(key: String, value: &str) {
    let text = with_user(|m| {
        m.insert(key, value.to_string());
        let sorted: std::collections::BTreeMap<_, _> = m.iter().collect();
        serde_json::to_vec_pretty(&sorted).ok()
    });
    if let Some(t) = text {
        let p = user_path();
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, &t).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_table() {
        // 게임 데이터로 미리 정한 기본값 (거래소 값 기준)
        assert_eq!(defaults().get("poe1|stat_3299347043"), Some(&TradeDir::Min)); // 생명력 최대치 +#
        assert_eq!(defaults().get("poe1|stat_3736589033"), Some(&TradeDir::Max)); // 스킬의 총 마나 소모 +# (아이템엔 -9)
        assert_eq!(defaults().get("poe2|stat_3639275092"), Some(&TradeDir::Max)); // 능력치 요구사항 #% 증가 (아이템엔 '감소')
        assert_eq!(key_of(Game::Poe2, "explicit.stat_3639275092"), "poe2|stat_3639275092");
        assert_eq!(key_of(Game::Poe1, "implicit.stat_3299347043"), "poe1|stat_3299347043");
    }
}
