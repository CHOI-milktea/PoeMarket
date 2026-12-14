//! 한국어 클라이언트의 Ctrl+C 아이템 텍스트 파서.
//!
//! 클립보드 포맷: '--------' 줄로 구분된 섹션들.
//! 첫 섹션 = 아이템 종류 / 희귀도 / 이름 줄(1~2줄).
//!
//! 정규식 라이브러리 없이 문자열 처리로 구현했다. 각 함수 주석에 그 규칙을 정규식으로
//! 적어 둔다 — 무엇을 잡는지 한눈에 보이게.

use std::collections::BTreeSet;

use crate::labels::Labels;
use crate::watcher::Game;

const SEPARATOR: &str = "--------";

/// 영문 클라이언트 대비: 희귀도 값을 한국어로 정규화
fn rarity_ko(value: &str) -> &str {
    match value {
        "Unique" => "고유",
        "Rare" => "희귀",
        "Magic" => "마법",
        "Normal" => "일반",
        "Currency" => "화폐",
        "Gem" => "젬",
        "Divination Card" => "점술 카드",
        "Quest" => "퀘스트",
        other => other,
    }
}

/// 아이템 설명문 (옵션이 아님)
const FLAVOR_TAIL: [&str; 3] = ["습니다.", "십시오.", "합니다."];
// 옵션이 아닌 표시 줄(타락 …)·속성 라벨 같은 클립보드 문구는 labels.rs (게임 데이터 문구를 더한다)

