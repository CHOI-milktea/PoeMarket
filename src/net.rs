//! HTTPS 통신 (Windows 내장 TLS) — 거래소 요청 제한 지키기, 교환소·poe.ninja·GitHub 요청.
//!
//! - 모든 요청이 같은 UA: 크롬 UA 안에 앱 이름·버전(PoeMarket/x.y.z)을 끼운 것
//!   (Awakened PoE Trade와 같은 방식 — 브라우저인 척하지 않고 어느 프로그램인지 드러낸다).
//! - 거래소(poe.kakaogames.com): 로그인 정보는 보내지 않는다. 응답 헤더로 배운 요청 제한을 지켜
//!   보내기 전에 스스로 기다린다 — 429를 맞으면 IP가 몇 분씩 막힌다.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub const BASE: &str = "https://poe.kakaogames.com";

/// 시험: 지금 시각을 옮긴다 (지난 캐시를 '지금'처럼 읽어 보려고)
#[cfg(test)]
pub static NOW_SHIFT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

pub fn now() -> f64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    #[cfg(test)]
    let t = t + NOW_SHIFT.load(std::sync::atomic::Ordering::Relaxed) as f64;
    t
}

/// 거래소가 응답하지 않을 때(연결 실패·시간 초과·5xx) 보여 줄 말 — 프로그램 탓으로 보이지 않게
const TRADE_DOWN_MSG: &str = "거래소 응답 없음 — 카카오 거래소 점검·장애이거나 인터넷 연결 문제입니다. 잠시 후 다시 시도해 주세요";
/// 거래소 요청 하나를 기다리는 최대 시간(초). 평소 검색·조회는 1~2초
const TRADE_TIMEOUT: u64 = 5;

#[derive(Debug)]
pub enum NetError {
    /// 쿼리 자체가 거부됨 (400, 예: 등록 형식과 다른 아이템 이름)
    Query(String),
    /// 그 밖의 실패 (사람이 읽을 문장)
    Other(String),
    /// 고른 옵션 중 거래소 옵션과 대조하지 못한 것들 (표시 문구) — 검색하지 않는다
    Unmatched(Vec<String>),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Query(m) | NetError::Other(m) => f.write_str(m),
            NetError::Unmatched(v) => write!(f, "거래소 옵션과 대조하지 못한 옵션: {}", v.join(", ")),
        }
    }
}

/// 응답 하나 (상태 코드 + 필요한 헤더 + 본문)
pub struct Resp {
    pub status: u16,
    pub retry_after: Option<f64>,
    rules: Vec<(String, String)>, // X-Rate-Limit-* 헤더
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn read_resp(r: ureq::Response) -> Resp {
    let status = r.status();
    let retry_after = r.header("Retry-After").and_then(|v| v.trim().parse::<f64>().ok());
    let mut rules = Vec::new();
    for name in r.headers_names() {
        if name.to_ascii_lowercase().starts_with("x-rate-limit-") {
            if let Some(v) = r.header(&name) {
                rules.push((name.to_ascii_lowercase(), v.to_string()));
            }
        }
    }
    let mut body = Vec::new();
    let _ = r.into_reader().take(64 * 1024 * 1024).read_to_end(&mut body);
    Resp { status, retry_after, rules, body }
}

/// 거래소는 검색·조회에 각각 다른 제한을 두므로 나눠서 센다.
fn bucket(path: &str) -> &'static str {
    if path.contains("/search/") {
        "search"
    } else if path.contains("/fetch/") {
        "fetch"
    } else {
        "data"
    }
}

#[derive(Default)]
struct Limits {
    rules: HashMap<&'static str, Vec<(usize, f64)>>, // 통 → [(허용 횟수, 창 길이 초)]
    hits: HashMap<&'static str, Vec<f64>>,           // 통 → 우리가 보낸 시각들
    until: HashMap<&'static str, f64>,               // 통 → 차단 해제 시각
}

/// 응답 헤더로 배운 제한을 지켜, 보내기 전에 스스로 기다린다.
struct RateLimiter {
    inner: Mutex<Limits>,
}

impl RateLimiter {
    const MAX_WAIT: f64 = 30.0; // 이보다 오래 기다려야 하면 그냥 보내고 429 처리에 맡긴다

