//! config.json — 실행 폴더의 설정 파일. 없는 키는 기본값을 쓴다.
//! 아직 쓰지 않는 키도 지우지 않는다: 읽은 내용을 통째로 들고 있다가 그대로 저장한다.
//! 파일이 없으면 처음 켤 때 기본값으로 만든다 — 손으로 고칠 설정(mouse_button 등)이 처음부터 보이게
//! ('config.json이 자동 생성 안 된다' 제보, 2026-12-10. 전에는 설정을 처음 바꿀 때에야 생겼다).
//! 새 버전에서 늘어난 키도 켤 때 기본값으로 채워 넣는다 (고친 값·모르는 키는 그대로).
//! 못 읽은 파일(문법 오류·인코딩·잠김)은 그 실행 동안 절대 쓰지 않는다 — 쉼표 하나 틀린 파일을 기본값으로 덮어쓰지 않게

use serde_json::{json, Map, Value};

use crate::util::app_dir;

pub struct Config {
    data: Map<String, Value>,
    file: FileState,
}

/// 켤 때 읽은 config.json의 상태
#[derive(Debug, Clone, PartialEq)]
enum FileState {
    /// 파일이 없다 → 켤 때 만든다
    Missing,
    /// 읽었다. 기본값에 있는데 파일에 없던 키 (새 버전에서 늘어난 설정)
    Read { missing: Vec<String> },
    /// 있는데 못 읽었다 → 이 실행 동안 저장하지 않는다
    Broken,
}

/// 켤 때 파일을 맞춘 결과 (main이 로그로 남긴다)
#[derive(Debug, PartialEq)]
pub enum Prepared {
    Created,
    Filled(Vec<String>),
    Unchanged,
    Broken,
    Failed,
}

fn path() -> std::path::PathBuf {
    app_dir().join("config.json")
}