#[allow(dead_code)] // sections 등 일부는 아직 쓰지 않는다
#[derive(Debug, Clone)]
pub struct ParsedItem {
    pub game: Game,
    pub rarity: String,
    pub item_class: String,
    /// 고유/희귀: 아이템 이름, 그 외: 표시 이름
    pub name: String,
    /// 두 번째 이름 줄 (있을 때만)
    pub base_type: String,
    pub gem_level: Option<u32>,
    pub gem_quality: Option<u32>,
    pub item_level: Option<u32>,
    /// 화폐 묶음 개수 ('중첩 개수: 15/40' → 15)
    pub stack: Option<u32>,
    /// 삿된 고유 (POE1) / 바알 고유 속성이 붙은 고유 (POE2) — 거래소 '삿된 아이템'·'함양된 바알 고유' 필터
    pub mutated: bool,
    /// 부여된 젬 — 거래소 '부여된 젬' 필터
    pub imbued: bool,
    /// 흔적 아이템 ('흔적 바알 버클러', '{ 흔적 고정 속성 }') — 거래소 '흔적' 필터
    pub vestigial: bool,
    /// 검색 옵션 창에서 기본으로 체크할 옵션 문구 (삿된/바알 고유 속성 · 흔적 고정 속성 · 부여된 보조) —
    /// 이 아이템만의 값을 정하는 옵션이라 빼고 찾으면 다른 물건 값이 나온다
    pub marked: Vec<String>,
    pub map_tier: Option<u32>,
    /// 옵션 후보 줄 (섹션별로 묶음). 거래소 스탯 사전과 대조해 고정 속성만 걸러냄
    pub mod_groups: Vec<Vec<String>>,
    /// 고정 속성 부여 (한 블록 = 한 항목, 여러 줄이면 줄바꿈으로 잇는다)
    pub implicit_mods: Vec<String>,
    /// 분열된 속성 부여
    pub fractured_mods: Vec<String>,
    /// 인챈트 (제단·미궁 등)
    pub enchant_mods: Vec<String>,
    /// 꼬리표가 붙은 옵션 (꼬리표, 줄): '마나 최대치 +75 (rune)' → ("rune", "마나 최대치 +75").
    /// 꼬리표는 거래소 옵션 구역 이름과 같은 영어 낱말이다 (rune·crafted …). 인챈트·고정·분열 꼬리표는
    /// 위의 각 목록으로 간다. 거래소에 없는 꼬리표인지는 검색 쪽이 사전으로 가린다.
    pub tagged_mods: Vec<(String, String)>,
    /// 어디에도 담기지 않은 줄 (속성 줄 포함). 검색 쪽이 거래소 사전·문구 틀로 가린다:
    /// '스킬 부여: …' / 머리말 없는 복사의 일반 옵션 / 분류 못 한 옵션 / 그 밖(버림)
    pub loose_lines: Vec<String>,
    /// '{ … 속성 부여 }' 머리말이 있는 복사인가 (있으면 일반 옵션은 모두 머리말 아래에 있다)
    pub has_headers: bool,
    /// 접두어/접미어 단위로 묶은 일반 옵션 (한 접두어가 두 줄을 주기도 한다)
    pub explicit_groups: Vec<Vec<String>>,
    /// 용병 소환장: '빌드: 역학술사'의 값
    pub merc_build: String,
    /// 용병 소환장: 스킬 이름과 보조 줄('상위 효과 범위 증가 (등급: 3)'), 나온 순서대로
    /// 앞 수는 구획 번호 — 한 구획(스킬 하나와 그 보조들)이 거래소의 '용병 그룹' 하나다
    pub merc_mods: Vec<(usize, String)>,
    /// 예: 'G-G-G-B R-R'
    pub sockets: String,
    /// 가장 길게 연결된 홈 수
    pub max_links: usize,
    /// 가진 속성 라벨 (방어도/회피/초당 공격 횟수 …)
    pub prop_labels: BTreeSet<String>,
    /// 무기 수치 (DPS 계산용)
    pub phys: Option<(f64, f64)>,
    pub ele: Vec<(f64, f64)>,
    /// ele와 같은 차례로, 그 범위가 어느 원소인지 (0 화염 · 1 냉기 · 2 번개). 문구에서 알 수 없으면 None —
    /// POE2는 원소마다 줄이 따로라 알 수 있고, POE1은 '원소 피해: 10-20, 30-40' 한 줄이라 `dps_info`가
    /// 옵션 줄('냉기 피해 10~20 추가')과 맞춰 본다
    pub ele_kind: Vec<Option<u8>>,
    pub chaos: Option<(f64, f64)>,
    pub aps: Option<f64>,
    /// 방어 수치 (아이템에 적힌 그대로 — 지금 퀄리티 기준)
    pub armour: Option<f64>,
    pub evasion: Option<f64>,
    pub energy_shield: Option<f64>,
    /// POE2 셉터 등 '정신력: 169' — 베이스와 정신력 옵션이 다 반영된 값
    pub spirit: Option<f64>,
    /// 위에서 따로 읽지 않은 속성 줄 (이름, 처음 나오는 수, 수 뒤 단위 '%' 또는 '') — 경로석 '무리 규모: +9% (augmented)' 같은 보상 합계
    pub other_props: Vec<(String, f64, &'static str)>,
    pub quality: u32,
    pub corrupted: bool,
    /// 머리말로 센 접두어·접미어 수 (분열 포함). 머리말 없는 복사면 0 — has_headers로 가린다
    pub prefixes: usize,
    pub suffixes: usize,
    /// 두 번 타락 (corrupted도 참)
    pub twice_corrupted: bool,
    /// 복사된 원문 그대로
    pub raw: String,
    pub sections: Vec<Vec<String>>,
}

#[allow(dead_code)]
impl ParsedItem {
    pub fn search_label(&self) -> &str {
        if self.name.is_empty() { &self.base_type } else { &self.name }
    }
}

#[derive(Debug, PartialEq)]
pub struct Unsupported;

/// 클립보드 글이 아이템 텍스트로 보이는가 (복사 직후 거르는 기준).
/// 파서와 기준이 같아야 한다 — 여기서 막히면 파서까지 가지도 못하고 조용히 버려진다
/// (희귀도 줄이 없는 신규 아이템 '살덩이'가 그렇게 안 됐었다).
pub fn looks_like_item(text: &str) -> bool {
    ["희귀도:", "Rarity:", "아이템 종류:", "Item Class:"].iter().any(|k| text.contains(k))
}

// ---------------- 문자열 도우미 ----------------

/// `label, sep, value = line.partition(":")`
fn partition_colon(line: &str) -> Option<(&str, &str)> {
    line.split_once(':')
}

/// `re.sub(r"\s*[—-]\s*변경이 불가능한 값$", "", s)` — 줄표가 있을 때만 떼어 낸다.
fn strip_immutable(s: &str) -> String {
    const TAIL: &str = "변경이 불가능한 값";
    if let Some(head) = s.strip_suffix(TAIL) {
        let head = head.trim_end();
        if let Some(h) = head.strip_suffix('—').or_else(|| head.strip_suffix('-')) {
            return h.trim_end().to_string();
        }
    }
    s.to_string()
}

/// `re.match(r"^[^:]{1,20}:", s)` — '아이템 레벨: 83', '요구사항:' 같은 속성 줄
pub(crate) fn is_prop_line(s: &str) -> bool {
    match s.chars().position(|c| c == ':') {
        Some(n) => (1..=20).contains(&n),
        None => false,
    }
}

/// 맨 앞 ASCII 숫자들 → 정수
fn leading_u32(s: &str) -> Option<u32> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// `re.match(r"(?:접두어1|접두어2):\s*(\d+)", line)`
fn prefixed_u32<S: AsRef<str>>(line: &str, prefixes: &[S]) -> Option<u32> {
    prefixes
        .iter()
        .find_map(|p| line.strip_prefix(p.as_ref()))
        .and_then(|rest| leading_u32(rest.trim_start()))
}

/// 위치 i에서 `\d+(?:\.\d+)?`를 읽는다 → (값, 끝 위치)
fn number_at(s: &str, i: usize) -> Option<(f64, usize)> {
    let b = s.as_bytes();
    let mut j = i;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    if j == i {
        return None;
    }
    if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
        j += 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
    }
    s[i..j].parse().ok().map(|v| (v, j))
}

