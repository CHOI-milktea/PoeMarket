//! 새 리그·패치 전후 데이터 비교 — 무엇이 추가·삭제·변경됐는지, 추가된 것을 앱이 검색에 쓸 수 있는지.
//!
//! 비교하는 것 (캐시 파일 두 개씩, 게임 데이터 원본은 안 읽는다):
//!   거래소 정의 `defs_cache_{게임}.json` — 스탯(구역별)·아이템·화폐(static)·필터
//!   게임 데이터 `client_cache_{게임}.json` — 옵션 문구 틀·베이스 이름·아이템 종류·클립보드 문구
//! 추가된 것은 새 데이터로 앱의 대조를 돌려 본다:
//!   새 거래소 스탯 → 게임 문구 틀의 어느 문장에서든 닿는가 (못 닿으면 그 옵션은 검색이 안 된다)
//!   새 아이템 종류 → 거래소 카테고리로 이어지는가
//!   새 문구 틀 문장 → 거래소 스탯에 닿는가 (몬스터 전용 문장도 많아 참고용)
//!   클립보드 문구 id가 사라지거나 바뀜 → 아이템 문구 읽기가 깨질 수 있다
//!
//! `OLD_DIR=backup/poe2_before_1.0.0 NEW_DIR=<새 캐시 폴더> CMP_DIR=<결과 폴더> [GAME=poe1] cargo test --profile fast data_diff -- --ignored --nocapture`
//! 결과: CMP_DIR/data_diff_{게임}.txt. 두 폴더의 캐시 파일은 결과 폴더 아래로 복사해서 읽는다 (실행 중인 앱 파일을 건드리지 않게).

use super::*;
use crate::cache::Cache;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// 목록이 너무 길면 이만큼만 적는다
const CAP: usize = 400;

fn render(text: &str) -> String {
    let nums = ["7", "13", "21", "34", "55"];
    let mut out = String::new();
    let mut k = 0;
    for ch in text.chars() {
        if ch == '#' {
            out.push_str(nums[k.min(nums.len() - 1)]);
            k += 1;
        } else {
            out.push(ch);
        }
    }
    out
}

/// 거래소 정의 파일에서 한 종류의 결과 목록 ('poe2|stats' → result 배열)
fn def_list(file: &Value, gk: &str, kind: &str) -> Vec<Value> {
    let v = &file[format!("{gk}|{kind}")];
    let r = if v.get("result").is_some() { &v["result"] } else { v };
    let r = match r {
        Value::String(s) => serde_json::from_str::<Value>(s).ok().map(|x| x.get("result").cloned().unwrap_or(x)).unwrap_or(Value::Null),
        other => other.clone(),
    };
    r.as_array().cloned().unwrap_or_default()
}

/// 묶음(구역·카테고리)별 항목: 묶음 id → (항목 키 → 보여 줄 글)
type Grouped = BTreeMap<String, BTreeMap<String, String>>;

fn group(list: &[Value], entries_key: &str, key_of: impl Fn(&Value) -> Option<(String, String)>) -> Grouped {
    let mut out = Grouped::new();
    for g in list {
        let gid = g["id"].as_str().or_else(|| g["label"].as_str()).unwrap_or("?").to_string();
        let m = out.entry(gid).or_default();
        for e in g[entries_key].as_array().into_iter().flatten() {
            if let Some((k, t)) = key_of(e) {
                m.insert(k, t);
            }
        }
    }
    out
}

/// 묶음별 추가·삭제·변경. 반환: (묶음, 추가 [(키, 글)], 삭제, 변경 [(키, 예전, 지금)])
#[allow(clippy::type_complexity)]
fn diff(old: &Grouped, new: &Grouped) -> Vec<(String, Vec<(String, String)>, Vec<(String, String)>, Vec<(String, String, String)>)> {
    let groups: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    let empty = BTreeMap::new();
    let mut out = Vec::new();
    for g in groups {
        let (o, n) = (old.get(g).unwrap_or(&empty), new.get(g).unwrap_or(&empty));
        let added: Vec<_> = n.iter().filter(|(k, _)| !o.contains_key(*k)).map(|(k, t)| (k.clone(), t.clone())).collect();
        let removed: Vec<_> = o.iter().filter(|(k, _)| !n.contains_key(*k)).map(|(k, t)| (k.clone(), t.clone())).collect();
        let changed: Vec<_> = n.iter().filter_map(|(k, t)| o.get(k).filter(|ot| *ot != t).map(|ot| (k.clone(), ot.clone(), t.clone()))).collect();
        if !(added.is_empty() && removed.is_empty() && changed.is_empty()) {
            out.push((g.clone(), added, removed, changed));
        }
    }
    out
}