fn defaults() -> Map<String, Value> {
    let v = json!({
        "mouse_button": "mouse4",
        // 조회 버튼을 누르는 순간 조회 (끄면 뗄 때) — 설정 창 「누를 때 바로 조회」
        "search_on_press": false,
        // 화폐 시세 줄을 그 시간 가장 많이 거래된 기본 화폐로 (끄면 기준 화폐 + 카오스 환산) — 설정 창 「가장 많이 거래된 화폐로 시세 보기」
        "price_main_currency": false,
        "exit_with_game": false,
        "startup_notification": true,
        "update_check": true,
        // 복사 키(Ctrl·C) 사이 간격 ms, 0 = 한 번에 (설정 창 숫자 칸)
        "copy_key_gap_ms": 0,
        // 컨트롤러 사용: 복사가 안 되면 커서를 (0, 0)에 보냈다 돌려놓고 다시 복사 — 설정 창엔 없고 이 파일에서만 켠다
        "controller_copy": false,
        "font_scale": 1.0,
        "result_count": 10,
        "search_status": "securable",
        "rank_by_ingame_rate": true,
        "price_pool": 10,
        "browser_site": "kakao",
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

impl Config {
    pub fn load() -> Config {
        Self::load_from(&path())
    }

    fn load_from(p: &std::path::Path) -> Config {
        let mut data = defaults();
        let file = match std::fs::read_to_string(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Missing,
            Err(e) => {
                crate::log!("config.json을 열지 못해 기본값으로 실행합니다 ({e}) — 이번 실행 동안 파일에 쓰지 않음");
                FileState::Broken
            }
            // 프로그램은 BOM 없이 쓰지만, 메모장으로 고치면 BOM이 붙을 수 있다
            Ok(text) => match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
                Ok(Value::Object(stored)) => {
                    let missing = data.keys().filter(|k| !stored.contains_key(*k)).cloned().collect();
                    for (k, v) in stored {
                        data.insert(k, v);
                    }
                    FileState::Read { missing }
                }
                Ok(_) => {
                    crate::log!("config.json이 설정 형식({{ … }})이 아니라 기본값으로 실행합니다 — 이번 실행 동안 파일에 쓰지 않음");
                    FileState::Broken
                }
                Err(e) => {
                    crate::log!("config.json을 읽지 못해 기본값으로 실행합니다 ({e}) — 이번 실행 동안 파일에 쓰지 않음");
                    FileState::Broken
                }
            },
        };
        Config { data, file }
    }

    pub fn bool(&self, key: &str) -> bool {
        self.data.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn str(&self, key: &str) -> String {
        self.data.get(key).and_then(Value::as_str).unwrap_or("").to_string()
    }

    pub fn f64(&self, key: &str) -> f64 {
        self.data.get(key).and_then(Value::as_f64).unwrap_or(0.0)
    }

    /// 값을 바꾸고 바로 저장한다 (글자 크기, 리그). 들여쓰기 2칸, 한글 그대로.
    /// 못 읽은 파일이면 이번 실행 동안만 쓰고 저장하지 않는다 (사용자가 고치던 파일을 지키려고)
    /// 시험용: 파일에 쓰지 않고 이번 값만 바꾼다
    #[cfg(test)]
    pub fn with(mut self, key: &str, value: Value) -> Config {
        self.data.insert(key.to_string(), value);
        self
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.set_at(&path(), key, value);
    }

    fn set_at(&mut self, p: &std::path::Path, key: &str, value: Value) {
        self.data.insert(key.to_string(), value);
        if self.file == FileState::Broken {
            crate::log!("config.json을 읽지 못한 상태라 '{key}' 변경은 이번 실행 동안만 씁니다 (파일을 고친 뒤 다시 켜 주세요)");
            return;
        }
        if self.save_to(p) {
            self.file = FileState::Read { missing: Vec::new() };
        }
    }

    /// 프로그램을 켤 때 (main): 파일이 없으면 기본값으로 만들고, 새 버전에서 늘어난 키가 빠져 있으면 채워 넣는다.
    /// 못 읽은 파일은 건드리지 않는다
    pub fn prepare(&mut self) -> Prepared {
        self.prepare_at(&path())
    }

    fn prepare_at(&mut self, p: &std::path::Path) -> Prepared {
        let done = match &self.file {
            FileState::Broken => return Prepared::Broken,
            FileState::Read { missing } if missing.is_empty() => return Prepared::Unchanged,
            FileState::Read { missing } => Prepared::Filled(missing.clone()),
            FileState::Missing => Prepared::Created,
        };
        if !self.save_to(p) {
            return Prepared::Failed;
        }
        self.file = FileState::Read { missing: Vec::new() };
        done
    }

    /// 임시 파일에 쓴 뒤 바꿔 끼운다 (쓰다 끊겨도 반쪽 파일이 남지 않게). 썼으면 true
    fn save_to(&self, p: &std::path::Path) -> bool {
        let Ok(text) = serde_json::to_string_pretty(&Value::Object(self.data.clone())) else { return false };
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, p).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(p: &std::path::Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    /// 없으면 기본값으로 만들고, 빠진 키는 채우고(고친 값·모르는 키는 그대로), 깨진 파일은 끝까지 안 쓴다
    #[test]
    fn prepare_and_protect() {
        let dir = std::env::temp_dir().join(format!("poemarket_cfg_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("config.json");
        let _ = std::fs::remove_file(&p);

        // 없음 → 기본값 전체로 만든다
        let mut cfg = Config::load_from(&p);
        assert_eq!(cfg.prepare_at(&p), Prepared::Created);
        assert_eq!(read(&p).as_object().unwrap().len(), defaults().len());
        assert!(!dir.join("config.json.tmp").exists());
        assert_eq!(Config::load_from(&p).prepare_at(&p), Prepared::Unchanged);

        // 예전 버전 파일 (고친 값 + 모르는 키, browser_site 없음) → 빠진 키만 채운다
        std::fs::write(&p, "\u{feff}{\"mouse_button\": \"mouse5\", \"my_note\": 1}").unwrap();
        let mut cfg = Config::load_from(&p);
        match cfg.prepare_at(&p) {
            Prepared::Filled(keys) => assert!(keys.contains(&"browser_site".to_string()) && !keys.contains(&"mouse_button".to_string())),
            other => panic!("{other:?}"),
        }
        let v = read(&p);
        assert_eq!(v["mouse_button"], "mouse5");
        assert_eq!(v["my_note"], 1);
        assert_eq!(v["browser_site"], "kakao");
        cfg.set_at(&p, "font_scale", json!(1.3));
        assert_eq!(read(&p)["font_scale"], 1.3);

        // 깨진 파일 → 켤 때도, 설정을 바꿔도 안 쓴다 (값은 이번 실행 동안 쓴다)
        let broken = "{\"mouse_button\": \"mouse5\" \"font_scale\": 1.2}";
        std::fs::write(&p, broken).unwrap();
        let mut cfg = Config::load_from(&p);
        assert_eq!(cfg.str("mouse_button"), "mouse4");
        assert_eq!(cfg.prepare_at(&p), Prepared::Broken);
        cfg.set_at(&p, "font_scale", json!(1.5));
        assert_eq!(cfg.f64("font_scale"), 1.5);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