/// `re.search(r"(\d+(?:\.\d+)?)", s)` — 처음 나오는 수
fn first_number(s: &str) -> Option<f64> {
    (0..s.len()).find_map(|i| if s.is_char_boundary(i) { number_at(s, i).map(|(v, _)| v) } else { None })
}

/// `re.search(r"(\d+(?:\.\d+)?)\s*-\s*(\d+(?:\.\d+)?)", s)` — 처음 나오는 '최소-최대'
fn first_range(s: &str) -> Option<(f64, f64)> {
    let b = s.as_bytes();
    for i in 0..b.len() {
        if !b[i].is_ascii_digit() {
            continue;
        }
        let Some((lo, mut j)) = number_at(s, i) else { continue };
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j >= b.len() || b[j] != b'-' {
            continue;
        }
        j += 1;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if let Some((hi, _)) = number_at(s, j) {
            return Some((lo, hi));
        }
    }
    None
}

/// 글에서 원소 알아보기: 꼬리표 '(fire)'·'(cold)'·'(lightning)' 또는 줄 이름 '화염 피해'… → 0 화염 · 1 냉기 · 2 번개
fn element_of(s: &str) -> Option<u8> {
    const NAMES: [[&str; 2]; 3] = [["fire", "화염"], ["cold", "냉기"], ["lightning", "번개"]];
    NAMES.iter().position(|n| n.iter().any(|w| s.contains(w))).map(|i| i as u8)
}

/// 쉼표로 나뉜 여러 범위 ('1-2, 3-4')
fn ranges(value: &str) -> Vec<(f64, f64)> {
    value.split(',').filter_map(first_range).collect()
}

/// 옵션 섹션에서 옵션으로 볼 만한 줄만 추림
fn mod_lines(sec: &[String], l: &Labels) -> Vec<String> {
    let mut out = Vec::new();
    for line in sec {
        let s = line.trim();
        if s.is_empty() || s.starts_with('{') || s.starts_with('(') {
            continue; // 속성 부여 헤더 / 부연 설명
        }
        let s = strip_immutable(s);
        if is_prop_line(&s) || FLAVOR_TAIL.iter().any(|t| s.ends_with(t)) || l.flags.contains(&s) {
            continue;
        }
        out.push(s);
    }
    out
}

/// 줄 끝의 영어 꼬리표 → (앞부분, 꼬리표): '마나 최대치 +75 (rune)' → ("마나 최대치 +75", "rune").
/// '번개 피해: 1-34 (lightning)'처럼 구역이 아닌 꼬리표도 돌려준다 (부르는 쪽이 가린다).
/// 부연 설명 줄('(추가된 … 않습니다) (enchant)')은 None.
fn section_tail(s: &str) -> Option<(&str, &str)> {
    let body = s.strip_suffix(')')?;
    let open = body.rfind('(')?;
    let tag = &body[open + 1..];
    if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let head = body[..open].trim_end();
    if head.is_empty() || head.starts_with('(') {
        return None;
    }
    Some((head, tag))
}

fn split_sections(text: &str) -> Vec<Vec<String>> {
    let mut sections: Vec<Vec<String>> = vec![Vec::new()];
    for line in text.replace('\r', "").split('\n') {
        if line.trim() == SEPARATOR {
            sections.push(Vec::new());
        } else {
            sections.last_mut().unwrap().push(line.trim_end().to_string());
        }
    }
    sections
        .into_iter()
        .map(|sec| sec.into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>())
        .filter(|sec| !sec.is_empty())
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Implicit,
    Fractured,
    Explicit,
    Enchant,
}

/// '{ 삿된 고유 속성 — 생명력 }' → '삿된 고유 속성' (머리말의 이름 부분)
fn header_core(s: &str) -> &str {
    let inner = s.trim().trim_start_matches('{').trim_end_matches('}');
    inner.split(" — ").next().unwrap_or(inner).trim()
}

// ---------------- 파서 ----------------

pub fn parse(text: &str, game: Game) -> Result<ParsedItem, Unsupported> {
    parse_with(text, game, &crate::labels::get(game))
}

