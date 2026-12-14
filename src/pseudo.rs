//! 거래소 유사(pseudo) 옵션 규칙표 — 어느 옵션이 어느 유사 옵션 합계에 몇 배로 들어가는가.
//! 거래소 정의(stats)에는 유사 옵션 이름만 있고 계산 규칙은 없어서 직접 적는다.
//! 스탯 번호로 적는다 (문구 차이에 흔들리지 않게). 두 게임이 같은 번호를 쓴다.
//! 옵션 구역(명시·고정·제작·분열·인챈트 …)은 가리지 않고 다 더한다. 단 POE2 룬은 뺀다 — 제작대처럼 갈아 끼우는 것이라
//! 룬 옵션(rune.)으로 따로 검색한다 (search.rs pseudo_totals).
//! 맞는지는 실검색으로 확인한다: search.rs의 live_pseudo 시험 (거래소가 계산한 합계와 비교).

/// 유사 옵션 하나: 거래소 id, 이름 (거래소 정의의 한글 문구, 두 게임 같다), 그 합계에 들어가는 (스탯 번호, 배수)
pub struct Rule {
    pub id: &'static str,
    pub text: &'static str,
    /// POE2 거래소에도 있는가 (주문 피해 유사 옵션은 POE1에만 있다)
    pub poe2: bool,
    /// 거래소에 이 유사 옵션이 없어 가중 합계 묶음({"type":"weight"})으로 건다 — parts의 스탯 × 배수의 합.
    /// id는 거래소 id가 아니라 이름표(설정의 방향 기억에만 쓴다)
    pub weighted: bool,
    /// 능력치에서 더 들어가는 것 — 게임마다 배수가 다르다 (POE1 ½: 힘 2당 생명력 1 / POE2 ×2: 힘 1당 생명력 2)
    pub attrs: &'static [&'static str],
    pub parts: &'static [(&'static str, f64)],
}

// 원소 저항 (원소 저항력 총에 들어가는 것)
const FIRE: &str = "stat_3372524247"; // 화염 저항 +#%
const COLD: &str = "stat_4220027924"; // 냉기 저항 +#%
const LIGHT: &str = "stat_1671376347"; // 번개 저항 +#%
const ALL_ELE: &str = "stat_2901986750"; // 모든 원소 저항 +#%
const FIRE_COLD: &str = "stat_2915988346"; // 화염 및 냉기 저항 +#%
const FIRE_LIGHT: &str = "stat_3441501978"; // 화염 및 번개 저항 +#%
const COLD_LIGHT: &str = "stat_4277795662"; // 냉기 및 번개 저항 +#%
const FIRE_CHAOS: &str = "stat_378817135"; // 화염 및 카오스 저항 +#% (원소 쪽만 1배)
const COLD_CHAOS: &str = "stat_3393628375"; // 냉기 및 카오스 저항 +#%
const LIGHT_CHAOS: &str = "stat_3465022881"; // 번개 및 카오스 저항 +#%
// 생명력·마나·에너지 보호막
const LIFE: &str = "stat_3299347043"; // 생명력 최대치 +#
const MANA: &str = "stat_1050105434"; // 마나 최대치 +#
const ES: &str = "stat_3489782002"; // 에너지 보호막 최대치 +#
const LOCAL_ES: &str = "stat_4052037485"; // 에너지 보호막 최대치 +# (방어구 로컬) — 거래소 합계에 들어간다
/// 아이템 자신의 수치를 올리는 로컬 옵션. 합계에는 들어가지만 유사 옵션 줄을 만들 때 줄 수에 안 센다
/// (방어구 '에너지 보호막 최대치 +#'는 이미 속성 줄 '에너지 보호막 N+'로 검색된다 — 2026-12-09 사용자 요청)
pub const LOCAL: &[&str] = &[LOCAL_ES];
/// 들어가는 옵션이 한 줄뿐이어도 유사 줄을 만드는 규칙 (나머지는 두 줄 이상일 때만 — search.rs pseudo_totals).
/// 원소 저항은 한 줄짜리라도 총합으로 찾아야 다른 원소로 나뉜 같은 값어치 매물이 잡힌다 (2026-12-14 사용자 요청)
pub const SINGLE_LINE_OK: &[&str] = &["pseudo.pseudo_total_elemental_resistance"];
// 능력치 (생명력·마나 합계에 — POE1 절반, POE2 두 배)
const STR: &str = "stat_4080418644"; // 힘 +#
const INT: &str = "stat_328541901"; // 지능 +#
const ALL_ATTR: &str = "stat_1379411836"; // 모든 능력치 +#
const STR_DEX: &str = "stat_538848803"; // 힘 및 민첩 +#
const STR_INT: &str = "stat_1535626285"; // 힘 및 지능 +#
const DEX_INT: &str = "stat_2300185227"; // 민첩 및 지능 +#
// 피해
const SPELL_DMG: &str = "stat_2974417149"; // 주문 피해 #% 증가
// 공격 시 원소 피해 추가 (장갑·반지·목걸이·화살통의 전역 옵션 — 무기 자체 옵션은 번호가 달라 안 들어간다).
// 거래소 값은 '#~#'의 평균
const ATK_FIRE: &str = "stat_1573130764"; // 공격 시 화염 피해 #~# 추가
const ATK_COLD: &str = "stat_4067062424"; // 공격 시 냉기 피해 #~# 추가
const ATK_LIGHT: &str = "stat_1754445556"; // 공격 시 번개 피해 #~# 추가

