//! 파서가 찾는 클립보드 문구 (아이템 종류·희귀도 머리말, 타락 같은 표시, 무기·방어 속성 이름 …).
//!
//! 기본값은 코드에 적어 둔 문구이고, 게임 데이터(ClientStrings 표)를 읽으면
//! 게임이 실제로 쓰는 문구를 **더한다** — 빼지는 않는다. 그래서 전에 잡히던 것은 그대로 잡히고,
//! 게임 원문이 다른 것만 새로 잡힌다 (예: 거울 반사된 아이템 표시는 '거울 반사됨'이 아니라 '복제',
//! POE2 경로석의 등급 줄은 '지도 등급'이 아니라 '경로석 등급').

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use crate::statdesc::strip_markup;
use crate::watcher::Game;

#[derive(Clone, Debug, PartialEq)]
pub struct Labels {
    /// 옵션이 아닌 표시 줄 (타락·복제·분할됨 …)
    pub flags: Vec<String>,
    /// 타락 표시 ('두 번 타락'도 타락이다)
    pub corrupted: Vec<String>,
    /// 두 번 타락 표시
    pub twice_corrupted: Vec<String>,
    /// 부여된 젬 표시 ('부여된')
    pub imbued: Vec<String>,
    /// 미확인 표시 줄
    pub unidentified: Vec<String>,
    /// 착용할 수 없는 아이템의 안내 줄 — 이름보다 먼저, 자기 구역으로 나온다
    pub cannot_use: Vec<String>,
    /// 부여된 젬의 보조 효과 줄 틀 ('1레벨 {0} 보조 효과 적용') — 거래소 '부여된' 구역 옵션
    pub built_in_support: Vec<String>,
    /// '아이템 레벨:' (용병 소환장은 '용병 레벨:')
    pub item_level: Vec<String>,
    /// '중첩 개수:' (화폐 묶음 '15/40')
    pub stack_size: Vec<String>,
    /// 삿된 고유의 이름 앞말 ('삿된 우두머리의 울부짖음' — 게임 문구 '삿된 {0}'). 거래소는 앞말 없는 이름 + 삿된 필터
    pub mutated_name: Vec<String>,
    /// 삿된/바알 고유 속성 머리말 ('{ 삿된 고유 속성 — … }', POE2 '{ 바알 고유 속성 }')
    pub mutated_mod: Vec<String>,
    /// 흔적 아이템의 베이스 앞말 ('흔적 바알 버클러' — 게임 문구 '흔적 {0}'). 거래소는 앞말 없는 베이스 + 흔적 필터
    pub vestigial_base: Vec<String>,
    /// 흔적 고정 속성 머리말 ('{ 흔적 고정 속성 — … }')
    pub vestigial_mod: Vec<String>,
    /// 인챈트 머리말 (POE1 '속성 부여 인챈트', POE2 '향상') — 이 말로 끝나는 머리말 아래는 인챈트 구역
    pub enchant_header: Vec<String>,
    pub map_tier: Vec<String>,
    pub merc_build: Vec<String>,
    pub sockets: Vec<String>,
    pub quality: Vec<String>,
    pub requirements: Vec<String>,
    /// 젬 레벨 '레벨:'
    pub gem_level: Vec<String>,
    /// 퀄리티 있는 젬 이름 앞 '상급 '
    pub superior: Vec<String>,
    /// '{ 고정 속성 부여 }' 머리말의 낱말
    pub implicit: Vec<String>,
    /// 고정 속성 구획을 알아보는 머리말 시작 ('{ 고정 속성 부여')
    pub implicit_tag: Vec<String>,
    /// '{ 분열된 … }' 머리말의 낱말
    pub fractured: Vec<String>,
    /// '{ 접두어 속성 부여 … }' / '{ 접미어 속성 부여 … }' 머리말의 낱말 (접두어·접미어 수를 센다 — 빈 자리 검색)
    pub prefix: Vec<String>,
    pub suffix: Vec<String>,
    /// 무기 수치 줄 이름
    pub phys: Vec<String>,
    pub ele: Vec<String>,
    pub ele_each: Vec<String>,
    pub chaos: Vec<String>,
    pub aps: Vec<String>,
    /// 방어 수치 줄 이름 (방어도·회피·에너지 보호막)
    pub armour: Vec<String>,
    pub evasion: Vec<String>,
    pub energy_shield: Vec<String>,
    /// POE2 셉터 등의 정신력 속성 줄 이름
    pub spirit: Vec<String>,
    /// 아이템이 가진 속성(로컬 옵션 판단용) — 검색 쪽이 이 낱말로 본다
    pub props: Vec<String>,
    /// 아이템 종류 한글 이름 → 게임 데이터의 영어 id (client.rs ItemClasses). 없으면 비어 있다
    pub item_classes: HashMap<String, String>,
}

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