/// 문구 목록을 정해서 파싱 (비교 시험에서 기본 문구와 게임 데이터 문구를 맞대어 본다)
pub fn parse_with(text: &str, game: Game, l: &Labels) -> Result<ParsedItem, Unsupported> {
    let has = |list: &[String], s: &str| list.iter().any(|x| x == s);
    let sections = split_sections(text);
    if sections.is_empty() {
        return Err(Unsupported);
    }
    let mut item = ParsedItem {
        game,
        rarity: String::new(),
        item_class: String::new(),
        name: String::new(),
        base_type: String::new(),
        gem_level: None,
        gem_quality: None,
        item_level: None,
        stack: None,
        mutated: false,
        imbued: false,
        vestigial: false,
        marked: Vec::new(),
        map_tier: None,
        mod_groups: Vec::new(),
        implicit_mods: Vec::new(),
        fractured_mods: Vec::new(),
        prefixes: 0,
        suffixes: 0,
        enchant_mods: Vec::new(),
        tagged_mods: Vec::new(),
        loose_lines: Vec::new(),
        has_headers: false,
        explicit_groups: Vec::new(),
        merc_build: String::new(),
        merc_mods: Vec::new(),
        sockets: String::new(),
        max_links: 0,
        prop_labels: BTreeSet::new(),
        phys: None,
        ele: Vec::new(),
        ele_kind: Vec::new(),
        chaos: None,
        aps: None,
        armour: None,
        evasion: None,
        energy_shield: None,
        spirit: None,
        other_props: Vec::new(),
        quality: 0,
        corrupted: false,
        twice_corrupted: false,
        raw: text.to_string(),
        sections: Vec::new(),
    };

    let mut name_lines: Vec<String> = Vec::new();
    for line in &sections[0] {
        match partition_colon(line) {
            // 라벨 변형 허용: '아이템 종류'/'Item Class', '희귀도'/'아이템 희귀도'/'Rarity'/'Item Rarity'
            Some((label, value)) if label.trim().ends_with("종류") || label.trim() == "Item Class" => {
                item.item_class = value.trim().to_string();
            }
            Some((label, value))
                if label.trim().ends_with("희귀도") || matches!(label.trim(), "Rarity" | "Item Rarity") =>
            {
                item.rarity = rarity_ko(value.trim()).to_string();
            }
            _ => name_lines.push(line.trim().to_string()),
        }
    }

    // 리그마다 희귀도 줄이 없는 새 아이템이 나온다 (3.27 살덩이: '아이템 종류: 살덩이' 다음에
    // 바로 이름). '아이템 종류'가 있으면 아이템으로 받아들이고 희귀도는 빈 값으로 둔다.
    if item.rarity.is_empty() && item.item_class.is_empty() {
        return Err(Unsupported);
    }

    if let Some(first) = name_lines.first() {
        item.name = first.clone();
    }
    if let Some(second) = name_lines.get(1) {
        item.base_type = second.clone();
    }

    // 삿된 고유: 이름 앞말을 떼고(거래소는 원래 이름으로 색인) 표시만 남긴다
    if item.rarity == "고유" {
        let rest = l.mutated_name.iter().find_map(|p| item.name.strip_prefix(p.as_str()).filter(|r| r.starts_with(' ')));
        if let Some(rest) = rest {
            item.name = rest.trim_start().to_string();
            item.mutated = true;
        }
    }

    // 흔적 아이템: 베이스 앞말을 떼고(거래소는 원래 베이스로 색인) 표시만 남긴다.
    // 베이스 줄이 없는 일반 아이템은 이름 줄이 곧 베이스
    let strip_vestigial = |s: &str| l.vestigial_base.iter().find_map(|p| s.strip_prefix(p.as_str()).filter(|r| r.starts_with(' '))).map(|r| r.trim_start().to_string());
    if let Some(b) = strip_vestigial(&item.base_type) {
        item.base_type = b;
        item.vestigial = true;
    } else if item.base_type.is_empty() && matches!(item.rarity.as_str(), "일반" | "") {
        if let Some(b) = strip_vestigial(&item.name) {
            item.name = b;
            item.vestigial = true;
        }
    }

    // 젬은 퀄리티가 있으면 이름 앞에 '상급 '이 붙음 → 검색용으로 제거
    if item.rarity == "젬" {
        if let Some(rest) = l.superior.iter().find_map(|p| item.name.strip_prefix(p.as_str())) {
            item.name = rest.to_string();
        }
    }

    // 지도 티어: 베이스 이름 '지도 (16등급)', POE2 1.0 '경로석 (1등급)'
    for line in &name_lines {
        let mut rest = line.as_str();
        while let Some((pos, open)) = ["지도 (", "경로석 ("].iter().filter_map(|p| rest.find(p).map(|i| (i, p.len()))).min() {
            rest = &rest[pos + open..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() && rest[digits.len()..].starts_with("등급)") {
                item.map_tier = digits.parse().ok();
                break;
            }
        }
    }

    let body = &sections[1..];
    for sec in body {
        for line in sec {
            if has(&l.imbued, line.trim()) {
                item.imbued = true;
            }
            if has(&l.twice_corrupted, line.trim()) {
                item.twice_corrupted = true;
            }
            if has(&l.corrupted, line.trim()) {
                item.corrupted = true;
            }
            // 묶음 개수 '15/40' (천 단위 쉼표가 붙기도 한다)
            if let Some(rest) = l.stack_size.iter().find_map(|p| line.strip_prefix(p.as_str())) {
                let n: String = rest.trim_start().chars().take_while(|c| *c != '/').filter(|c| c.is_ascii_digit()).collect();
                item.stack = n.parse().ok();
            }
            // 용병 소환장은 아이템 레벨 대신 '용병 레벨' — 거래소에서는 아이템 레벨로 찾는다
            if let Some(v) = prefixed_u32(line, &l.item_level) {
                item.item_level = Some(v);
            }
            // POE2 경로석은 '경로석 등급:'
            if let Some(v) = prefixed_u32(line, &l.map_tier) {
                if item.map_tier.is_none() {
                    item.map_tier = Some(v);
                }
            }
        }
    }

    // 용병 소환장: '빌드:' 구획 다음 구획마다 스킬 이름 한 줄과 보조 젬 줄들, 끝에 설명문
    let build = |s: &str| l.merc_build.iter().find_map(|p| s.strip_prefix(p.as_str())).map(str::to_string);
    if let Some(bi) = body.iter().position(|sec| sec.iter().any(|x| build(x).is_some())) {
        if let Some(v) = body[bi].iter().find_map(|x| build(x)) {
            item.merc_build = v.trim().to_string();
        }
        // mod_lines는 쓰지 않는다 — 보조 줄의 '(등급: 3)' 콜론 때문에 속성 줄로 보고 버린다.
        // 설명문 구획에서 멈춘다 (그 뒤엔 '메모: ~b/o 10 chaos' 같은 가격 메모가 붙는다)
        for (group, sec) in body[bi + 1..].iter().enumerate() {
            if sec.iter().any(|x| FLAVOR_TAIL.iter().any(|t| x.trim().ends_with(t))) {
                break;
            }
            for line in sec {
                let s = line.trim();
                let support = s.ends_with(')') && s.contains("(등급:");
                if s.is_empty() || s.starts_with('(') || has(&l.flags, s) || (s.contains(':') && !support) {
                    continue;
                }
                item.merc_mods.push((group, s.to_string()));
            }
        }
    }

    // 옵션 후보: '{ 고정 속성 부여 }' 표기가 있으면 그 섹션만, 없으면 모든 옵션 섹션
    let tagged: Vec<&Vec<String>> =
        body.iter().filter(|sec| sec.iter().any(|x| l.implicit_tag.iter().any(|t| x.starts_with(t.as_str())))).collect();
    let candidates: Vec<&Vec<String>> = if tagged.is_empty() { body.iter().collect() } else { tagged };
    for sec in candidates {
        let lines = mod_lines(sec, l);
        if !lines.is_empty() {
            item.mod_groups.push(lines);
        }
    }

    // 모든 줄을 한 번씩 판정한다 (아는 표시만 골라 담으면 모르는 표시가 붙은 줄이 조용히 사라진다 —
    // POE2 룬 줄이 그랬다):
    // - '{ ... 속성 부여 ... }' 머리말 아래 → 그 종류(고정/분열/일반). 한 블록의 줄들은 한 옵션으로 묶는다 —
    //   거래소 사전도 여러 줄짜리 옵션을 줄바꿈으로 이어 한 항목으로 갖고 있어서, 줄마다 따로 담으면 못 찾는다.
    // - 줄 끝 영어 꼬리표 '(enchant)'·'(rune)'·'(crafted)' … → 그 구역 (머리말보다 꼬리표가 우선)
    // - 나머지 → loose_lines (검색 쪽이 가린다)
    item.has_headers = body.iter().flatten().any(|x| x.trim().starts_with('{'));
    // 삿된/바알 고유 속성 머리말이 있으면 그 표시 (POE2는 이름에 앞말이 없다)
    if body.iter().flatten().any(|x| x.trim().starts_with('{') && l.mutated_mod.iter().any(|m| x.contains(m.as_str()))) {
        item.mutated = true;
    }
    if body.iter().flatten().any(|x| x.trim().starts_with('{') && l.vestigial_mod.iter().any(|m| x.contains(m.as_str()))) {
        item.vestigial = true;
    }
    let merc = !item.merc_build.is_empty(); // 용병 소환장 구획은 위에서 따로 읽었다
    for sec in body {
        let mut kind: Option<Kind> = None;
        // 지금 머리말이 삿된/바알 고유 속성·흔적 고정 속성이다 → 그 아래 옵션을 기본 체크로
        let mut mark = false;
        let mut group: Vec<String> = Vec::new();
        let flush = |kind: Option<Kind>, mark: bool, group: &mut Vec<String>, item: &mut ParsedItem| {
            if !group.is_empty() {
                let joined = group.join("\n");
                match kind {
                    Some(Kind::Explicit) => item.explicit_groups.push(group.clone()),
                    Some(Kind::Implicit) => item.implicit_mods.push(joined.clone()),
                    Some(Kind::Fractured) => item.fractured_mods.push(joined.clone()),
                    Some(Kind::Enchant) => item.enchant_mods.push(joined.clone()),
                    None => {}
                }
                if mark && kind.is_some() {
                    item.marked.extend(group.iter().cloned());
                    item.marked.push(joined);
                }
            }
            group.clear();
        };
        for line in sec {
            let s = line.trim();
            if s.is_empty() || s.starts_with('(') {
                continue; // 부연 설명
            }
            if s.starts_with('{') {
                flush(kind, mark, &mut group, &mut item);
                let core = header_core(s);
                if l.prefix.iter().any(|w| core.contains(w.as_str())) {
                    item.prefixes += 1;
                } else if l.suffix.iter().any(|w| core.contains(w.as_str())) {
                    item.suffixes += 1;
                }
                mark = l.mutated_mod.iter().chain(&l.vestigial_mod).any(|m| core.starts_with(m.as_str()));
                // 고급 설명 복사에서 '{ }' 머리말은 언제나 옵션 하나의 머리말이다 — 머리말이 있다는 것
                // 자체가 옵션이라는 표시. 그 안의 말은 종류만 가른다: 고정·분열이 아니면 모두 일반 옵션.
                // ('속성'이 들어 있는지로 거르면 지도의 '{ 희귀만 (등급: 1) }'처럼 낱말이 다른 머리말을 놓친다)
                kind = Some(if l.implicit.iter().any(|w| s.contains(w.as_str())) {
                    Kind::Implicit
                } else if l.enchant_header.iter().any(|w| core.ends_with(w.as_str())) {
                    // POE2 '{ 타락 향상 }'·'{ 향상 }', POE1 '{ 속성 부여 인챈트 }'
                    Kind::Enchant
                } else if l.fractured.iter().any(|w| s.contains(w.as_str())) {
                    Kind::Fractured
                } else {
                    Kind::Explicit
                });
                continue;
            }
            if let Some((head, tag)) = section_tail(s) {
                let head = strip_immutable(head);
                if mark && matches!(tag, "enchant" | "implicit") {
                    item.marked.push(head.clone());
                }
                match tag {
                    "enchant" => item.enchant_mods.push(head),
                    "implicit" => item.implicit_mods.push(head),
                    "fractured" => item.fractured_mods.push(head),
                    // '번개 피해: 1-34 (lightning)' 같은 속성 줄은 꼬리표가 구역이 아니다
                    _ if is_prop_line(&head) => {
                        item.loose_lines.push(strip_immutable(s));
                        continue;
                    }
                    _ => item.tagged_mods.push((tag.to_string(), head)),
                }
                continue;
            }
            // '{ }' 블록 안은 전부 옵션 문구다. 속성 줄 검사(is_prop_line)를 하면
            // '5초마다 번갈아 적용:'처럼 콜론으로 끝나는 첫 줄이 통째로 사라진다.
            let cleaned = strip_immutable(s);
            if cleaned.is_empty() || has(&l.flags, &cleaned) {
                continue;
            }
            if kind.is_some() {
                group.push(cleaned);
            } else if l.is_built_in_support(&cleaned) {
                // 부여된 젬의 보조 효과 → 거래소 '부여된' 구역. 그 젬의 값을 정하니 기본 체크
                item.marked.push(cleaned.clone());
                item.tagged_mods.push(("imbued".to_string(), cleaned));
            } else if !merc && !FLAVOR_TAIL.iter().any(|t| cleaned.ends_with(t)) {
                item.loose_lines.push(cleaned);
            }
        }
        flush(kind, mark, &mut group, &mut item);
    }

    // 소켓: '소켓: B-G-R R-R' → 가장 긴 연결 수
    for sec in body {
        for line in sec {
            let s = line.trim();
            let rest = l.sockets.iter().find_map(|p| s.strip_prefix(p.as_str()));
            if let Some(rest) = rest.map(str::trim).filter(|r| !r.is_empty()) {
                item.sockets = rest.to_string();
                item.max_links = rest.split_whitespace().map(|g| g.split('-').count()).max().unwrap_or(0);
            }
        }
    }

    // 무기 수치: DPS 계산에 쓸 피해 범위와 공격 속도
    for sec in body {
        for line in sec {
            let Some((label, value)) = partition_colon(line) else { continue };
            let (label, value) = (label.trim(), value.trim());
            match label {
                x if has(&l.phys, x) => item.phys = ranges(value).first().copied(),
                x if has(&l.ele, x) => {
                    // POE1: 한 줄에 모아서
                    item.ele.clear();
                    item.ele_kind.clear();
                    for part in value.split(',') {
                        if let Some(r) = first_range(part) {
                            item.ele.push(r);
                            item.ele_kind.push(element_of(part));
                        }
                    }
                }
                x if has(&l.ele_each, x) => {
                    // POE2: 속성마다 ('번개 피해: 1-34 (lightning)')
                    for part in value.split(',') {
                        if let Some(r) = first_range(part) {
                            item.ele.push(r);
                            item.ele_kind.push(element_of(part).or_else(|| element_of(x)));
                        }
                    }
                }
                x if has(&l.chaos, x) => item.chaos = ranges(value).first().copied(),
                x if has(&l.aps, x) => {
                    if let Some(v) = first_number(value) {
                        item.aps = Some(v);
                    }
                }
                // '방어도: 795 (augmented)' — 처음 나오는 수
                x if has(&l.armour, x) => item.armour = first_number(value),
                x if has(&l.evasion, x) => item.evasion = first_number(value),
                x if has(&l.energy_shield, x) => item.energy_shield = first_number(value),
                x if has(&l.spirit, x) => item.spirit = first_number(value),
                x if has(&l.quality, x) => {
                    // re.search(r"(\d+)")
                    let digits: String = value
                        .chars()
                        .skip_while(|c| !c.is_ascii_digit())
                        .take_while(|c| c.is_ascii_digit())
                        .collect();
                    if let Ok(v) = digits.parse() {
                        item.quality = v;
                    }
                }
                _ => {
                    if let Some(v) = first_number(value) {
                        // 처음 나오는 수 바로 뒤가 %인가 ('+9% (augmented)' → %, '5' → 없음)
                        let after = value.trim_start_matches(|c: char| !c.is_ascii_digit());
                        let after = after.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',');
                        let unit = if after.starts_with('%') { "%" } else { "" };
                        item.other_props.push((label.to_string(), v, unit));
                    }
                }
            }
        }
    }

    // 아이템이 가진 속성 (무기인지, 어떤 방어 수치를 갖는지 → 로컬 옵션 판단에 사용)
    for sec in body {
        for line in sec {
            if let Some((label, _)) = line.split_once(':') {
                let label = label.trim();
                if has(&l.props, label) {
                    item.prop_labels.insert(label.to_string());
                }
            }
        }
    }

    // 젬 레벨/퀄리티는 속성 섹션(요구사항 섹션 제외)에서 추출
    if item.rarity == "젬" {
        for sec in body {
            if sec.iter().any(|x| l.requirements.iter().any(|r| x.starts_with(r.as_str()))) {
                continue;
            }
            for line in sec {
                if item.gem_level.is_none() {
                    item.gem_level = prefixed_u32(line, &l.gem_level);
                }
                // re.match(r"퀄리티:\s*\+(\d+)%")
                if item.gem_quality.is_none() {
                    let q = l.quality.iter().find_map(|p| line.strip_prefix(p.as_str()).and_then(|r| r.strip_prefix(':')));
                    if let Some(rest) = q.map(str::trim_start) {
                        if let Some(rest) = rest.strip_prefix('+') {
                            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                            if !digits.is_empty() && rest[digits.len()..].starts_with('%') {
                                item.gem_quality = digits.parse().ok();
                            }
                        }
                    }
                }
            }
            if item.gem_level.is_some() {
                break;
            }
        }
    }

    item.sections = sections;
    Ok(item)
}