/// 옵션 창에 보여 줄 유사 옵션 (사용자가 고름 — 단일 저항 총·카오스·총 저항·능력치 총·모든 원소 저항력 총은 뺐다, 2026-12-09)
pub const RULES: &[Rule] = &[
    Rule {
        id: "pseudo.pseudo_total_elemental_resistance",
        text: "원소 저항력 총 +#%",
        poe2: true,
        weighted: false,
        attrs: &[],
        parts: &[
            (FIRE, 1.0), (COLD, 1.0), (LIGHT, 1.0),
            (FIRE_COLD, 2.0), (FIRE_LIGHT, 2.0), (COLD_LIGHT, 2.0),
            (FIRE_CHAOS, 1.0), (COLD_CHAOS, 1.0), (LIGHT_CHAOS, 1.0),
            (ALL_ELE, 3.0),
        ],
    },
    // 실검색 (2026-12-09): 생명력 총 = 생명력 + 힘 × 배수, 마나 총 = 마나 + 지능 × 배수
    // (POE1 ½ — 틀린 4개, POE2 스탠다드 ×2 — 틀린 15개가 다 이것으로 맞음)
    Rule { id: "pseudo.pseudo_total_life", text: "생명력 최대치 총 +#", poe2: true, weighted: false, attrs: &[STR, STR_DEX, STR_INT, ALL_ATTR], parts: &[(LIFE, 1.0)] },
    Rule { id: "pseudo.pseudo_total_mana", text: "마나 최대치 총 +#", poe2: true, weighted: false, attrs: &[INT, STR_INT, DEX_INT, ALL_ATTR], parts: &[(MANA, 1.0)] },
    // 실검색: 방어구 로컬 '에너지 보호막 최대치 +#'도 들어간다 (POE1 틀린 10개가 다 이것, POE2 20개 맞음)
    Rule { id: "pseudo.pseudo_total_energy_shield", text: "에너지 보호막 최대치 총 +#", poe2: true, weighted: false, attrs: &[], parts: &[(ES, 1.0), (LOCAL_ES, 1.0)] },
    // 가중 합계 (거래소에 유사 옵션이 없음, 2026-12-13 사용자 요청 — 우선 원소만)
    Rule {
        id: "weight.attack_added_elemental_damage",
        text: "공격 시 원소 피해 추가 총 평균 #",
        poe2: true,
        weighted: true,
        attrs: &[],
        parts: &[(ATK_FIRE, 1.0), (ATK_COLD, 1.0), (ATK_LIGHT, 1.0)],
    },
    Rule { id: "pseudo.pseudo_increased_spell_damage", text: "주문 피해 총 #% 증가", poe2: false, weighted: false, attrs: &[], parts: &[(SPELL_DMG, 1.0)] },
];

