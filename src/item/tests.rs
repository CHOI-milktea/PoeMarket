//! 아이템 파서 사례 (실제 게임 복사 원문 → 기대값).
//! 거래소 쪽 사례(이름↔메타데이터 단어 대조, poe.ninja 문서 읽기)는 3단계에서 옮긴다.

use super::*;
use crate::watcher::Game::{Poe1, Poe2};

const UNIQUE: &str = "아이템 종류: 장화
희귀도: 고유
칠흑의 발걸음
전령 부츠
--------
퀄리티: +20% (증강)
에너지 보호막: 63 (증강)
--------
요구사항:
레벨: 69
--------
소켓: G-G-G-B
--------
아이템 레벨: 85
--------
이동 속도 12% 증가
";

const CURRENCY: &str = "아이템 종류: 화폐
희귀도: 화폐
신성한 오브
--------
개수: 3/10
--------
장인의 오브를 사용해 아이템에 부여된 속성의 수치를 무작위로 변경합니다
";

const GEM: &str = "아이템 종류: 스킬 젬
희귀도: 젬
상급 분노
--------
정조준, 스펠, 오라
레벨: 20 (최대)
퀄리티: +20% (증강)
--------
요구사항:
레벨: 66
--------
타락
";

const RARE: &str = "아이템 종류: 장갑
희귀도: 희귀
파멸 손아귀
사슬 장갑
--------
방어도: 143
--------
요구사항:
레벨: 60
--------
아이템 레벨: 83
--------
+45 최대 생명력
화염 저항 +32%
";

const MAGIC: &str = "아이템 종류: 반지
희귀도: 마법
민첩의 산호 반지
--------
아이템 레벨: 40
";

const MAP_PLAIN: &str = "아이템 종류: 지도
아이템 희귀도: 희귀
야만적인 명문
지도 (16등급)
--------
아이템 수량: +43% (증강)
--------
아이템 레벨: 83
--------
지도에 바란의 시타델 등장
아이템 수량 값의 20%만큼 바란이 떨어뜨리는 보상의 수량 증가
--------
플레이어가 취약성 저주에 걸림
--------
전용 지도 장치에서 이 아이템을 사용해 이 등급 이하의 지도 안으로 이동할 수 있습니다.
";

const POE2_CROSSBOW: &str = r#"아이템 종류: 쇠뇌
아이템 희귀도: 희귀
골렘 중심부
튼튼한 석궁
--------
물리 피해: 27-50 (augmented)
번개 피해: 1-34 (lightning)
치명타 명중 확률: 7.07% (augmented)
초당 공격 횟수: 1.55
재장전 시간: 0.75
--------
아이템 레벨: 24
--------
{ 접두어 속성 부여 "타닥대는" (등급: 8) — 피해, 원소, 번개, 공격 }
번개 피해 1(1-3)~34(31-43) 추가
"#;

const CLUSTER_JEWEL: &str = r#"아이템 종류: 주얼
아이템 희귀도: 희귀
천공인 반짝임
중형 스킬 군 주얼
--------
아이템 레벨: 83
--------
패시브 스킬 6개 추가 (enchant)
(추가된 패시브 스킬은 다른 주얼의 반경 내에 있는 것으로 간주되지 않습니다) (enchant)
(추가된 모든 패시브 스킬은 따로 언급이 없을 시 소형으로 취급합니다) (enchant)
주얼 슬롯 패시브 스킬 1개 추가 (enchant)
추가된 소형 패시브 스킬 효과: 비-피해 상태 이상 효과 10% 증가 (enchant)
(주요 스킬, 숙련, 핵심노드, 주얼 슬롯이 아닌 "패시브 스킬"은 소형으로 나타납니다) (enchant)
--------
{ 접미어 속성 부여 "- 하늘" (등급: 2) — 능력치 }
추가되는 소형 패시브 스킬이 모든 능력치 +3 부여
"#;

const MOD_COLON: &str = r#"아이템 종류: 투구
아이템 희귀도: 희귀
시험용
죄인 삼각모
--------
아이템 레벨: 84
--------
{ 접두어 속성 부여 "시험용" (등급: 1) }
5초마다 번갈아 적용:
명중으로 받는 피해 15% 증폭
받는 지속 피해 15% 증폭
"#;