// ---------------- DPS ----------------

/// 무기 DPS. q20_* 는 퀄리티를 20으로 올렸을 때의 값 (타락이면 계산하지 않음).
/// 퀄리티는 물리 피해를 증폭(곱연산)하므로 원소·카오스 피해에는 영향이 없다.
#[derive(Debug, Clone, PartialEq)]
pub struct DpsInfo {
    pub pdps: f64,
    pub edps: f64,
    pub cdps: f64,
    /// 원소별 DPS (화염, 냉기, 번개) — 합은 edps
    pub ele_each: [f64; 3],
    pub dps: f64,
    pub q20_pdps: Option<f64>,
    pub q20_dps: Option<f64>,
    pub aps: f64,
}

#[allow(dead_code)]
impl DpsInfo {
    /// 타격당 평균 피해 (물리+원소+카오스, 20퀄 환산). 거래소 '피해' 필터와 같은 기준.
    pub fn hit(&self) -> f64 {
        let dps = self.q20_dps.unwrap_or(self.dps);
        if self.aps > 0.0 { dps / self.aps } else { 0.0 }
    }
    pub fn phys_hit(&self) -> f64 {
        let pdps = self.q20_pdps.unwrap_or(self.pdps);
        if self.aps > 0.0 { pdps / self.aps } else { 0.0 }
    }
    pub fn ele_hit(&self) -> f64 {
        if self.aps > 0.0 { self.edps / self.aps } else { 0.0 }
    }
    pub fn chaos_hit(&self) -> f64 {
        if self.aps > 0.0 { self.cdps / self.aps } else { 0.0 }
    }
}