impl Rule {
    /// 옵션 창에 적을 줄 ('원소 저항력 총 +87%')
    pub fn label(&self, total: f64) -> String {
        let n = if total == total.trunc() { format!("{}", total as i64) } else { format!("{total}") };
        if total < 0.0 { self.text.replace("+#", &n) } else { self.text.replace('#', &n) }
    }
}

/// 옵션들(스탯 번호 → 값)로 유사 옵션 합계. 하나도 안 들어가면 None. 절반은 내림 (힘 31 → 생명력 15)
pub fn total(rule: &Rule, poe1: bool, stat_value: impl Fn(&str) -> Option<f64>) -> Option<f64> {
    let attr_w = if poe1 { 0.5 } else { 2.0 };
    let mut sum: Option<f64> = None;
    for (stat, w) in rule.parts.iter().copied().chain(rule.attrs.iter().map(|s| (*s, attr_w))) {
        if let Some(v) = stat_value(stat) {
            *sum.get_or_insert(0.0) += v * w;
        }
    }
    sum.map(f64::floor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals() {
        // 쌍보석 반지: 화염 및 번개 14 (고정) + 화염 31 + 냉기 38 → 원소 총 14×2 + 31 + 38 = 97
        let vals = [(FIRE_LIGHT, 14.0), (FIRE, 31.0), (COLD, 38.0), ("stat_2923486259", 22.0)];
        let get = |s: &str| vals.iter().find(|v| v.0 == s).map(|v| v.1);
        let rule = |id: &str| RULES.iter().find(|r| r.id.ends_with(id)).unwrap();
        assert_eq!(total(rule("total_elemental_resistance"), true, get), Some(97.0)); // 카오스 저항은 안 들어간다
        assert_eq!(total(rule("total_life"), true, get), None); // 들어가는 옵션이 없으면 줄을 안 만든다
        // POE1 실검색에서 틀렸던 매물: 마노 목걸이 생명력 112 + 힘 및 지능 16 → 120, 청금석 목걸이 마나 61 + 지능 28 → 75
        let agate = [(LIFE, 112.0), (STR_INT, 16.0)];
        let get = |s: &str| agate.iter().find(|v| v.0 == s).map(|v| v.1);
        assert_eq!(total(rule("total_life"), true, get), Some(120.0));
        assert_eq!(total(rule("total_life"), false, get), Some(144.0)); // POE2는 ×2: 112 + 16×2
        let lapis = [(MANA, 61.0), (INT, 28.0)];
        assert_eq!(total(rule("total_mana"), true, |s| lapis.iter().find(|v| v.0 == s).map(|v| v.1)), Some(75.0));
        // 방어구 로컬 에너지 보호막도 들어간다
        assert_eq!(total(rule("total_energy_shield"), true, |s| (s == LOCAL_ES).then_some(80.0)), Some(80.0));
        // POE2 스탠다드 실검색에서 틀렸던 매물: 에메랄드 반지 생명력 84 + (모든 능력치 13 + 힘 5)×2 = 120
        let ring = [(LIFE, 84.0), (ALL_ATTR, 13.0), (STR, 5.0)];
        assert_eq!(total(rule("total_life"), false, |s| ring.iter().find(|v| v.0 == s).map(|v| v.1)), Some(120.0));
        assert_eq!(rule("total_elemental_resistance").label(97.0), "원소 저항력 총 +97%");
        assert_eq!(rule("total_elemental_resistance").label(-10.0), "원소 저항력 총 -10%");
    }
}