const MAP_ANNOTATED: &str = r#"아이템 종류: 지도
아이템 희귀도: 희귀
야만적인 명문
지도 (16등급)
--------
아이템 수량: +43% (augmented)
--------
아이템 레벨: 83
--------
{ 고정 속성 부여 }
지도에 바란의 시타델 등장
아이템 수량 값의 20%만큼 바란이 떨어뜨리는 보상의 수량 증가 — 변경이 불가능한 값
--------
{ 접미어 속성 부여 "- 취약성" (등급: 1) — 시전, 저주 }
플레이어가 취약성 저주에 걸림
(취약성은 받는 물리 피해를 15% 증가시키는 사술입니다.)
--------
전용 지도 장치에서 이 아이템을 사용할 수 있습니다.
"#;

const MAP_MAGIC: &str = "아이템 종류: 지도
아이템 희귀도: 마법
반향하는 지도 (9등급)
--------
아이템 레벨: 80
";

const UNIQUE_FOUL: &str = "아이템 종류: 투구
아이템 희귀도: 고유
삿된 우두머리의 울부짖음
죄인 삼각모
--------
회피: 752 (augmented)
--------
아이템 레벨: 76
--------
{ 고유 속성 부여 — 원소, 냉기, 저항 }
냉기 저항 +23(20-30)%
{ 삿된 고유 속성 — 생명력 }
스킬의 생명력 점유 효율 32% 증가
";

const VISCERA: &str = "아이템 종류: 살덩이
상위 사이렌의 촉수
--------
하지
--------
아이템 레벨: 71
--------
{ 고정 속성 부여 }
냉각의 최대 효과 +5%
--------
마을이나 은신처에 있는 버들가지 제웅으로 가져가서 부착하십시오.
";

/// 한 고정 속성 블록에 서로 다른 옵션 두 줄 (검색 조건이 빠지기 쉬운 사례)
const VISCERA_CRAB: &str = "아이템 종류: 살덩이
왕게의 집게
--------
상지
--------
아이템 레벨: 83
--------
{ 고정 속성 부여 }
물리 피해의 4(4-5)%를 추가 냉기 피해로 획득
물리 피해의 4(4-5)%를 추가 번개 피해로 획득
--------
마을이나 은신처에 있는 버들가지 제웅으로 가져가서 부착하십시오.
";

const NOT_AN_ITEM: &str = "오늘 저녁 뭐 먹지
--------
치킨
";

const POE2_PREFIXED: &str = "아이템 종류: 화폐
아이템 희귀도: 화폐
엑잘티드 오브
--------
개수: 5/20
";

