//! Release-derived local Catalogs projection and edits. The persistence adapter owns
//! the profile binding and compare-and-swap; this module has no I/O or account effects.
use nuvio_core::home_catalog::{HERO_SOURCE_SELECTION_LIMIT, HomeCatalogPreference, HomeCatalogSettings};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Definition {
    pub key: String,
    pub name: String,
    pub media_type: Option<String>,
    pub addon_name: String,
    // Stable within an ordered, exact definition snapshot. No URL/credentials.
    pub addon_group: Option<usize>,
    pub collection_folders: Option<usize>,
    pub pinned: bool,
}
impl Definition {
    pub fn collection(&self) -> bool {
        self.collection_folders.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub definition: Definition,
    pub custom_title: String,
    pub enabled: bool,
    pub hero: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Projection {
    pub follow: bool,
    pub rows: Vec<Row>,
    /// The order without following the addons'.
    pub stored: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    Reset,
    Follow(bool),
    Enabled(String, bool),
    Title(String, String),
    Move { source: String, target: String },
    Step { source: String, earlier: bool },
}

type Result<T> = std::result::Result<T, String>;

fn object(raw: &Value) -> Result<Value> {
    match raw {
        Value::Null => Ok(json!({})),
        Value::Array(items) => Ok(json!({"items":items})),
        Value::Object(_) => Ok(raw.clone()),
        _ => Err("Invalid stored Home catalog preferences.".into()),
    }
}

pub(crate) fn settings(raw: &Value) -> Result<HomeCatalogSettings> {
    serde_json::from_value(object(raw)?).map_err(|_| "Invalid stored Home catalog preferences.".into())
}

fn known(definitions: &[Definition]) -> Result<BTreeMap<&str, &Definition>> {
    let mut keys = BTreeMap::new();
    for d in definitions {
        if d.key.is_empty()
            || d.collection() != d.addon_group.is_none()
            || d.pinned && !d.collection()
            || keys.insert(d.key.as_str(), d).is_some()
        {
            return Err("The available Home catalog definitions changed or are ambiguous.".into());
        }
    }
    Ok(keys)
}

fn stored_order(definitions: &[Definition], saved: &BTreeMap<&str, &HomeCatalogPreference>) -> Vec<String> {
    let mut order: Vec<_> = definitions.iter().enumerate().collect();
    order.sort_by_key(|(i, d)| match saved.get(d.key.as_str()) {
        Some(p) => (false, p.order, *i),
        None => (true, 0, *i),
    });
    // Newly synchronized pinned collections start at top. A Reset intentionally
    // materializes the release's exact catalog-then-collection defaults.
    if definitions
        .iter()
        .any(|d| d.pinned && !saved.contains_key(d.key.as_str()))
    {
        order.sort_by_key(|(_, d)| !d.pinned);
    }
    order.into_iter().map(|(_, d)| d.key.clone()).collect()
}

fn follow_order(
    stored: &[String],
    definitions: &[Definition],
    keys: &BTreeMap<&str, &Definition>,
) -> Vec<String> {
    let pinned: Vec<_> = stored
        .iter()
        .filter(|k| keys[k.as_str()].pinned)
        .cloned()
        .collect();
    let addons: Vec<_> = definitions
        .iter()
        .filter(|d| !d.collection())
        .map(|d| d.key.clone())
        .collect();
    let positions: BTreeMap<_, _> = addons.iter().enumerate().map(|(i, k)| (k.as_str(), i)).collect();
    let mut out = pinned;
    let mut next = 0;
    for key in stored {
        let d = keys[key.as_str()];
        if d.pinned {
            continue;
        }
        if d.collection() {
            out.push(key.clone());
            continue;
        }
        if let Some(&target) = positions.get(key.as_str()) {
            while next <= target {
                out.push(addons[next].clone());
                next += 1;
            }
        }
    }
    out.extend(addons.into_iter().skip(next));
    // Move collections that split an addon's block just past that block, preserving
    // their original relative order even if several collections split the same owner.
    let mut next_owner = vec![None; out.len()];
    let mut next = None;
    for (i, key) in out.iter().enumerate().rev() {
        next_owner[i] = next;
        if let Some(owner) = keys[key.as_str()].addon_group {
            next = Some(owner);
        }
    }
    let mut result = Vec::with_capacity(out.len());
    let mut pending = Vec::new();
    let mut previous = None;
    for (i, key) in out.into_iter().enumerate() {
        let d = keys[key.as_str()];
        if let Some(owner) = d.addon_group {
            result.push(key);
            previous = Some(owner);
            if next_owner[i] != previous {
                result.append(&mut pending);
            }
        } else if !d.pinned && previous.is_some() && previous == next_owner[i] {
            pending.push(key);
        } else {
            result.push(key);
        }
    }
    result.append(&mut pending);
    result
}

pub(crate) fn project(raw: &Value, definitions: &[Definition]) -> Result<Projection> {
    let keys = known(definitions)?;
    let value = settings(raw)?;
    let saved: BTreeMap<_, _> = value.items.iter().map(|p| (p.key.as_str(), p)).collect();
    let stored = stored_order(definitions, &saved);
    let mut hero = BTreeSet::new();
    for key in &stored {
        if !keys[key.as_str()].collection()
            && saved.get(key.as_str()).is_none_or(|p| p.hero_source_enabled)
            && hero.len() < HERO_SOURCE_SELECTION_LIMIT
        {
            hero.insert(key.clone());
        }
    }
    let order = if value.follow_addons_order {
        follow_order(&stored, definitions, &keys)
    } else {
        stored.clone()
    };
    let rows = order
        .iter()
        .map(|key| {
            let p = saved.get(key.as_str());
            Row {
                definition: keys[key.as_str()].clone(),
                custom_title: p.map(|p| p.custom_title.clone()).unwrap_or_default(),
                enabled: p.is_none_or(|p| p.enabled),
                hero: hero.contains(key),
            }
        })
        .collect();
    Ok(Projection {
        follow: value.follow_addons_order,
        rows,
        stored,
    })
}

fn move_index(order: &mut Vec<String>, from: usize, to: usize) {
    if from != to {
        let key = order.remove(from);
        order.insert(to, key);
    }
}

fn step_follow(
    order: &mut Vec<String>,
    source: &str,
    earlier: bool,
    keys: &BTreeMap<&str, &Definition>,
) -> bool {
    let Some(from) = order.iter().position(|k| k == source) else {
        return false;
    };
    let d = keys[source];
    if !d.collection() || d.pinned {
        return false;
    }
    let scanned: Option<usize> = if earlier {
        (0..from)
            .rev()
            .find(|&i| keys[order[i].as_str()].addon_group.is_some())
    } else {
        (from + 1..order.len()).find(|&i| keys[order[i].as_str()].addon_group.is_some())
    };
    let Some(mut target) = scanned else {
        return false;
    };
    let owner = keys[order[target].as_str()].addon_group;
    loop {
        let next = if earlier {
            target.checked_sub(1)
        } else {
            (target + 1 < order.len()).then_some(target + 1)
        };
        let Some(next) = next else {
            break;
        };
        if keys[order[next].as_str()].addon_group != owner {
            break;
        }
        target = next;
    }
    move_index(order, from, target);
    true
}

fn moved(projection: &Projection, definitions: &[Definition], change: &Edit) -> Result<Vec<String>> {
    let keys = known(definitions)?;
    let mut order: Vec<_> = projection.rows.iter().map(|r| r.definition.key.clone()).collect();
    let source = match change {
        Edit::Move { source, .. } | Edit::Step { source, .. } => source,
        _ => return Err("Invalid catalog reorder.".into()),
    };
    let Some(from) = order.iter().position(|k| k == source) else {
        return Err("The catalog is no longer available.".into());
    };
    if keys[source.as_str()].pinned || projection.follow && !keys[source.as_str()].collection() {
        return Err("This catalog cannot move while the current ordering is enabled.".into());
    }
    match change {
        Edit::Move { target, .. } => {
            let Some(to) = order.iter().position(|k| k == target) else {
                return Err("The drop target is no longer available.".into());
            };
            if keys[target.as_str()].pinned {
                return Err("Pinned collections cannot be reordered.".into());
            }
            if from == to {
                return Ok(projection.stored.clone());
            }
            if !projection.follow || keys[target.as_str()].collection() {
                move_index(&mut order, from, to);
            } else {
                // In the release a long drag crosses owner blocks one by one.
                // GPUI provides the final drop target, so perform the equivalent
                // bounded series of crossings to that owner's side.
                let earlier = to < from;
                for _ in 0..order.len() {
                    let current = order.iter().position(|k| k == source).expect("known source");
                    let target_index = order.iter().position(|k| k == target).expect("known target");
                    if (earlier && current < target_index) || (!earlier && current > target_index) {
                        break;
                    }
                    if !step_follow(&mut order, source, earlier, &keys) {
                        break;
                    }
                }
            }
        }
        Edit::Step { earlier, .. } => {
            if projection.follow {
                if !step_follow(&mut order, source, *earlier, &keys) {
                    return Ok(projection.stored.clone());
                }
            } else {
                let target = if *earlier {
                    from.checked_sub(1)
                } else {
                    (from + 1 < order.len()).then_some(from + 1)
                };
                let Some(target) = target else {
                    return Ok(projection.stored.clone());
                };
                if keys[order[target].as_str()].pinned {
                    return Err("Pinned collections cannot be reordered.".into());
                }
                move_index(&mut order, from, target);
            }
        }
        _ => unreachable!(),
    }
    Ok(order)
}

fn by_key(items: &[Value]) -> BTreeMap<&str, &Value> {
    items
        .iter()
        .filter_map(|v| v.get("key").and_then(Value::as_str).map(|k| (k, v)))
        .collect()
}

/// The number of each stored row once the known ones stand in the order given. The rows of an addon
/// that is off or was never read here are in the list too, on every device, and keep their place: the
/// known rows go into the places that known rows had, and new ones go to the end.
fn places(original: &[Value], known: &[String]) -> Result<BTreeMap<String, i32>> {
    let mut stored: Vec<(String, i64)> = original
        .iter()
        .filter_map(|v| {
            let key = v.get("key").and_then(Value::as_str)?;
            Some((
                key.to_owned(),
                v.get("order").and_then(Value::as_i64).unwrap_or(0),
            ))
        })
        .collect();
    stored.sort_by_key(|(_, order)| *order);
    let here: BTreeSet<&str> = known.iter().map(String::as_str).collect();
    let mut rest = known.iter();
    let mut keys = Vec::with_capacity(stored.len() + known.len());
    for (key, _) in &stored {
        if here.contains(key.as_str()) {
            keys.extend(rest.next().cloned());
        } else {
            keys.push(key.clone());
        }
    }
    let moved = keys.iter().zip(&stored).any(|(key, (old, _))| key != old);
    keys.extend(rest.cloned());
    let mut numbers: Vec<i64> = stored.iter().map(|(_, order)| *order).collect();
    // Two rows with one number only stay in place for as long as nothing moves.
    if moved && numbers.windows(2).any(|pair| pair[0] == pair[1]) {
        numbers = (0..stored.len() as i64).collect();
    }
    let last = numbers.last().map_or(0, |last| last + 1);
    numbers.extend(last..last + (keys.len() - numbers.len()) as i64);
    keys.into_iter()
        .zip(numbers)
        .map(|(key, number)| Ok((key, i32::try_from(number).map_err(|_| "Too many catalog rows.")?)))
        .collect()
}

pub(crate) fn edit(raw: &Value, definitions: &[Definition], change: &Edit) -> Result<Value> {
    let view = project(raw, definitions)?;
    let keys = known(definitions)?;
    let mut root = object(raw)?;
    let original = root.get("items").cloned().unwrap_or_else(|| json!([]));
    let original = original
        .as_array()
        .ok_or("Invalid stored Home catalog item list.")?;
    let old = by_key(original);
    let mut output = Vec::new();
    let order;
    let mut rows: BTreeMap<_, _> = view
        .rows
        .iter()
        .map(|r| (r.definition.key.clone(), r.clone()))
        .collect();
    match change {
        Edit::Reset => {
            root["heroEnabled"] = json!(true);
            root["showCatalogType"] = json!(true);
            root["hideUnreleasedContent"] = json!(false);
            root["followAddonsOrder"] = json!(false);
            order = definitions.iter().map(|d| d.key.clone()).collect::<Vec<_>>();
            let mut selected = 0;
            for k in &order {
                let r = rows.get_mut(k).expect("known definition");
                r.enabled = true;
                r.custom_title.clear();
                r.hero = !r.definition.collection() && selected < HERO_SOURCE_SELECTION_LIMIT;
                selected += usize::from(r.hero);
            }
        }
        Edit::Follow(on) => {
            root["followAddonsOrder"] = json!(on);
            order = view.stored.clone();
        }
        Edit::Enabled(key, on) => {
            rows.get_mut(key)
                .ok_or("The catalog is no longer available.")?
                .enabled = *on;
            order = view.stored.clone();
        }
        Edit::Title(key, title) => {
            let row = rows.get_mut(key).ok_or("The catalog is no longer available.")?;
            let title = title.trim();
            if row.definition.collection()
                || title.chars().count() > 80
                || title.chars().any(char::is_control)
            {
                return Err("Use a catalog display name of up to 80 characters without line breaks.".into());
            }
            row.custom_title = title.to_owned();
            order = view.stored.clone();
        }
        Edit::Move { .. } | Edit::Step { .. } => {
            order = moved(&view, definitions, change)?;
        }
    }
    let places = if matches!(change, Edit::Reset) {
        let numbered = order.iter().enumerate();
        numbered
            .map(|(i, key)| {
                Ok((
                    key.clone(),
                    i32::try_from(i).map_err(|_| "Too many catalog rows.")?,
                ))
            })
            .collect::<Result<_>>()?
    } else {
        places(original, &order)?
    };
    if !matches!(change, Edit::Reset) {
        // Preserve dormant rows, as well as future per-row fields on known rows.
        for row in original {
            let key = row.get("key").and_then(Value::as_str);
            if key.is_some_and(|key| keys.contains_key(key)) {
                continue;
            }
            let mut row = row.clone();
            if let Some(place) = key.and_then(|key| places.get(key))
                && row.get("order").and_then(Value::as_i64).unwrap_or(0) != i64::from(*place)
            {
                row["order"] = json!(place);
            }
            output.push(row);
        }
    }
    for key in &order {
        let r = &rows[key];
        let mut value = if matches!(change, Edit::Reset) {
            json!({})
        } else {
            old.get(key.as_str())
                .map(|v| (*v).clone())
                .unwrap_or_else(|| json!({}))
        };
        if !value.is_object() {
            return Err("Invalid stored Home catalog row.".into());
        }
        value["key"] = json!(key);
        value["customTitle"] = json!(r.custom_title);
        value["enabled"] = json!(r.enabled);
        value["heroSourceEnabled"] = json!(r.hero);
        value["order"] = json!(places[key]);
        output.push(value);
    }
    root["items"] = Value::Array(output);
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog(k: &str, group: usize) -> Definition {
        Definition {
            key: k.into(),
            name: k.into(),
            media_type: Some("movie".into()),
            addon_name: format!("Addon {group}"),
            addon_group: Some(group),
            collection_folders: None,
            pinned: false,
        }
    }
    fn collection(k: &str, pinned: bool) -> Definition {
        Definition {
            key: k.into(),
            name: k.into(),
            media_type: None,
            addon_name: String::new(),
            addon_group: None,
            collection_folders: Some(2),
            pinned,
        }
    }
    fn order(v: &Projection) -> Vec<&str> {
        v.rows.iter().map(|r| r.definition.key.as_str()).collect()
    }
    #[test]
    fn exact_default_reset_clears_all_preferences_materializes_two_heroes() {
        let defs = [
            catalog("a", 0),
            catalog("b", 0),
            catalog("c", 1),
            collection("collection_x", false),
        ];
        let raw = json!({"heroEnabled":false,"showCatalogType":false,"hideUnreleasedContent":true,"followAddonsOrder":true,"future":17,
            "items":[{"key":"c","enabled":false,"heroSourceEnabled":true,"customTitle":"Changed","order":0},{"key":"dormant","customTitle":"Old","order":1}]});
        let reset = edit(&raw, &defs, &Edit::Reset).unwrap();
        assert_eq!(reset["future"], 17);
        let p = project(&reset, &defs).unwrap();
        assert_eq!(order(&p), ["a", "b", "c", "collection_x"]);
        assert_eq!(
            p.rows
                .iter()
                .filter(|r| r.hero)
                .map(|r| r.definition.key.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(p.rows.iter().all(|r| r.enabled && r.custom_title.is_empty()));
        assert_eq!(reset["items"].as_array().unwrap().len(), 4);
        assert_eq!(reset["heroEnabled"], true);
        assert_eq!(reset["showCatalogType"], true);
        assert_eq!(reset["hideUnreleasedContent"], false);
        assert_eq!(reset["followAddonsOrder"], false);
    }
    #[test]
    fn manual_drag_target_index_and_dormant_fields_are_preserved() {
        let defs = [
            catalog("a", 0),
            catalog("b", 0),
            catalog("c", 1),
            collection("collection_x", false),
        ];
        let raw = json!({"items":[{"key":"a","order":0,"future":"keep"},{"key":"dormant","order":10,"untouched":true}]});
        let next = edit(
            &raw,
            &defs,
            &Edit::Move {
                source: "a".into(),
                target: "c".into(),
            },
        )
        .unwrap();
        let p = project(&next, &defs).unwrap();
        assert_eq!(order(&p), ["b", "c", "a", "collection_x"]);
        assert_eq!(next["items"][0], raw["items"][1]);
        assert_eq!(
            next["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["key"] == "a")
                .unwrap()["future"],
            "keep"
        );
        assert!(p.rows.iter().find(|r| r.definition.key == "a").unwrap().hero);
    }
    #[test]
    fn rows_that_are_not_known_here_keep_their_place_when_others_move() {
        let defs = [catalog("a", 0), catalog("b", 0), catalog("c", 1)];
        let all = |value: &Value| {
            let mut rows: Vec<_> = value["items"].as_array().unwrap().iter().collect();
            rows.sort_by_key(|row| row["order"].as_i64().unwrap());
            let keys = rows.iter().map(|row| row["key"].as_str().unwrap().to_owned());
            keys.collect::<Vec<_>>()
        };
        let swap = Edit::Move {
            source: "c".into(),
            target: "a".into(),
        };
        let raw = json!({"items":[{"key":"a","order":0},{"key":"x","order":1},{"key":"b","order":2},{"key":"y","order":7},{"key":"c","order":8}]});
        assert_eq!(all(&edit(&raw, &defs, &swap).unwrap()), ["c", "x", "a", "y", "b"]);
        let hidden = edit(&raw, &defs, &Edit::Enabled("b".into(), false)).unwrap();
        assert_eq!(all(&hidden), ["a", "x", "b", "y", "c"]);
        // Numbers that an earlier version gave twice.
        let raw = json!({"items":[{"key":"a","order":0},{"key":"x","order":0},{"key":"b","order":1},{"key":"y","order":1},{"key":"c","order":2}]});
        assert_eq!(all(&edit(&raw, &defs, &swap).unwrap()), ["c", "x", "a", "y", "b"]);
        // A row that is new here goes to the end.
        let raw = json!({"items":[{"key":"a","order":0},{"key":"x","order":1},{"key":"b","order":2}]});
        let hidden = edit(&raw, &defs, &Edit::Enabled("b".into(), false)).unwrap();
        assert_eq!(all(&hidden), ["a", "x", "b", "c"]);
    }
    #[test]
    fn follow_groups_and_collection_moves_preserve_addon_order_and_pins() {
        let defs = [
            catalog("a1", 0),
            catalog("a2", 0),
            catalog("b1", 1),
            catalog("c1", 2),
            collection("collection_p", true),
            collection("collection_x", false),
        ];
        let raw = json!({"followAddonsOrder":true,"items":[{"key":"a1","order":0},{"key":"collection_x","order":1},{"key":"a2","order":2}]});
        let p = project(&raw, &defs).unwrap();
        assert_eq!(
            order(&p),
            ["collection_p", "a1", "a2", "collection_x", "b1", "c1"]
        );
        assert!(
            edit(
                &raw,
                &defs,
                &Edit::Move {
                    source: "a1".into(),
                    target: "b1".into()
                }
            )
            .is_err()
        );
        assert!(
            edit(
                &raw,
                &defs,
                &Edit::Move {
                    source: "collection_x".into(),
                    target: "collection_p".into()
                }
            )
            .is_err()
        );
        let next = edit(
            &raw,
            &defs,
            &Edit::Move {
                source: "collection_x".into(),
                target: "c1".into(),
            },
        )
        .unwrap();
        assert_eq!(
            order(&project(&next, &defs).unwrap()),
            ["collection_p", "a1", "a2", "b1", "c1", "collection_x"]
        );
        let next = edit(
            &next,
            &defs,
            &Edit::Step {
                source: "collection_x".into(),
                earlier: true,
            },
        )
        .unwrap();
        assert_eq!(
            order(&project(&next, &defs).unwrap()),
            ["collection_p", "a1", "a2", "b1", "collection_x", "c1"]
        );
    }
    #[test]
    fn multiple_collections_split_owner_without_reversing_order() {
        let defs = [
            catalog("a1", 0),
            catalog("a2", 0),
            catalog("b1", 1),
            collection("collection_x", false),
            collection("collection_y", false),
        ];
        let raw = json!({"followAddonsOrder":true,"items":[{"key":"a1","order":0},{"key":"collection_x","order":1},{"key":"collection_y","order":2},{"key":"a2","order":3}]});
        assert_eq!(
            order(&project(&raw, &defs).unwrap()),
            ["a1", "a2", "collection_x", "collection_y", "b1"]
        );
    }
    #[test]
    fn legacy_rows_and_exact_eligibility() {
        let defs = [catalog("a", 0), collection("collection_x", false)];
        let raw = json!([{"key":"a","enabled":false,"order":0}]);
        let changed = edit(&raw, &defs, &Edit::Enabled("collection_x".into(), false)).unwrap();
        assert!(!project(&changed, &defs).unwrap().rows.iter().any(|r| r.enabled));
        assert!(edit(&raw, &defs, &Edit::Enabled("missing".into(), true)).is_err());
        assert!(edit(&raw, &defs, &Edit::Title("collection_x".into(), "No".into())).is_err());
    }
}