fn avg(r: (f64, f64)) -> f64 {
    (r.0 + r.1) / 2.0
}

/// 원소 피해 범위마다 원소 (0 화염 · 1 냉기 · 2 번개). 문구에 적혀 있으면 그대로(POE2), 없으면(POE1 '원소 피해: 10-20, 30-40')
/// 무기의 로컬 옵션 '화염 피해 10~20 추가'를 원소마다 더한 범위와 맞춘다 (고정·제작 옵션이 겹쳐도 더하면 표시값과 같다).
/// 그래도 못 맞춘 범위는 남은 원소 중 옵션이 있는 원소(숫자만 안 맞는 경우 — 다른 데서 더 붙었을 때)부터,
/// 그다음 게임이 적는 차례(화염 → 냉기 → 번개)로 붙인다
fn ele_kinds(item: &ParsedItem) -> Vec<u8> {
    let mut sums: [Option<(f64, f64)>; 3] = [None; 3];
    for line in item.sections.iter().flatten() {
        let mut s = crate::search::strip_ranges(line.trim());
        // 꼬리표 ' (crafted)'·' (implicit)' … 떼기
        if let Some(open) = s.rfind(" (").filter(|&i| s.ends_with(')') && s[i + 2..s.len() - 1].bytes().all(|b| b.is_ascii_alphabetic())) {
            s.truncate(open);
        }
        let Some(rest) = s.strip_suffix(" 추가") else { continue };
        for (k, name) in ["화염 피해 ", "냉기 피해 ", "번개 피해 "].iter().enumerate() {
            let Some(nums) = rest.strip_prefix(name) else { continue };
            let Some((a, b)) = nums.split_once('~') else { continue };
            if let (Ok(a), Ok(b)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
                let (x, y) = sums[k].unwrap_or((0.0, 0.0));
                sums[k] = Some((x + a, y + b));
            }
        }
    }
    let mut used = [false; 3];
    let mut out: Vec<Option<u8>> = item.ele_kind.iter().copied().chain(std::iter::repeat(None)).take(item.ele.len()).collect();
    for k in out.iter().flatten() {
        used[*k as usize] = true;
    }
    // 옵션 합과 같은 범위
    for (i, r) in item.ele.iter().enumerate() {
        if out[i].is_none() {
            if let Some(k) = (0..3).find(|&k| !used[k] && sums[k] == Some(*r)) {
                out[i] = Some(k as u8);
                used[k] = true;
            }
        }
    }
    // 남은 것: 옵션이 있는 원소 먼저, 그다음 게임 차례대로
    out.into_iter()
        .map(|k| {
            k.unwrap_or_else(|| {
                let k = (0..3).find(|&k| !used[k] && sums[k].is_some()).or_else(|| (0..3).find(|&k| !used[k])).unwrap_or(0);
                used[k] = true;
                k as u8
            })
        })
        .collect()
}