    fn wait(&self, b: &'static str) {
        loop {
            let delay = {
                let mut l = self.inner.lock().unwrap();
                let t = now();
                let rules = l.rules.get(b).cloned().unwrap_or_default();
                let span = rules.iter().map(|r| r.1).fold(0.0, f64::max);
                let hits: Vec<f64> = l.hits.get(b).map(|h| h.iter().copied().filter(|x| t - x < span).collect()).unwrap_or_default();
                let mut delay = (l.until.get(b).copied().unwrap_or(0.0) - t).max(0.0);
                for (allowed, window) in &rules {
                    let recent: Vec<f64> = hits.iter().copied().filter(|x| t - x < *window).collect();
                    if recent.len() >= *allowed {
                        let oldest = recent.iter().copied().fold(f64::INFINITY, f64::min);
                        delay = delay.max(oldest + window - t);
                    }
                }
                let mut hits = hits;
                if delay <= 0.0 || delay > Self::MAX_WAIT {
                    hits.push(t);
                    l.hits.insert(b, hits);
                    return;
                }
                l.hits.insert(b, hits);
                delay
            };
            std::thread::sleep(Duration::from_secs_f64(delay.min(1.0)));
        }
    }

    fn observe(&self, b: &'static str, resp: &Resp) {
        let header = |n: &str| resp.rules.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        let mut rules = Vec::new();
        for name in header("x-rate-limit-rules").unwrap_or("").split(',') {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let key = format!("x-rate-limit-{}", name.to_ascii_lowercase());
            for part in header(&key).unwrap_or("").split(',') {
                let nums: Vec<&str> = part.split(':').collect();
                if nums.len() >= 2 {
                    if let (Ok(n), Ok(w)) = (nums[0].trim().parse(), nums[1].trim().parse()) {
                        rules.push((n, w));
                    }
                }
            }
        }
        let mut l = self.inner.lock().unwrap();
        if !rules.is_empty() {
            l.rules.insert(b, rules);
        }
        if resp.status == 429 {
            l.until.insert(b, now() + resp.retry_after.unwrap_or(60.0));
        }
    }
}

pub struct Http {
    agent: ureq::Agent,
    limiter: RateLimiter,
    ua: String,
    /// 시험: 통신 대신 응답을 돌려준다 (있으면 실제로는 한 번도 보내지 않는다)
    #[cfg(test)]
    replay: Option<Replay>,
}

/// 시험 재생: (메서드, 주소, 보낸 본문) → (상태 코드, 본문). None이면 '재생 응답 없음' 오류 (통신하지 않는다)
#[cfg(test)]
pub type Replay = Arc<dyn Fn(&str, &str, Option<&Value>) -> Option<(u16, Vec<u8>)> + Send + Sync>;