fn list<T>(rep: &mut String, head: &str, xs: &[T], f: impl Fn(&T) -> String) {
    if xs.is_empty() {
        return;
    }
    let _ = writeln!(rep, "    {head} {}개", xs.len());
    for x in xs.iter().take(CAP) {
        let _ = writeln!(rep, "      {}", f(x));
    }
    if xs.len() > CAP {
        let _ = writeln!(rep, "      … {}개 더", xs.len() - CAP);
    }
}

/// 두 폴더의 캐시 파일을 결과 폴더 아래 복사본으로 (실행 중인 앱의 파일을 직접 열지 않는다)
fn copy_side(from: &Path, to: &Path, gk: &str) -> PathBuf {
    std::fs::create_dir_all(to).unwrap();
    for f in [format!("defs_cache_{gk}.json"), format!("client_cache_{gk}.json")] {
        std::fs::copy(from.join(&f), to.join(&f)).unwrap_or_else(|e| panic!("{} 복사 실패: {e}", from.join(&f).display()));
    }
    to.to_path_buf()
}

#[test]
#[ignore]
fn data_diff() {
    let (Ok(old_dir), Ok(new_dir), Ok(out_dir)) = (std::env::var("OLD_DIR"), std::env::var("NEW_DIR"), std::env::var("CMP_DIR")) else { return };
    let game = if std::env::var("GAME").as_deref() == Ok("poe1") { Game::Poe1 } else { Game::Poe2 };
    let gk = crate::defs::game_key(game);
    let out = Path::new(&out_dir);
    let old_dir = copy_side(Path::new(&old_dir), &out.join(format!("diff_old_{gk}")), gk);
    let new_dir = copy_side(Path::new(&new_dir), &out.join(format!("diff_new_{gk}")), gk);
    let read = |dir: &Path, f: String| -> Value { serde_json::from_slice(&std::fs::read(dir.join(f)).unwrap()).unwrap() };
    let (old_defs_raw, new_defs_raw) = (read(&old_dir, format!("defs_cache_{gk}.json")), read(&new_dir, format!("defs_cache_{gk}.json")));
    let new_cache = Cache::new(new_dir.clone());
    let defs = Defs::load(None, &new_cache, game, None).expect("새 거래소 정의");
    let old_client = crate::client::read_cached(&Cache::new(old_dir.clone()), game).expect("예전 게임 데이터");
    let new_client = crate::client::read_cached(&new_cache, game).expect("새 게임 데이터");
    let sd = crate::statdesc::StatDesc::new(new_client.stats.clone());
    let mut rep = String::new();
    let mut summary: Vec<String> = Vec::new();
    let _ = writeln!(rep, "{} 데이터 비교 — 예전 {} / 새 {}", game.label(), old_dir.display(), new_dir.display());
    for (side, raw) in [("예전", &old_defs_raw), ("새", &new_defs_raw)] {
        let _ = writeln!(rep, "  {side} 거래소 정의 리그: {}", raw[format!("{gk}|stats")]["league"].as_str().unwrap_or("?"));
    }

    // 새 문구 틀 문장 전부 (숫자를 넣은 것) — 거래소 스탯에 닿는지 볼 때 쓴다
    let lines_of = |stats: &[crate::statdesc::Desc]| -> BTreeSet<String> { stats.iter().flat_map(|d| d.0.iter().map(|l| render(&l.0))).collect() };
    let new_lines = lines_of(&new_client.stats);
    let old_lines = lines_of(&old_client.stats);
    // 구역별로 닿는 스탯 (필요한 구역만 계산해 둔다)
    let mut reached_cache: HashMap<String, HashSet<String>> = HashMap::new();
    let mut reached = |section: &str| -> HashSet<String> {
        reached_cache
            .entry(section.to_string())
            .or_insert_with(|| {
                let Some(t) = defs.stats.get(section) else { return HashSet::new() };
                let et = defs.en_stats.get(section);
                let mut r = HashSet::new();
                for line in &new_lines {
                    for use_local in [false, true] {
                        let h = et.and_then(|et| lookup_en(t, et, line, use_local, None, &sd)).or_else(|| lookup_stat(t, line, use_local, None, Some(&sd)));
                        if let Some(h) = h {
                            r.insert(h.sid);
                        }
                    }
                }
                r
            })
            .clone()
    };

    // ---------- 1) 거래소 스탯 ----------
    let stat_key = |e: &Value| Some((e["id"].as_str()?.to_string(), e["text"].as_str()?.to_string()));
    let d = diff(&group(&def_list(&old_defs_raw, gk, "stats"), "entries", stat_key), &group(&def_list(&new_defs_raw, gk, "stats"), "entries", stat_key));
    let _ = writeln!(rep, "\n== 1) 거래소 스탯 (구역별)");
    let (mut add_n, mut miss_n) = (0, 0);
    let mut live: Vec<String> = Vec::new(); // 실검색으로 확인할 새 스탯 (닿는 것만)
    for (sec, added, removed, changed) in &d {
        let _ = writeln!(rep, "  -- 구역 {sec}: 추가 {} · 삭제 {} · 문구 바뀜 {}", added.len(), removed.len(), changed.len());
        // 추가된 스탯: 앱이 아이템 문구에서 닿는가 (pseudo·용병은 아이템 줄이 아니라 따로 다룬다)
        let checkable = !matches!(sec.as_str(), "pseudo" | "mercenary");
        let r = if checkable && !added.is_empty() { reached(sec) } else { HashSet::new() };
        let bare = |sid: &str| sid.split('|').next().unwrap_or(sid).to_string();
        let (ok, miss): (Vec<_>, Vec<_>) = added.iter().partition(|(k, _)| !checkable || r.contains(k) || r.iter().any(|x| bare(x) == bare(k)));
        add_n += added.len();
        if checkable {
            miss_n += miss.len();
            live.extend(ok.iter().map(|(k, _)| k.clone()));
            list(&mut rep, "추가 · 못 닿음 (검색 안 됨)", &miss, |(k, t)| format!("{k}  「{t}」"));
            list(&mut rep, "추가 · 닿음", &ok, |(k, t)| format!("{k}  「{t}」"));
        } else {
            list(&mut rep, "추가", added, |(k, t)| format!("{k}  「{t}」"));
        }
        list(&mut rep, "삭제", removed, |(k, t)| format!("{k}  「{t}」"));
        list(&mut rep, "문구 바뀜", changed, |(k, o, n)| format!("{k}  「{o}」 → 「{n}」"));
    }
    summary.push(format!("거래소 스탯: 추가 {add_n} (아이템 옵션 중 못 닿음 {miss_n}), 구역 {}곳 바뀜", d.len()));
    // 다음 단계: 실검색으로 매물 문구 확인 — LIVE_IDS="$(cat new_ids_poe2.txt)" GAME=poe2 … live_ids
    std::fs::write(out.join(format!("new_ids_{gk}.txt")), live.join(";")).unwrap();

    // ---------- 2) 거래소 아이템 ----------
    let item_key = |e: &Value| {
        let ty = e["type"].as_str()?;
        let name = e["name"].as_str().unwrap_or("");
        let uniq = e["flags"]["unique"].as_bool().unwrap_or(false);
        let shown = if name.is_empty() { ty.to_string() } else { format!("{name} ({ty})") };
        Some((format!("{name}|{ty}"), if uniq { format!("{shown} [고유]") } else { shown }))
    };
    let d = diff(&group(&def_list(&old_defs_raw, gk, "items"), "entries", item_key), &group(&def_list(&new_defs_raw, gk, "items"), "entries", item_key));
    let _ = writeln!(rep, "\n== 2) 거래소 아이템 (카테고리별)");
    let (mut add_n, mut no_name) = (0, 0);
    for (cat, added, removed, changed) in &d {
        let _ = writeln!(rep, "  -- {cat}: 추가 {} · 삭제 {} · 바뀜 {}", added.len(), removed.len(), changed.len());
        add_n += added.len();
        // 새 베이스(이름 없는 것)가 게임 데이터 베이스 이름에 있는가 — 없으면 화폐거래소·베이스 연결이 안 된다
        let (base_ok, base_miss): (Vec<_>, Vec<_>) =
            added.iter().filter(|(k, _)| k.starts_with('|')).partition(|(k, _)| new_client.names.contains_key(&k[1..]));
        no_name += base_miss.len();
        list(&mut rep, "추가 베이스 · 게임 데이터에 이름 없음", &base_miss, |(_, t)| t.clone());
        list(&mut rep, "추가 베이스", &base_ok, |(_, t)| t.clone());
        let named: Vec<_> = added.iter().filter(|(k, _)| !k.starts_with('|')).collect();
        list(&mut rep, "추가 (이름 있는 것: 고유 등)", &named, |(_, t)| t.clone());
        list(&mut rep, "삭제", removed, |(_, t)| t.clone());
        list(&mut rep, "바뀜", changed, |(_, o, n)| format!("{o} → {n}"));
    }
    summary.push(format!("거래소 아이템: 추가 {add_n} (베이스 중 게임 데이터에 이름 없음 {no_name})"));

    // ---------- 3) 거래소 화폐·정적 ----------
    let static_key = |e: &Value| Some((e["id"].as_str()?.to_string(), e["text"].as_str().unwrap_or("").to_string()));
    let d = diff(&group(&def_list(&old_defs_raw, gk, "static"), "entries", static_key), &group(&def_list(&new_defs_raw, gk, "static"), "entries", static_key));
    let _ = writeln!(rep, "\n== 3) 거래소 화폐·정적 (묶음별)");
    let mut add_n = 0;
    for (g, added, removed, changed) in &d {
        let _ = writeln!(rep, "  -- {g}: 추가 {} · 삭제 {} · 바뀜 {}", added.len(), removed.len(), changed.len());
        add_n += added.len();
        list(&mut rep, "추가", added, |(k, t)| format!("{k}  「{t}」"));
        list(&mut rep, "삭제", removed, |(k, t)| format!("{k}  「{t}」"));
        list(&mut rep, "바뀜", changed, |(k, o, n)| format!("{k}  「{o}」 → 「{n}」"));
    }
    summary.push(format!("거래소 화폐·정적: 추가 {add_n}, 묶음 {}곳 바뀜", d.len()));

    // ---------- 4) 거래소 필터 ----------
    // 필터 하나 = 키 '필터 id', 선택지형이면 선택지마다 '필터 id=선택지 id'도
    let filters_of = |raw: &Value| -> Grouped {
        let mut out = Grouped::new();
        for g in def_list(raw, gk, "filters") {
            let gid = g["id"].as_str().unwrap_or("?").to_string();
            let m = out.entry(gid).or_default();
            for f in g["filters"].as_array().into_iter().flatten() {
                let Some(fid) = f["id"].as_str() else { continue };
                m.insert(fid.to_string(), f["text"].as_str().unwrap_or("").to_string());
                for o in f["option"]["options"].as_array().into_iter().flatten() {
                    let oid = match &o["id"] {
                        Value::String(s) => s.clone(),
                        Value::Null => continue,
                        other => other.to_string(),
                    };
                    m.insert(format!("{fid}={oid}"), o["text"].as_str().unwrap_or("").to_string());
                }
            }
        }
        out
    };
    let d = diff(&filters_of(&old_defs_raw), &filters_of(&new_defs_raw));
    let _ = writeln!(rep, "\n== 4) 거래소 필터 (묶음별, '필터=선택지')");
    let mut add_n = 0;
    for (g, added, removed, changed) in &d {
        let _ = writeln!(rep, "  -- {g}: 추가 {} · 삭제 {} · 바뀜 {}", added.len(), removed.len(), changed.len());
        add_n += added.len();
        list(&mut rep, "추가", added, |(k, t)| format!("{k}  「{t}」"));
        list(&mut rep, "삭제", removed, |(k, t)| format!("{k}  「{t}」"));
        list(&mut rep, "바뀜", changed, |(k, o, n)| format!("{k}  「{o}」 → 「{n}」"));
    }
    summary.push(format!("거래소 필터: 추가 {add_n}, 묶음 {}곳 바뀜", d.len()));

    // ---------- 5) 게임 데이터 ----------
    let _ = writeln!(rep, "\n== 5) 게임 데이터");
    // 클립보드 문구 (아이템 문구를 읽는 머리말들) — 사라지거나 바뀌면 파서가 그 줄을 못 알아본다
    let label_changes: Vec<String> = crate::labels::CLIENT_IDS
        .iter()
        .filter_map(|id| match (old_client.labels.get(*id), new_client.labels.get(*id)) {
            (Some(o), Some(n)) if o != n => Some(format!("{id}: 「{o}」 → 「{n}」")),
            (Some(o), None) => Some(format!("{id}: 「{o}」 → (없음)")),
            (None, Some(n)) => Some(format!("{id}: (없음) → 「{n}」")),
            _ => None,
        })
        .collect();
    let _ = writeln!(rep, "  -- 클립보드 문구 {}개 중 바뀜 {}", crate::labels::CLIENT_IDS.len(), label_changes.len());
    list(&mut rep, "바뀜 (파서 확인 필요)", &label_changes, |x| x.clone());
    // 아이템 종류: 새 종류가 거래소 카테고리로 이어지는가
    let mut class_new: Vec<(&String, &String)> = new_client.classes.iter().filter(|(k, _)| !old_client.classes.contains_key(*k)).collect();
    class_new.sort();
    let mut class_gone: Vec<(&String, &String)> = old_client.classes.iter().filter(|(k, _)| !new_client.classes.contains_key(*k)).collect();
    class_gone.sort();
    let (class_ok, class_miss): (Vec<_>, Vec<_>) =
        class_new.iter().partition(|(ko, id)| category_of(&defs, ko).is_some() || category_by_class_id(&defs, id).is_some());
    let _ = writeln!(rep, "  -- 아이템 종류: 추가 {} (카테고리 못 이음 {}) · 삭제 {}", class_new.len(), class_miss.len(), class_gone.len());
    list(&mut rep, "추가 · 거래소 카테고리 못 이음", &class_miss, |(ko, id)| format!("{ko} ({id})"));
    list(&mut rep, "추가", &class_ok, |(ko, id)| format!("{ko} ({id})"));
    list(&mut rep, "삭제", &class_gone, |(ko, id)| format!("{ko} ({id})"));
    // 베이스 이름
    let mut name_new: Vec<&String> = new_client.names.keys().filter(|k| !old_client.names.contains_key(*k)).collect();
    name_new.sort();
    let mut name_gone: Vec<&String> = old_client.names.keys().filter(|k| !new_client.names.contains_key(*k)).collect();
    name_gone.sort();
    let _ = writeln!(rep, "  -- 이름 (베이스·화폐 등): 추가 {} · 삭제 {}", name_new.len(), name_gone.len());
    list(&mut rep, "추가", &name_new, |n| format!("{n}  {:?}", new_client.names[*n].first()));
    list(&mut rep, "삭제", &name_gone, |n| n.to_string());
    // 옵션 문구 틀: 새 문장이 거래소 스탯에 닿는가 (몬스터·스킬 전용 문장도 많아 '못 닿음'은 참고용)
    let added_lines: Vec<&String> = new_lines.difference(&old_lines).collect();
    let gone_lines = old_lines.difference(&new_lines).count();
    let sections: Vec<String> = defs.stats.keys().filter(|s| !matches!(s.as_str(), "pseudo" | "mercenary")).cloned().collect();
    let mut hit: Vec<String> = Vec::new();
    let mut nohit: Vec<String> = Vec::new();
    for line in &added_lines {
        // 닿는 구역을 모두 (같은 문장이 명시·고정·룬 … 여러 구역에 있다)
        let mut found: BTreeSet<String> = BTreeSet::new();
        for sec in &sections {
            let t = &defs.stats[sec];
            let et = defs.en_stats.get(sec);
            for use_local in [false, true] {
                let h = et.and_then(|et| lookup_en(t, et, line, use_local, None, &sd)).or_else(|| lookup_stat(t, line, use_local, None, Some(&sd)));
                if let Some(h) = h {
                    found.insert(h.sid);
                }
            }
        }
        if found.is_empty() {
            nohit.push(line.to_string());
        } else {
            hit.push(format!("{line}  → {}", found.into_iter().collect::<Vec<_>>().join(", ")));
        }
    }
    let _ = writeln!(
        rep,
        "  -- 옵션 문구 틀 문장: {} → {} (추가 {} · 삭제 {}), 추가 중 거래소에 닿음 {} · 못 닿음 {}",
        old_lines.len(),
        new_lines.len(),
        added_lines.len(),
        gone_lines,
        hit.len(),
        nohit.len()
    );
    list(&mut rep, "추가 · 거래소에 닿음", &hit, |x| x.clone());
    list(&mut rep, "추가 · 못 닿음 (몬스터·스킬 전용이면 괜찮다)", &nohit, |x| x.clone());
    summary.push(format!(
        "게임 데이터: 클립보드 문구 바뀜 {} · 아이템 종류 추가 {} (못 이음 {}) · 이름 추가 {} · 문구 틀 문장 추가 {}",
        label_changes.len(),
        class_new.len(),
        class_miss.len(),
        name_new.len(),
        added_lines.len()
    ));

    let _ = writeln!(rep, "\n== 요약");
    for s in &summary {
        let _ = writeln!(rep, "  {s}");
    }
    let path = out.join(format!("data_diff_{gk}.txt"));
    std::fs::write(&path, &rep).unwrap();
    println!("결과: {}", path.display());
    for s in &summary {
        println!("  {s}");
    }
}
