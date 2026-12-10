//! config.json — 실행 폴더의 설정 파일. 없는 키는 기본값을 쓴다.
//! 아직 쓰지 않는 키도 지우지 않는다: 읽은 내용을 통째로 들고 있다가 그대로 저장한다.
//! 파일이 없으면 처음 켤 때 기본값으로 만든다 — 손으로 고칠 설정(mouse_button 등)이 처음부터 보이게
//! ('config.json이 자동 생성 안 된다' 제보, 2026-12-10. 전에는 설정을 처음 바꿀 때에야 생겼다)

use serde_json::{json, Map, Value};

use crate::util::app_dir;

pub struct Config {
    data: Map<String, Value>,
}

fn path() -> std::path::PathBuf {
    app_dir().join("config.json")
}

fn defaults() -> Map<String, Value> {
    let v = json!({
        "mouse_button": "mouse4",
        "exit_with_game": false,
        "startup_notification": true,
        "update_check": true,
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
        let mut data = defaults();
        if let Ok(text) = std::fs::read_to_string(path()) {
            // 프로그램은 BOM 없이 쓰지만, 메모장으로 고치면 BOM이 붙을 수 있다
            let text = text.trim_start_matches('\u{feff}');
            match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(stored)) => {
                    for (k, v) in stored {
                        data.insert(k, v);
                    }
                }
                _ => crate::log!("config.json을 읽지 못해 기본값으로 실행합니다 (파일은 건드리지 않음)"),
            }
        }
        Config { data }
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
    pub fn set(&mut self, key: &str, value: Value) {
        self.data.insert(key.to_string(), value);
        self.save_to(&path());
    }

    /// 프로그램을 켤 때 (main): config.json이 없으면 지금 값(= 기본값)으로 만든다. 있으면(못 읽는 파일이어도) 그대로 둔다.
    /// 만들었으면 true
    pub fn create_if_missing(&self) -> bool {
        self.create_if_missing_at(&path())
    }

    fn create_if_missing_at(&self, p: &std::path::Path) -> bool {
        if p.exists() {
            return false;
        }
        self.save_to(p)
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

    /// 없으면 기본값으로 만들고, 있으면(고친 값·깨진 파일) 건드리지 않는다
    #[test]
    fn create_if_missing() {
        let dir = std::env::temp_dir().join(format!("poemarket_cfg_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("config.json");
        let _ = std::fs::remove_file(&p);
        let cfg = Config { data: defaults() };
        assert!(cfg.create_if_missing_at(&p));
        let made: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(made["mouse_button"], "mouse4");
        assert_eq!(made.as_object().unwrap().len(), defaults().len());
        assert!(!dir.join("config.json.tmp").exists());
        std::fs::write(&p, "{\"mouse_button\": \"mouse5\"}").unwrap();
        assert!(!cfg.create_if_missing_at(&p));
        assert!(std::fs::read_to_string(&p).unwrap().contains("mouse5"));
        std::fs::write(&p, "깨진 파일").unwrap();
        assert!(!cfg.create_if_missing_at(&p));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "깨진 파일");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
