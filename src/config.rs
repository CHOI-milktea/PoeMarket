//! config.json — 실행 폴더의 설정 파일. 없는 키는 기본값을 쓴다.
//! 아직 쓰지 않는 키도 지우지 않는다: 읽은 내용을 통째로 들고 있다가 그대로 저장한다.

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
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(self.data.clone())) {
            let tmp = path().with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, path());
            }
        }
    }
}