impl Default for Labels {
    fn default() -> Labels {
        Labels {
            flags: v(&["타락", "Corrupted", "두 번 타락", "거울 반사됨", "분할됨", "변성", "부여된"]),
            corrupted: v(&["타락", "Corrupted", "두 번 타락"]),
            twice_corrupted: v(&["두 번 타락"]),
            imbued: v(&["부여된", "Imbued"]),
            unidentified: v(&["미확인", "Unidentified"]),
            cannot_use: v(&["아이템 착용 불가. 아이템 효과 미적용", "You cannot use this item. Its stats will be ignored"]),
            built_in_support: v(&["1레벨 {0} 보조 효과 적용"]),
            item_level: v(&["아이템 레벨:", "Item Level:", "용병 레벨:"]),
            stack_size: v(&["중첩 개수:", "Stack Size:"]),
            mutated_name: v(&["삿된", "Foulborn"]),
            mutated_mod: v(&["삿된 고유 속성", "바알 고유 속성", "Foulborn"]),
            vestigial_base: v(&["흔적"]),
            vestigial_mod: v(&["흔적 고정 속성"]),
            enchant_header: v(&["속성 부여 인챈트", "향상", "Enchant"]),
            map_tier: v(&["지도 등급:"]),
            merc_build: v(&["빌드:"]),
            sockets: v(&["홈:", "소켓:", "Sockets:"]),
            quality: v(&["퀄리티"]),
            requirements: v(&["요구사항"]),
            gem_level: v(&["레벨:"]),
            superior: v(&["상급 "]),
            implicit: v(&["고정 속성", "Implicit"]),
            implicit_tag: v(&["{ 고정 속성 부여"]),
            fractured: v(&["분열", "Fractured"]),
            prefix: v(&["접두어", "Prefix"]),
            suffix: v(&["접미어", "Suffix"]),
            phys: v(&["물리 피해"]),
            ele: v(&["원소 피해"]),
            ele_each: v(&["화염 피해", "냉기 피해", "번개 피해"]),
            chaos: v(&["카오스 피해"]),
            aps: v(&["초당 공격 횟수"]),
            armour: v(&["방어도"]),
            evasion: v(&["회피"]),
            energy_shield: v(&["에너지 보호막"]),
            spirit: v(&["정신력"]),
            props: v(&[
                "방어도", "회피", "에너지 보호막", "초당 공격 횟수", "물리 피해", "무기 범위", "치명타 확률",
                "치명타 명중 확률", "재장전 시간", "막기 확률",
            ]),
            item_classes: HashMap::new(),
        }
    }
}

/// 게임 데이터에서 가져올 ClientStrings id (client.rs가 이것만 골라 캐시에 둔다)
pub const CLIENT_IDS: [&str; 43] = [
    "ItemPopupCannotUseItem",
    "ItemPopupCorrupted",
    "ItemPopupDoubleCorrupted",
    "ItemPopupImbued",
    "ItemDisplayBuiltInSupport",
    "ItemPopupMirrored",
    "ItemPopupSplit",
    "ItemPopupAlternateGemItem",
    "ItemPopupUnidentified",
    "ItemDisplayStringItemLevel",
    "MercenaryLevel",
    "ItemDisplayMapTier",
    "MercenaryBuild",
    "ItemDisplayStringSockets",
    "Quality",
    "ItemPopupRequirements",
    "Level",
    "QualityItem",
    "ModDescriptionLineImplicit",
    "ModDescriptionLineFractured",
    "ItemDisplayWeaponPhysicalDamage",
    "ItemDisplayWeaponElementalDamage",
    "ItemDisplayWeaponFireDamage",
    "ItemDisplayWeaponColdDamage",
    "ItemDisplayWeaponLightningDamage",
    "ItemDisplayWeaponChaosDamage",
    "ItemDisplayWeaponAttacksPerSecond",
    "ItemDisplayWeaponCriticalStrikeChance",
    "ItemDisplayWeaponRange",
    "ItemDisplayWeaponReloadTime",
    "ItemDisplayShieldBlockChance",
    "ItemDisplayArmourArmour",
    "ItemDisplayArmourEvasionRating",
    "ItemDisplayArmourEnergyShield",
    "ItemDisplaySpiritValue",
    "ItemDisplayStringRarity",
    "ItemDisplayStackSize",
    "MutatedUniqueName",
    "ModDescriptionLineBrequelMutated",
    "ModDescriptionLineVaalUnique",
    "DivergentItem",
    "ModDescriptionLineDivergentImplicit",
    "ModDescriptionLineEnchantmentImplicit",
];

