//! 모든 아이템 검색 점검 — 거래소 아이템 목록(베이스·고유)과 화폐 목록의 모든 항목으로 복사 문구를 만들어
//! 실제 앱 흐름(문구 읽기 → 교환소 시세 / 거래소 검색 판단 → 검색 조건)에 넣고, 검색 조건이 거래소 정의와 맞는지 본다.
//!
//! 아이템 종류('아이템 종류: 장갑')는 거래소 목록에 없어서 게임 데이터(BaseItemTypes → ItemClasses)에서 가져온다.
//! 옵션 줄은 넣지 않는다 (옵션 연결은 coverage·data_diff가 본다). 네트워크는 쓰지 않는다.
//!
//! `CACHE_DIR=<캐시 폴더> CMP_DIR=<결과 폴더> POE2_GGPK=<Content.ggpk> [GAME=poe1 POE1_GGPK=…] cargo test --profile fast all_items -- --ignored --nocapture`
//! 결과: CMP_DIR/all_items_{게임}.txt (캐시 파일은 결과 폴더 아래로 복사해서 읽는다)

use super::*;
use crate::cache::Cache;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

const CAP: usize = 300;

/// 거래소 정의 파일의 한 종류 결과 목록
fn def_list(file: &Value, gk: &str, kind: &str) -> Vec<Value> {
    let v = &file[format!("{gk}|{kind}")];
    let r = if v.get("result").is_some() { &v["result"] } else { v };
    r.as_array().cloned().unwrap_or_default()
}