impl Http {
    pub fn new() -> Result<Http, String> {
        let tls = native_tls::TlsConnector::new().map_err(|e| format!("TLS 준비 실패: {e}"))?;
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .timeout_connect(Duration::from_secs(8))
            .timeout(Duration::from_secs(40))
            .build();
        Ok(Http {
            agent,
            limiter: RateLimiter { inner: Mutex::new(Limits::default()) },
            ua: format!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) PoeMarket/{} Chrome/126.0.0.0 Safari/537.36",
                env!("CARGO_PKG_VERSION")
            ),
            #[cfg(test)]
            replay: None,
        })
    }

    /// 시험: 통신하지 않고 replay가 주는 응답으로 움직이는 Http — 요청을 만들고 응답을 읽는 원래 코드는 그대로 탄다
    #[cfg(test)]
    pub fn replay(f: Replay) -> Http {
        let mut h = Http::new().expect("Http");
        h.replay = Some(f);
        h
    }

    fn send(&self, req: ureq::Request, body: Option<&Value>) -> Result<Resp, NetError> {
        #[cfg(test)]
        if let Some(f) = &self.replay {
            return match f(req.method(), req.url(), body) {
                Some((status, body)) => Ok(Resp { status, retry_after: None, rules: Vec::new(), body }),
                None => Err(NetError::Other(format!("재생 응답 없음 (통신하지 않음): {} {}", req.method(), req.url()))),
            };
        }
        let result = match body {
            Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => req.call(),
        };
        match result {
            Ok(r) => Ok(read_resp(r)),
            Err(ureq::Error::Status(_, r)) => Ok(read_resp(r)),
            Err(e) => Err(NetError::Other(format!("통신 실패: {e}"))),
        }
    }

    fn trade_req(&self, method: &str, path: &str, timeout: u64) -> ureq::Request {
        self.agent
            .request(method, &format!("{BASE}{path}"))
            .timeout(Duration::from_secs(timeout))
            .set("User-Agent", &self.ua)
            .set("Accept", "application/json")
    }

    /// 403/429/400을 사람이 읽을 오류로 바꾼다.
    fn check(resp: Resp) -> Result<Value, NetError> {
        match resp.status {
            403 => Err(NetError::Other("거래소가 요청을 거부했습니다 (403). 잠시 후 다시 시도해 주세요".into())),
            429 => Err(NetError::Other(format!(
                "요청이 너무 잦음(429). {}초 후 다시 시도",
                resp.retry_after.map(|w| format!("{w:.0}")).unwrap_or_else(|| "?".into())
            ))),
            400 => {
                let msg = resp
                    .json()
                    .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
                    .unwrap_or_else(|| "잘못된 검색".into());
                Err(NetError::Query(format!("검색 실패: {msg}")))
            }
            200..=299 => resp.json().ok_or_else(|| NetError::Other("응답을 읽지 못했습니다".into())),
            s => Err(NetError::Other(format!("거래소 응답 오류 ({s})"))),
        }
    }

    /// 거래소 요청 보내기: 연결 실패·시간 초과·5xx면 '거래소 응답 없음'으로 알린다
    fn trade_send(&self, req: ureq::Request, body: Option<&Value>) -> Result<Resp, NetError> {
        match self.send(req, body) {
            Ok(r) if r.status >= 500 => {
                Err(NetError::Other(format!("{TRADE_DOWN_MSG} (응답 {})", r.status)))
            }
            Err(NetError::Other(m)) if m.starts_with("통신 실패") => Err(NetError::Other(TRADE_DOWN_MSG.into())),
            r => r,
        }
    }

    /// 거래소 GET (제한 지킴)
    pub fn trade_get(&self, path: &str) -> Result<Value, NetError> {
        let b = bucket(path);
        self.limiter.wait(b);
        let resp = self.trade_send(self.trade_req("GET", path, TRADE_TIMEOUT), None)?;
        self.limiter.observe(b, &resp);
        Self::check(resp)
    }

    /// 거래소 POST — 상태 코드를 그대로 돌려받는다 (POE2 검색 경로 판별 등, 3b)
    #[allow(dead_code)]
    pub fn trade_post_raw(&self, path: &str, body: &Value) -> Result<Resp, NetError> {
        let b = bucket(path);
        self.limiter.wait(b);
        let resp = self.trade_send(self.trade_req("POST", path, TRADE_TIMEOUT), Some(body))?;
        self.limiter.observe(b, &resp);
        Ok(resp)
    }

    #[allow(dead_code)]
    pub fn checked(resp: Resp) -> Result<Value, NetError> {
        Self::check(resp)
    }

    /// 거래소 밖 (교환소 CDN, poe.ninja, RePoE, 글로벌 static)
    pub fn get(&self, url: &str, timeout: u64) -> Result<Resp, NetError> {
        let req = self
            .agent
            .get(url)
            .timeout(Duration::from_secs(timeout))
            .set("User-Agent", &self.ua)
            .set("Accept", "application/json");
        self.send(req, None)
    }

    /// 파일 내려받기 (업데이트의 GitHub 릴리스 파일 — 저장 서버로 넘겨주는 주소를 따라간다)
    pub fn download(&self, url: &str, timeout: u64) -> Result<Resp, NetError> {
        let req = self
            .agent
            .get(url)
            .timeout(Duration::from_secs(timeout))
            .set("User-Agent", &self.ua)
            .set("Accept", "application/octet-stream");
        self.send(req, None)
    }
}

/// URL 경로·쿼리에 넣을 문자열 인코딩 (`quote(s, safe="")`)
pub fn quote(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