impl Labels {
    /// 부여된 젬의 보조 효과 줄인지 ('1레벨 무기력 보조 효과 적용')
    pub fn is_built_in_support(&self, line: &str) -> bool {
        self.built_in_support.iter().any(|t| {
            let (pre, post) = t.split_once("{0}").unwrap_or((t, ""));
            line.len() > pre.len() + post.len() && line.starts_with(pre) && line.ends_with(post)
        })
    }

    /// 기본값에 게임 원문을 더한다. `cs`: ClientStrings id → 문구
    pub fn with_client(cs: &HashMap<String, String>) -> Labels {
        let mut l = Labels::default();
        // 표시 '[A|B]'를 걷고, '{0}' 같은 자리표시가 있으면 그 앞까지만 (머리말 낱말), 끝 ':' 앞까지
        let get = |id: &str| -> Option<String> {
            let s = strip_markup(cs.get(id)?);
            let s = s.split('{').next().unwrap_or("");
            let s = s.split(':').next().unwrap_or("").trim_end_matches(['(', ' ']);
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_string())
        };
        let add = |list: &mut Vec<String>, s: String| {
            if !list.contains(&s) {
                list.push(s);
            }
        };
        for id in ["ItemPopupCorrupted", "ItemPopupDoubleCorrupted", "ItemPopupImbued", "ItemPopupMirrored", "ItemPopupSplit", "ItemPopupAlternateGemItem", "ItemPopupUnidentified"] {
            if let Some(s) = get(id) {
                add(&mut l.flags, s);
            }
        }
        for id in ["ItemPopupCorrupted", "ItemPopupDoubleCorrupted"] {
            if let Some(s) = get(id) {
                add(&mut l.corrupted, s);
            }
        }
        if let Some(s) = get("ItemPopupDoubleCorrupted") {
            add(&mut l.twice_corrupted, s);
        }
        if let Some(s) = get("ItemPopupImbued") {
            add(&mut l.imbued, s);
        }
        // 틀은 자리표시까지 통째로 ('1레벨 {0} 보조 효과 적용')
        if let Some(t) = cs.get("ItemDisplayBuiltInSupport").map(|t| strip_markup(t).trim().to_string()).filter(|t| t.contains("{0}")) {
            add(&mut l.built_in_support, t);
        }
        // (문구 id, 담을 목록, 끝에 ':'를 붙이나) — 목록 하나에 문구 여럿이 들어가기도 해서 고르는 함수로
        type Pick = fn(&mut Labels) -> &mut Vec<String>;
        let table: [(&str, Pick, bool); 29] = [
            ("ItemPopupCannotUseItem", |l| &mut l.cannot_use, false),
            ("ItemDisplayStringItemLevel", |l| &mut l.item_level, true),
            ("ItemDisplayStackSize", |l| &mut l.stack_size, true),
            ("MutatedUniqueName", |l| &mut l.mutated_name, false),
            ("ModDescriptionLineBrequelMutated", |l| &mut l.mutated_mod, false),
            ("ModDescriptionLineVaalUnique", |l| &mut l.mutated_mod, false),
            ("DivergentItem", |l| &mut l.vestigial_base, false),
            ("ModDescriptionLineDivergentImplicit", |l| &mut l.vestigial_mod, false),
            ("ModDescriptionLineEnchantmentImplicit", |l| &mut l.enchant_header, false),
            ("MercenaryLevel", |l| &mut l.item_level, true),
            ("ItemDisplayMapTier", |l| &mut l.map_tier, true),
            ("MercenaryBuild", |l| &mut l.merc_build, true),
            ("ItemDisplayStringSockets", |l| &mut l.sockets, true),
            ("Level", |l| &mut l.gem_level, true),
            ("Quality", |l| &mut l.quality, false),
            ("ItemPopupRequirements", |l| &mut l.requirements, false),
            ("ModDescriptionLineImplicit", |l| &mut l.implicit, false),
            ("ModDescriptionLineFractured", |l| &mut l.fractured, false),
            ("ItemDisplayWeaponPhysicalDamage", |l| &mut l.phys, false),
            ("ItemDisplayWeaponElementalDamage", |l| &mut l.ele, false),
            ("ItemDisplayWeaponFireDamage", |l| &mut l.ele_each, false),
            ("ItemDisplayWeaponColdDamage", |l| &mut l.ele_each, false),
            ("ItemDisplayWeaponLightningDamage", |l| &mut l.ele_each, false),
            ("ItemDisplayWeaponChaosDamage", |l| &mut l.chaos, false),
            ("ItemDisplayWeaponAttacksPerSecond", |l| &mut l.aps, false),
            ("ItemDisplayArmourArmour", |l| &mut l.armour, false),
            ("ItemDisplayArmourEvasionRating", |l| &mut l.evasion, false),
            ("ItemDisplayArmourEnergyShield", |l| &mut l.energy_shield, false),
            ("ItemDisplaySpiritValue", |l| &mut l.spirit, false),
        ];
        for (id, pick, colon) in table {
            if let Some(s) = get(id) {
                add(pick(&mut l), if colon { format!("{s}:") } else { s });
            }
        }
        if let Some(s) = get("ModDescriptionLineImplicit") {
            add(&mut l.implicit_tag, format!("{{ {s}"));
        }
        // '상급 {0}' → '상급 ' (뒤 공백까지)
        if let Some(s) = cs.get("QualityItem").map(|s| strip_markup(s)) {
            if let Some(head) = s.split("{0}").next().filter(|h| !h.trim().is_empty()) {
                add(&mut l.superior, head.to_string());
            }
        }
        for id in [
            "ItemDisplayArmourArmour",
            "ItemDisplayArmourEvasionRating",
            "ItemDisplayArmourEnergyShield",
            "ItemDisplayWeaponAttacksPerSecond",
            "ItemDisplayWeaponPhysicalDamage",
            "ItemDisplayWeaponRange",
            "ItemDisplayWeaponCriticalStrikeChance",
            "ItemDisplayWeaponReloadTime",
            "ItemDisplayShieldBlockChance",
        ] {
            if let Some(s) = get(id) {
                add(&mut l.props, s);
            }
        }
        l
    }

    /// 기본값과 다른 점 (비교 시험·로그용): [(항목, 더해진 문구)]
    pub fn added(&self) -> Vec<(&'static str, String)> {
        let d = Labels::default();
        let mut out = Vec::new();
        let pairs: [(&'static str, &Vec<String>, &Vec<String>); 23] = [
            ("flags", &self.flags, &d.flags),
            ("corrupted", &self.corrupted, &d.corrupted),
            ("item_level", &self.item_level, &d.item_level),
            ("map_tier", &self.map_tier, &d.map_tier),
            ("merc_build", &self.merc_build, &d.merc_build),
            ("sockets", &self.sockets, &d.sockets),
            ("quality", &self.quality, &d.quality),
            ("requirements", &self.requirements, &d.requirements),
            ("gem_level", &self.gem_level, &d.gem_level),
            ("superior", &self.superior, &d.superior),
            ("implicit", &self.implicit, &d.implicit),
            ("implicit_tag", &self.implicit_tag, &d.implicit_tag),
            ("fractured", &self.fractured, &d.fractured),
            ("phys", &self.phys, &d.phys),
            ("ele", &self.ele, &d.ele),
            ("ele_each", &self.ele_each, &d.ele_each),
            ("chaos", &self.chaos, &d.chaos),
            ("aps", &self.aps, &d.aps),
            ("armour", &self.armour, &d.armour),
            ("evasion", &self.evasion, &d.evasion),
            ("energy_shield", &self.energy_shield, &d.energy_shield),
            ("spirit", &self.spirit, &d.spirit),
            ("props", &self.props, &d.props),
        ];
        for (name, now, base) in pairs {
            for s in now.iter().filter(|s| !base.contains(s)) {
                out.push((name, s.clone()));
            }
        }
        out
    }
}