fn p(text: &str, game: Game) -> ParsedItem {
    parse(text, game).expect("아이템으로 읽혀야 한다")
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn unique() {
    let u = p(UNIQUE, Poe1);
    assert_eq!((u.rarity.as_str(), u.name.as_str(), u.base_type.as_str()), ("고유", "칠흑의 발걸음", "전령 부츠"));
    assert_eq!(u.item_level, Some(85));
    assert!(u.gem_level.is_none() && !u.corrupted);
    assert_eq!(u.sockets, "G-G-G-B");
}

#[test]
fn currency() {
    let c = p(CURRENCY, Poe1);
    assert_eq!((c.rarity.as_str(), c.name.as_str(), c.base_type.as_str()), ("화폐", "신성한 오브", ""));
    assert_eq!(c.search_label(), "신성한 오브");
}

#[test]
fn gem() {
    let g = p(GEM, Poe1);
    assert_eq!(g.rarity, "젬");
    assert_eq!(g.name, "분노"); // '상급 ' 제거
    assert_eq!((g.gem_level, g.gem_quality, g.corrupted), (Some(20), Some(20), true));
}

#[test]
fn rare() {
    // 희귀는 베이스로 검색하므로 제목도 베이스여야 함
    let r = p(RARE, Poe2);
    assert_eq!((r.rarity.as_str(), r.base_type.as_str(), r.game), ("희귀", "사슬 장갑", Poe2));
    assert_eq!(r.search_label(), "파멸 손아귀");
    assert_eq!(r.item_level, Some(83));
}

#[test]
fn magic() {
    let m = p(MAGIC, Poe1);
    assert_eq!((m.rarity.as_str(), m.name.as_str(), m.base_type.as_str()), ("마법", "민첩의 산호 반지", ""));
    assert_eq!(m.item_level, Some(40));
}

#[test]
fn poe2_prefixed_labels() {
    let c = p(POE2_PREFIXED, Poe2);
    assert_eq!((c.rarity.as_str(), c.name.as_str()), ("화폐", "엑잘티드 오브"));
}

#[test]
fn map_plain() {
    let m = p(MAP_PLAIN, Poe1);
    assert_eq!(m.map_tier, Some(16));
    let flat: Vec<&String> = m.mod_groups.iter().flatten().collect();
    assert!(flat.iter().any(|l| *l == "지도에 바란의 시타델 등장"));
    assert!(!flat.iter().any(|l| l.contains("아이템 레벨") || l.contains("이동할 수 있습니다")), "{flat:?}");
    // 두 줄짜리 속성은 한 덩어리로 묶여야 한다
    assert!(
        m.mod_groups.contains(&strs(&["지도에 바란의 시타델 등장", "아이템 수량 값의 20%만큼 바란이 떨어뜨리는 보상의 수량 증가"])),
        "{:?}",
        m.mod_groups
    );
}

#[test]
fn poe2_crossbow() {
    // POE2는 원소 피해를 속성별 줄로 주고 치명타 라벨 이름도 다르다
    let x = p(POE2_CROSSBOW, Poe2);
    assert_eq!((x.item_class.as_str(), x.base_type.as_str()), ("쇠뇌", "튼튼한 석궁"));
    assert_eq!(x.phys, Some((27.0, 50.0)));
    assert_eq!(x.ele, vec![(1.0, 34.0)]); // '번개 피해' 줄을 원소로 잡아야 DPS가 나온다
    assert!(x.prop_labels.contains("치명타 명중 확률"));
    assert!(x.prop_labels.contains("재장전 시간"));
    // DPS: 물리 (27+50)/2*1.55 = 59.675 → 0퀄이라 20퀄 환산 ×1.2 = 71.61, 원소 17.5*1.55 = 27.125
    let d = dps_info(&x).unwrap();
    assert!((d.pdps - 59.675).abs() < 1e-9 && (d.edps - 27.125).abs() < 1e-9);
    assert!((d.q20_pdps.unwrap() - 71.61).abs() < 1e-9);
    assert!((d.hit() - (71.61 + 27.125) / 1.55).abs() < 1e-9);
    // '(lightning)' 꼬리표 → 번개
    assert_eq!(x.ele_kind, vec![Some(2)]);
    assert!((d.ele_each[2] - 27.125).abs() < 1e-9 && d.ele_each[0] == 0.0);
}

/// POE1은 원소 피해가 한 줄 ('원소 피해: 10-20, 30-40')이라 옵션 줄('번개 피해 n~m 추가')과 맞춰 원소를 가린다
#[test]
fn poe1_element_split() {
    let text = "아이템 종류: 활
아이템 희귀도: 희귀
시험
가시 활
--------
물리 피해: 10-20
원소 피해: 5-50 (augmented), 7-14 (augmented)
초당 공격 횟수: 1.00
--------
아이템 레벨: 80
--------
{ 접두어 속성 부여 \"시험\" (등급: 1) }
번개 피해 3(2-4)~50(45-55) 추가
{ 접두어 속성 부여 \"시험\" (등급: 2) }
냉기 피해 7(6-8)~12(11-13) 추가
{ 제작 옵션 }
냉기 피해 0~2 추가 (crafted)
";
    let it = p(text, Poe1);
    assert_eq!(it.ele, vec![(5.0, 50.0), (7.0, 14.0)]);
    assert_eq!(it.ele_kind, vec![None, None]);
    let d = dps_info(&it).unwrap();
    // 7-14는 냉기 옵션 7~12 + 제작 0~2와 맞는다 → 냉기. 5-50은 번개 옵션 3~50과 숫자가 안 맞지만(다른 데서 더 붙은 경우 등)
    // 남은 원소 중 옵션이 있는 번개에 붙는다 (게임 차례로는 화염)
    assert!((d.ele_each[1] - 10.5).abs() < 1e-9, "{:?}", d.ele_each);
    assert!((d.ele_each[2] - 27.5).abs() < 1e-9 && d.ele_each[0] == 0.0, "{:?}", d.ele_each);
    // 원소 옵션 줄이 하나도 없으면 게임 차례 (화염 → 냉기)
    let bare = text.replace("번개 피해 3(2-4)~50(45-55) 추가", "").replace("냉기 피해 7(6-8)~12(11-13) 추가", "").replace("냉기 피해 0~2 추가 (crafted)", "");
    let d = dps_info(&p(&bare, Poe1)).unwrap();
    assert!((d.ele_each[0] - 27.5).abs() < 1e-9 && (d.ele_each[1] - 10.5).abs() < 1e-9, "{:?}", d.ele_each);
    // 옵션과 꼭 맞으면 그 원소
    let text2 = text.replace("번개 피해 3(2-4)~50(45-55) 추가", "번개 피해 5(2-6)~50(45-55) 추가");
    let d = dps_info(&p(&text2, Poe1)).unwrap();
    assert!((d.ele_each[2] - 27.5).abs() < 1e-9 && d.ele_each[0] == 0.0, "{:?}", d.ele_each);
}

#[test]
fn cluster_jewel_enchants() {
    // 인챈트의 부연 설명 줄에도 '(enchant)'가 붙어 온다 — 옵션으로 세면 안 된다
    let c = p(CLUSTER_JEWEL, Poe1);
    assert_eq!(
        c.enchant_mods,
        strs(&["패시브 스킬 6개 추가", "주얼 슬롯 패시브 스킬 1개 추가", "추가된 소형 패시브 스킬 효과: 비-피해 상태 이상 효과 10% 증가"])
    );
    assert_eq!(c.explicit_groups, vec![strs(&["추가되는 소형 패시브 스킬이 모든 능력치 +3 부여"])]);
}

#[test]
fn mod_with_colon() {
    // 콜론으로 끝나는 첫 줄도 옵션의 일부다
    let c = p(MOD_COLON, Poe1);
    assert_eq!(c.explicit_groups, vec![strs(&["5초마다 번갈아 적용:", "명중으로 받는 피해 15% 증폭", "받는 지속 피해 15% 증폭"])]);
}

#[test]
fn map_annotated() {
    let m = p(MAP_ANNOTATED, Poe1);
    assert_eq!(m.implicit_mods, strs(&["지도에 바란의 시타델 등장\n아이템 수량 값의 20%만큼 바란이 떨어뜨리는 보상의 수량 증가"]));
    assert_eq!(m.explicit_groups, vec![strs(&["플레이어가 취약성 저주에 걸림"])]);
}

#[test]
fn map_magic() {
    let m = p(MAP_MAGIC, Poe1);
    assert_eq!((m.rarity.as_str(), m.map_tier), ("마법", Some(9)));
}

#[test]
fn unique_foul() {
    // '삿된 고유 속성'처럼 '부여'가 없는 표기도 옵션 후보에 들어가야 한다
    let f = p(UNIQUE_FOUL, Poe1);
    assert_eq!((f.rarity.as_str(), f.base_type.as_str()), ("고유", "죄인 삼각모"));
    assert_eq!(f.explicit_groups, vec![strs(&["냉기 저항 +23(20-30)%"]), strs(&["스킬의 생명력 점유 효율 32% 증가"])]);
}

#[test]
fn viscera_without_rarity() {
    // 희귀도 줄이 없어도 '아이템 종류'가 있으면 받아들인다 (신템 대응)
    let v = p(VISCERA, Poe1);
    assert_eq!((v.rarity.as_str(), v.item_class.as_str()), ("", "살덩이"));
    assert_eq!((v.name.as_str(), v.base_type.as_str()), ("상위 사이렌의 촉수", ""));
    assert_eq!(v.item_level, Some(71));
    assert_eq!(v.implicit_mods, strs(&["냉각의 최대 효과 +5%"]));
    assert!(v.explicit_groups.is_empty()); // 안내문은 옵션이 아니다
    assert!(looks_like_item(VISCERA)); // 복사 직후 거르는 기준도 통과해야 한다
}

#[test]
fn viscera_two_line_implicit() {
    let v = p(VISCERA_CRAB, Poe1);
    assert_eq!(v.name, "왕게의 집게");
    assert_eq!(v.implicit_mods, strs(&["물리 피해의 4(4-5)%를 추가 냉기 피해로 획득\n물리 피해의 4(4-5)%를 추가 번개 피해로 획득"]));
}

#[test]
fn not_an_item() {
    assert_eq!(parse(NOT_AN_ITEM, Poe1).unwrap_err(), Unsupported);
    assert!(!looks_like_item(NOT_AN_ITEM));
}

#[test]
fn helpers() {
    assert_eq!(strip_immutable("무엇 — 변경이 불가능한 값"), "무엇");
    assert_eq!(strip_immutable("무엇 - 변경이 불가능한 값"), "무엇");
    assert_eq!(strip_immutable("변경이 불가능한 값"), "변경이 불가능한 값"); // 줄표가 없으면 그대로
    assert!(is_prop_line("아이템 레벨: 83") && !is_prop_line(":앞이 비었다") && !is_prop_line("콜론 없음"));
    assert_eq!(first_range("1(1-3)~34(31-43) 추가"), Some((1.0, 3.0)));
    assert_eq!(first_range("27 - 50 (augmented)"), Some((27.0, 50.0)));
    assert_eq!(first_number("1.55"), Some(1.55));
}

/// 비교용 출력: SAMPLES_DIR의 *.txt를 파싱해 같은 폴더 rust.json에 쓴다 (고치기 전후를 맞대어 볼 때).
/// `cargo test --profile fast dump_for_compare -- --ignored`
#[test]
#[ignore]
fn dump_for_compare() {
    let Ok(dir) = std::env::var("SAMPLES_DIR") else { return };
    let mut out = serde_json::Map::new();
    let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt")).collect();
    names.sort();
    for path in names {
        let text = std::fs::read_to_string(&path).unwrap();
        let key = path.file_stem().unwrap().to_string_lossy().to_string();
        let game = if key.contains("POE2") { Poe2 } else { Poe1 };
        let v = match parse(&text, game) {
            Err(_) => serde_json::Value::Null,
            Ok(it) => {
                let d = dps_info(&it);
                serde_json::json!({
                    "rarity": it.rarity, "item_class": it.item_class, "name": it.name, "base_type": it.base_type,
                    "gem_level": it.gem_level, "gem_quality": it.gem_quality, "item_level": it.item_level,
                    "map_tier": it.map_tier, "mod_groups": it.mod_groups, "implicit_mods": it.implicit_mods,
                    "fractured_mods": it.fractured_mods, "enchant_mods": it.enchant_mods,
                    "explicit_groups": it.explicit_groups, "sockets": it.sockets, "max_links": it.max_links,
                    "prop_labels": it.prop_labels.iter().collect::<Vec<_>>(),
                    "phys": it.phys.map(|r| vec![r.0, r.1]),
                    "ele": it.ele.iter().map(|r| vec![r.0, r.1]).collect::<Vec<_>>(),
                    "chaos": it.chaos.map(|r| vec![r.0, r.1]), "aps": it.aps, "quality": it.quality,
                    "corrupted": it.corrupted, "sections": it.sections, "search_label": it.search_label(),
                    "dps": d.map(|d| vec![d.pdps, d.edps, d.cdps, d.dps, d.q20_pdps.unwrap_or(-1.0), d.q20_dps.unwrap_or(-1.0), d.hit()]),
                })
            }
        };
        out.insert(key, v);
    }
    std::fs::write(std::path::Path::new(&dir).join("rust.json"),
                   serde_json::to_string_pretty(&serde_json::Value::Object(out)).unwrap()).unwrap();
}

/// POE2 룬 줄('… (rune)')은 일반 옵션 후보에서 빼고 룬 옵션으로 따로 담는다 (사용자가 붙여 준 실제 복사 결과)
const POE2_RUNE: &str = r#"아이템 종류: 마법봉
아이템 희귀도: 희귀
종말의 함성
충격 마법봉
--------
요구 사항: 레벨 48, 32 (augmented) 지능
--------
홈: S 
--------
아이템 레벨: 78
--------
마나 최대치 +75 (rune)
--------
스킬 부여: 14레벨 충격장 (최대 레벨 18)
--------
{ 접두어 속성 부여 "요술사의" (등급: 6) — 마나, 피해, 시전 }
주문 피해 24(20-24)% 증가
마나 최대치 +24(21-24)
{ 훼손된 접두어 속성 부여 "악의적인" (등급: 3) — 피해, 원소, 냉기 }
피해의 24(22-24)%를 추가 냉기 피해로 획득
{ 접두어 속성 부여 "녹주색" (등급: 11) — 마나 }
마나 최대치 +10(10-14)
{ 접미어 속성 부여 "- 빠른 손재주" (등급: 3) — 시전, 속도 }
시전 속도 26(25-28)% 증가
{ 접미어 속성 부여 "- 전압" (등급: 2) — 원소, 번개, 시전, 젬 }
모든 번개 주문 스킬 레벨 +4
{ 접미어 속성 부여 "- 실력" (등급: 2) }
능력치 요구사항 30% 감소"#;

#[test]
fn poe2_rune_line() {
    let it = parse(POE2_RUNE, Poe2).unwrap();
    assert_eq!(it.tagged_mods, vec![("rune".to_string(), "마나 최대치 +75".to_string())]);
    assert_eq!(it.explicit_groups.len(), 6);
    assert!(it.explicit_groups.iter().flatten().all(|l| !l.contains("75")));
    assert!(it.has_headers);
    // 스킬 부여 줄은 남겨 두고(검색 쪽이 skill 구역으로), 꼬리표가 구역이 아닌 속성 줄도 남는다
    assert!(it.loose_lines.contains(&"스킬 부여: 14레벨 충격장 (최대 레벨 18)".to_string()));
    assert!(it.loose_lines.iter().all(|l| !l.starts_with('{')));
}

/// 삿된 고유 · 두 번 타락 · 묶음 개수 (게임 문구 기본값으로)
#[test]
fn mutated_twice_corrupted_stack() {
    let it = parse(
        "아이템 종류: 투구\n아이템 희귀도: 고유\n삿된 우두머리의 울부짖음\n죄인 삼각모\n--------\n아이템 레벨: 76\n--------\n\
{ 고유 속성 부여 }\n냉기 저항 +23(20-30)%\n{ 삿된 고유 속성 — 생명력 }\n스킬의 생명력 점유 효율 32% 증가\n--------\n두 번 타락",
        Poe1,
    )
    .unwrap();
    assert_eq!(it.name, "우두머리의 울부짖음"); // 거래소는 앞말 없는 이름
    assert!(it.mutated);
    assert!(it.corrupted, "두 번 타락도 타락");
    assert!(it.marked.contains(&"스킬의 생명력 점유 효율 32% 증가".to_string()));
    assert!(!it.marked.iter().any(|m| m.contains("냉기 저항")));
    assert!(!it.loose_lines.iter().any(|l| l.contains("타락")));
    let cur = parse("아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n카오스 오브\n--------\n중첩 개수: 1,234/5,000", Poe1).unwrap();
    assert_eq!(cur.stack, Some(1234));
}

/// 부여된 젬: '부여된' 표시와 보조 효과 줄 ('1레벨 {0} 보조 효과 적용') → 거래소 '부여된' 구역, 기본 체크
#[test]
fn imbued_gem() {
    let it = parse(
        "아이템 종류: 스킬 젬\n아이템 희귀도: 젬\n한파\n--------\n주문, 효과 범위, 냉기, 지속시간\n레벨: 1\n퀄리티: +18% (augmented)\n--------\n\
경험치: 1/49,725\n--------\n1레벨 무기력 보조 효과 적용\n--------\n타락\n--------\n부여된\n--------\n메모: ~b/o 1 chaos",
        Poe1,
    )
    .unwrap();
    assert!(it.imbued && it.corrupted);
    assert_eq!(it.tagged_mods, vec![("imbued".to_string(), "1레벨 무기력 보조 효과 적용".to_string())]);
    assert!(it.marked.contains(&"1레벨 무기력 보조 효과 적용".to_string()));
    assert!(!it.loose_lines.iter().any(|l| l == "부여된" || l.contains("보조 효과")));
}

/// 흔적 아이템: 베이스 앞말 '흔적'을 떼고 표시, 흔적 고정 속성은 기본 체크
#[test]
fn vestigial_unique() {
    let it = parse(
        "아이템 종류: 방패\n아이템 희귀도: 고유\n천 개의 이빨 테무\n흔적 바알 버클러\n--------\n아이템 레벨: 86\n--------\n\
{ 흔적 고정 속성 — 시전, 저주 }\n저주의 영향을 받지 않음 — 변경이 불가능한 값\n--------\n{ 고유 속성 부여 }\n막기 확률 +10%",
        Poe1,
    )
    .unwrap();
    assert_eq!(it.base_type, "바알 버클러"); // 거래소는 앞말 없는 베이스
    assert!(it.vestigial);
    assert_eq!(it.implicit_mods, vec!["저주의 영향을 받지 않음".to_string()]);
    assert!(it.marked.contains(&"저주의 영향을 받지 않음".to_string()));
    assert!(!it.marked.iter().any(|m| m.contains("막기")));
}

#[test]
fn unidentified_unique() {
    // 미확인 고유: 이름 줄 없이 베이스 한 줄 (2026-12-21 사용자 원문)
    let it = p("아이템 종류: 주얼\n아이템 희귀도: 고유\n다이아몬드\n--------\n아이템 레벨: 82\n--------\n미확인\n--------\n패시브 스킬 트리에서 포인트를 할당한 주얼 슬롯에 장착하십시오. 우클릭하면 슬롯에서 제거됩니다.", Poe2);
    assert!(it.unidentified);
    assert_eq!((it.name.as_str(), it.base_type.as_str()), ("", "다이아몬드"));
    assert_eq!(it.search_label(), "다이아몬드");
    // 확인된 고유는 그대로
    let it = p(UNIQUE, Poe1);
    assert!(!it.unidentified);
}

/// 착용할 수 없는 아이템 (2026-12-29 사용자 제보): 안내 줄이 이름으로 읽혔다
#[test]
fn cannot_use_notice() {
    let body = "초록엄니\n성역 칼날\n--------\n물리 피해: 22-33 (augmented)\n치명타 명중 확률: 5.00%\n초당 공격 횟수: 1.65 (augmented)\n--------\n요구 사항: 레벨 50, 11 힘, 15 민첩\n--------\n홈: S \n--------\n아이템 레벨: 79\n--------\n{ 고정 속성 부여 }\n흘려보내기의 추가 지속시간 +2(1-2)초\n--------\n{ 고유 속성 부여 — 공격, 속도 }\n공격 속도 14(10-15)% 증가\n{ 고유 속성 부여 — 능력치 }\n민첩 +16(10-20)";
    let head = "아이템 종류: 한손 검\n아이템 희귀도: 고유\n";
    let plain = parse(&format!("{head}{body}"), Game::Poe2).ok().unwrap();
    for cut in ["\n--------\n", "\n"] {
        let it = parse(&format!("{head}아이템 착용 불가. 아이템 효과 미적용{cut}{body}"), Game::Poe2).ok().unwrap();
        assert_eq!((it.name.as_str(), it.base_type.as_str(), it.item_level), ("초록엄니", "성역 칼날", Some(79)));
        // 나머지도 안내 줄이 없을 때와 똑같이 읽는다
        assert_eq!((&it.sections, &it.implicit_mods, &it.explicit_groups, it.phys, it.aps), (&plain.sections, &plain.implicit_mods, &plain.explicit_groups, plain.phys, plain.aps));
    }
    // 마법·일반 아이템은 이름이 한 줄
    let it = parse("아이템 종류: 장갑\n아이템 희귀도: 마법\n아이템 착용 불가. 아이템 효과 미적용\n--------\n튼튼한 사슬 장갑\n--------\n아이템 레벨: 10", Game::Poe1).ok().unwrap();
    assert_eq!(it.name, "튼튼한 사슬 장갑");
}