#[test]
#[ignore]
fn all_items() {
    let (Ok(cache_dir), Ok(out_dir)) = (std::env::var("CACHE_DIR"), std::env::var("CMP_DIR")) else { return };
    let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
    let gk = crate::defs::game_key(game);
    let Ok(ggpk) = std::env::var(if game == Game::Poe1 { "POE1_GGPK" } else { "POE2_GGPK" }) else { return };
    let out = Path::new(&out_dir);
    let work = out.join(format!("all_items_cache_{gk}"));
    std::fs::create_dir_all(&work).unwrap();
    for f in [format!("defs_cache_{gk}.json"), format!("client_cache_{gk}.json")] {
        std::fs::copy(Path::new(&cache_dir).join(&f), work.join(&f)).unwrap_or_else(|e| panic!("{f} 복사 실패: {e}"));
    }
    let raw: Value = serde_json::from_slice(&std::fs::read(work.join(format!("defs_cache_{gk}.json"))).unwrap()).unwrap();
    let defs = Defs::load(None, &Cache::new(work.clone()), game, None).expect("거래소 정의");
    let classes = crate::client::base_classes(Path::new(&ggpk), game).expect("게임 데이터의 베이스 종류");
    // 거래소 카테고리 선택지 (type_filters.category)
    let cat_options: HashSet<String> = def_list(&raw, gk, "filters")
        .iter()
        .flat_map(|g| g["filters"].as_array().cloned().unwrap_or_default())
        .filter(|f| f["id"] == "category")
        .flat_map(|f| f["option"]["options"].as_array().cloned().unwrap_or_default())
        .filter_map(|o| o["id"].as_str().map(str::to_string))
        .collect();
    // 거래소 아이템: 베이스 이름들, (고유 이름, 베이스) 쌍들
    let items = def_list(&raw, gk, "items");
    let types: HashSet<String> = items.iter().flat_map(|g| g["entries"].as_array().cloned().unwrap_or_default()).filter_map(|e| e["type"].as_str().map(str::to_string)).collect();

    let mut rep = String::new();
    let _ = writeln!(rep, "{} 모든 아이템 검색 점검 — 게임 데이터 베이스 {}개, 거래소 카테고리 선택지 {}개", game.label(), classes.len(), cat_options.len());
    // 묶음별: (확인 수, 교환소 시세로 감, 거래소 검색 맞음, 문제 [(이유, 아이템)])
    let mut by_group: BTreeMap<String, (usize, usize, usize, Vec<(String, String)>)> = BTreeMap::new();
    let mut samples = String::new(); // 묶음마다 앞의 몇 개: 문구와 검색 조건 (시험이 제대로 따지는지 눈으로)
    for g in &items {
        let gid = g["id"].as_str().unwrap_or("?").to_string();
        for e in g["entries"].as_array().into_iter().flatten() {
            let Some(ty) = e["type"].as_str() else { continue };
            let name = e["name"].as_str().unwrap_or("");
            let unique = e["flags"]["unique"].as_bool().unwrap_or(false) || !name.is_empty();
            let shown = if name.is_empty() { ty.to_string() } else { format!("{name} ({ty})") };
            let st = by_group.entry(gid.clone()).or_default();
            st.0 += 1;
            let mut bad = |why: &str| st.3.push((why.to_string(), shown.clone()));
            let Some((class, _)) = classes.get(ty) else {
                bad("게임 데이터에 베이스 없음 (종류를 모름)");
                continue;
            };
            // 복사 문구 (게임이 주는 모양)
            let rarity = match (unique, gid.as_str()) {
                (true, _) => "고유",
                (_, "currency") | (_, "sanctum") | (_, "wombgift") => "화폐",
                (_, "gem") => "젬",
                (_, "map") => "일반",
                _ => "희귀",
            };
            let head = match rarity {
                "고유" => format!("{name}\n{ty}"),
                "희귀" => format!("시험 이름\n{ty}"),
                _ => ty.to_string(),
            };
            let tail = match rarity {
                "젬" => "--------\n레벨: 1\n".to_string(),
                "화폐" => String::new(),
                _ => "--------\n아이템 레벨: 80\n".to_string(),
            };
            let text = format!("아이템 종류: {class}\n아이템 희귀도: {rarity}\n{head}\n{tail}");
            let it = match crate::item::parse(&text, game) {
                Ok(it) => it,
                Err(_) => {
                    bad("문구를 못 읽음");
                    continue;
                }
            };
            if it.base_type != ty && it.search_label() != ty {
                bad(&format!("베이스를 다르게 읽음 → 「{}」", it.base_type));
                continue;
            }
            if unique && it.name != name {
                bad(&format!("이름을 다르게 읽음 → 「{}」", it.name));
                continue;
            }
            // 교환소 품목 (장비가 아니고 화폐 목록에 있는 것) → 시세 창. 앱이 이름으로 찾는다
            if !defs.is_equipment(&it.base_type) && defs.static_of(it.search_label()).is_some() {
                st.1 += 1;
                continue;
            }
            // 거래소 검색: 옵션 창이 처음 켜 두는 것으로
            let mut sel: BTreeSet<String> = BTreeSet::new();
            sel.extend(scope_options(&defs, &it).into_iter().filter(|o| o.2).map(|o| o.0));
            sel.extend(available_options(&it).into_iter().filter(|o| o.2).map(|o| o.0));
            let (q, info) = build_query(&defs, &it, &sel, "securable", Variant::Auto);
            if st.0 <= 2 || unique && st.0 % 400 == 1 {
                let _ = writeln!(samples, "  [{gid}] {}\n    → {}", text.trim_end().replace('\n', " / "), q["query"]);
            }
            let qq = &q["query"];
            let q_type = qq["type"].as_str().or_else(|| qq["type"]["option"].as_str());
            let q_name = qq["name"].as_str().or_else(|| qq["name"]["option"].as_str());
            let q_cat = qq["filters"]["type_filters"]["filters"]["category"]["option"].as_str();
            let mut why = Vec::new();
            if let Some(t) = q_type.filter(|t| !types.contains(*t)) {
                why.push(format!("검색 베이스가 거래소 목록에 없음 「{t}」"));
            }
            if unique && q_name != Some(name) {
                why.push(format!("고유 이름이 검색에 없음 ({q_name:?})"));
            }
            if let Some(c) = q_cat.filter(|c| !cat_options.contains(*c)) {
                why.push(format!("카테고리 선택지가 거래소에 없음 「{c}」"));
            }
            if q_type.is_none() && q_name.is_none() && q_cat.is_none() {
                why.push("베이스·이름·카테고리가 다 빠짐 (아무거나 검색)".into());
            }
            if !info.unmatched.is_empty() {
                why.push(format!("대조 못 한 것 {:?}", info.unmatched));
            }
            if why.is_empty() {
                st.2 += 1;
            } else {
                bad(&why.join(" · "));
            }
        }
    }

    // 화폐 목록(static): 이름으로 교환소 품목을 찾는가
    let mut st_total = 0;
    let mut st_bad: Vec<(String, String)> = Vec::new();
    for g in def_list(&raw, gk, "static") {
        let gid = g["id"].as_str().unwrap_or("?");
        for e in g["entries"].as_array().into_iter().flatten() {
            let (Some(id), Some(text)) = (e["id"].as_str(), e["text"].as_str()) else { continue };
            if text.is_empty() || id == "sep" {
                continue;
            }
            st_total += 1;
            let it = match crate::item::parse(&format!("아이템 종류: 스택 가능 화폐\n아이템 희귀도: 화폐\n{text}\n"), game) {
                Ok(it) => it,
                Err(_) => {
                    st_bad.push(("문구를 못 읽음".into(), format!("{gid}/{id} 「{text}」")));
                    continue;
                }
            };
            match defs.static_of(it.search_label()) {
                Some(s) if s.id == id => {}
                Some(s) => st_bad.push((format!("다른 품목으로 찾음 → {}", s.id), format!("{gid}/{id} 「{text}」"))),
                None => st_bad.push(("이름으로 못 찾음".into(), format!("{gid}/{id} 「{text}」"))),
            }
        }
    }

    let _ = writeln!(rep, "\n== 거래소 아이템 (묶음별): 확인 · 교환소 시세 · 거래소 검색 맞음 · 문제");
    let mut sum = (0, 0, 0, 0);
    for (g, (n, ex, ok, bad)) in &by_group {
        let _ = writeln!(rep, "  {g}: {n} · {ex} · {ok} · {}", bad.len());
        sum = (sum.0 + n, sum.1 + ex, sum.2 + ok, sum.3 + bad.len());
    }
    let _ = writeln!(rep, "  합계: {} · {} · {} · {}", sum.0, sum.1, sum.2, sum.3);
    for (g, (_, _, _, bad)) in &by_group {
        if bad.is_empty() {
            continue;
        }
        let mut why: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (w, x) in bad {
            why.entry(w.as_str()).or_default().push(x.as_str());
        }
        let _ = writeln!(rep, "\n-- {g} 문제 {}개", bad.len());
        for (w, xs) in why {
            let _ = writeln!(rep, "  [{w}] {}개", xs.len());
            for x in xs.iter().take(CAP) {
                let _ = writeln!(rep, "    {x}");
            }
        }
    }
    let _ = writeln!(rep, "\n== 화폐 목록(static) {st_total}개 중 이름으로 못 찾음 {}", st_bad.len());
    for (w, x) in st_bad.iter().take(CAP) {
        let _ = writeln!(rep, "  [{w}] {x}");
    }
    let _ = writeln!(rep, "\n== 표본 (문구 → 검색 조건)\n{samples}");
    let path = out.join(format!("all_items_{gk}.txt"));
    std::fs::write(&path, &rep).unwrap();
    println!("결과: {}", path.display());
    for l in rep.lines().filter(|l| l.starts_with("  ") && l.contains(" · ") || l.starts_with("==")) {
        println!("{l}");
    }
}