fn slot() -> &'static RwLock<HashMap<Game, Arc<Labels>>> {
    static S: OnceLock<RwLock<HashMap<Game, Arc<Labels>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn install(game: Game, l: Labels) {
    if let Ok(mut m) = slot().write() {
        m.insert(game, Arc::new(l));
    }
}

/// 지금 쓸 문구 (게임 데이터를 아직 못 읽었으면 기본값)
pub fn get(game: Game) -> Arc<Labels> {
    slot().read().ok().and_then(|m| m.get(&game).cloned()).unwrap_or_else(|| Arc::new(Labels::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_strings_are_added() {
        let cs: HashMap<String, String> = [
            ("ItemPopupMirrored", "[Mirrored|복제]"),
            ("ItemPopupCorrupted", "[Corrupted|타락]"),
            ("ItemDisplayMapTier", "경로석 등급"),
            ("QualityItem", "상급 {0}"),
            ("ModDescriptionLineFractured", "분열된 {0}"),
            ("ItemDisplayWeaponRange", "무기 범위: {0}미터"),
            ("ItemDisplayWeaponCriticalStrikeChance", "[Critical|치명타 명중] 확률"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let l = Labels::with_client(&cs);
        let added = l.added();
        assert!(added.contains(&("flags", "복제".into())));
        assert!(added.contains(&("map_tier", "경로석 등급:".into())));
        assert!(added.contains(&("fractured", "분열된".into())));
        // 이미 있던 것(타락·상급·무기 범위·치명타 명중 확률)은 더하지 않는다
        assert!(!added.iter().any(|(_, s)| s == "타락" || s == "상급 " || s == "무기 범위" || s == "치명타 명중 확률"));
    }
}