/// 무기면 DPS를 계산한다. 무기가 아니면 None.
pub fn dps_info(item: &ParsedItem) -> Option<DpsInfo> {
    let aps = item.aps.filter(|a| *a > 0.0)?;
    if !item.prop_labels.contains("초당 공격 횟수") {
        return None;
    }
    let pdps = item.phys.map(avg).unwrap_or(0.0) * aps;
    let edps = item.ele.iter().copied().map(avg).sum::<f64>() * aps;
    let cdps = item.chaos.map(avg).unwrap_or(0.0) * aps;
    let mut ele_each = [0.0; 3];
    for (r, k) in item.ele.iter().zip(ele_kinds(item)) {
        ele_each[k as usize] += avg(*r) * aps;
    }
    let mut info = DpsInfo { pdps, edps, cdps, ele_each, dps: pdps + edps + cdps, q20_pdps: None, q20_dps: None, aps };
    if pdps > 0.0 && item.quality < 20 && !item.corrupted {
        let q = pdps * 1.20 / (1.0 + item.quality as f64 / 100.0);
        info.q20_pdps = Some(q);
        info.q20_dps = Some(q + edps + cdps);
    }
    Some(info)
}

/// 로그·확인용 한 줄 요약
pub fn summary(item: &ParsedItem) -> String {
    let mut s = format!(
        "[{}] {}{} · 종류 {}",
        if item.rarity.is_empty() { "희귀도 없음" } else { &item.rarity },
        item.name,
        if item.base_type.is_empty() { String::new() } else { format!(" / {}", item.base_type) },
        item.item_class
    );
    if let Some(l) = item.item_level {
        s += &format!(" · 아이템 레벨 {l}");
    }
    if let Some(t) = item.map_tier {
        s += &format!(" · {t}등급");
    }
    if let Some(l) = item.gem_level {
        s += &format!(" · 젬 레벨 {l}");
    }
    let n = item.implicit_mods.len() + item.explicit_groups.len() + item.fractured_mods.len();
    if n > 0 {
        s += &format!(" · 옵션 {n}개");
    }
    if item.max_links >= 5 {
        s += &format!(" · {}링크", item.max_links);
    }
    if item.corrupted {
        s += " · 타락";
    }
    if let Some(d) = dps_info(item) {
        s += &format!(" · DPS {:.1} (물리 {:.1}) · 타격당 {:.1}", d.q20_dps.unwrap_or(d.dps), d.q20_pdps.unwrap_or(d.pdps), d.hit());
    }
    s
}

#[cfg(test)]
mod tests;
