//! Port of `scripts/shorthand.ts` (`npm run config-update`): the shorthand computation rules
//! (`crates/css-parser/src/data/properties.json`).
//!
//! `npm run config-update` (`cargo run --release --manifest-path scripts/Cargo.toml --bin shorthand`). Environment: `CSS_DATA_OUTPUT_DIR` (default `crates/css-parser/src/data`).
//!
//! The definitions are the literals of the typescript script (`map.json`, `properties.json`, `property.json`, in their
//! source order). The objects are built with the javascript semantics of the script: an assigned key keeps its position
//! when it exists, a spread copies the keys in order.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// the css definitions of the W3C Webref repository, see scripts/webref.rs (same version): the shorthands, the
/// properties they reset and the logical property groups. `CSS_WEBREF` is a local file or an url that replaces it
const WEBREF_URL: &str = "https://cdn.jsdelivr.net/npm/@webref/css@8.8.2/css.json";

/// the constants of the library: the vendor prefixed aliases (`pseudoAliases`, see `pseudo_alias_map()`)
const CONSTANTS_JSON: &str = include_str!("../../crates/css-parser/src/data/constants.json");

/// `Object.assign(target, source)`
fn assign(target: &mut Map<String, Value>, source: Map<String, Value>) {
    for (key, value) in source {
        // an existing key keeps its position
        target.insert(key, value);
    }
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn str_of(value: &Value) -> String {
    value.as_str().unwrap_or("undefined").to_string()
}

/// the definitions of a shorthand and of its properties
fn create_properties(data: &Value) -> Map<String, Value> {
    let shorthand = str_of(&data["shorthand"]);
    let map = data.get("map").cloned();
    let mut properties = Map::new();

    for property in data["properties"].as_array().into_iter().flatten() {
        let mut definition = Map::new();
        // `{ map, shorthand }`: an undefined map is not serialized
        if let Some(map) = &map {
            definition.insert("map".into(), map.clone());
        }
        definition.insert("shorthand".into(), Value::String(shorthand.clone()));
        let mut entry = Map::new();
        entry.insert(str_of(property), Value::Object(definition));
        assign(&mut properties, entry);
    }

    // `{ [data.shorthand]: { ...data }, ...properties }`
    let mut result = Map::new();
    result.insert(shorthand, Value::Object(object(data)));
    assign(&mut result, properties);
    result
}

/// the definitions of a shorthand map and of its fields
fn create_map(data: &Value, fields: &Value) -> Map<String, Value> {
    let shorthand = str_of(&data["shorthand"]);
    let mut definition = object(data);
    definition.insert("properties".into(), Value::Object(Map::new()));
    let mut acc = Map::new();
    acc.insert(shorthand.clone(), Value::Object(definition));

    for field in fields.as_array().into_iter().flatten() {
        let mut properties = Map::new();
        properties.insert(str_of(&field["shorthand"]), Value::Object(object(&field["properties"])));
        if let Some(Value::Object(target)) = acc.get_mut(&shorthand).and_then(|d| d.get_mut("properties")) {
            assign(target, properties);
        }

        let mut entry = Map::new();
        let mut reference = Map::new();
        // the parent shorthand: `grid-row-start` is merged into `grid-area`, `outline-color` into `outline`
        let parent = [&field["properties"]["map"], &data["map"]].into_iter().find(|v| !v.is_null()).cloned().unwrap_or_else(|| Value::String(shorthand.clone()));
        reference.insert("map".into(), parent);
        reference.insert("shorthand".into(), Value::String(shorthand.clone()));
        entry.insert(str_of(&field["shorthand"]), Value::Object(reference));
        assign(&mut acc, entry);
    }

    acc
}

fn main() {
    let parse = |source: &str| -> Value { serde_json::from_str(source).expect("shorthand definitions") };
    let definitions = parse(include_str!("map.json"));
    let property_definitions = parse(include_str!("properties.json"));
    let property = parse(include_str!("property.json"));

    let mut map = Map::new();
    for data in definitions.as_array().into_iter().flatten() {
        assign(&mut map, create_map(&data[0], &data[1]));
    }

    // the shorthands of the properties of a shorthand that have no definition are merged into the shorthand:
    // `border-block-start` into `border-block`. the shorthands with their own definition (`grid-row`) are merged by their
    // definition
    let definitions_list: Vec<Value> = map.values().cloned().collect();
    for definition in &definitions_list {
        for property in definition.get("properties").and_then(|p| p.as_object()).into_iter().flat_map(|p| p.values()) {
            let Some(shorthand) = property.get("shorthand").filter(|s| !s.is_null()).and_then(|s| s.as_str()) else {
                continue;
            };
            if map.get(shorthand).is_none_or(|v| v.is_null()) {
                let mut reference = Map::new();
                let parent = definition.get("map").filter(|m| !m.is_null()).cloned().unwrap_or_else(|| definition["shorthand"].clone());
                reference.insert("map".into(), parent);
                reference.insert("shorthand".into(), definition["shorthand"].clone());
                map.insert(shorthand.to_string(), Value::Object(reference));
            }
        }
    }

    let mut properties = Map::new();
    for data in property_definitions.as_array().into_iter().flatten() {
        if let Some(group) = data.get("map").and_then(|m| m.as_str()) {
            let shorthand = str_of(&data["shorthand"]);
            if let Some(Value::Object(target)) = map.get_mut(group).and_then(|m| m.get_mut("properties")).and_then(|p| p.get_mut(&shorthand)) {
                for key in ["types", "default", "keywords"] {
                    match data.get(key) {
                        Some(value) => {
                            target.insert(key.into(), value.clone());
                        }
                        // assigned undefined: not serialized
                        None => {
                            target.shift_remove(key);
                        }
                    }
                }
            }
        }
        assign(&mut properties, create_properties(data));
    }

    let mut property = property;
    let Computed { overrides, resets, longhands, zero, remapped } = overrides(&properties, &map);

    // a percentage is the equivalent number, see `Computed::remapped`. the information belongs to the configuration
    // that handles the property: the definition of the longhand in its mapped shorthand (PropertyMap), the property set
    // (PropertySet), `property` for the properties that are not a part of a shorthand (PropertyList)
    for name in &remapped {
        let mapped = map.get(name).filter(|v| !v.is_null()).and_then(|m| m["shorthand"].as_str()).map(str::to_string);
        let set = properties.get(name).filter(|v| !v.is_null()).and_then(|p| p["shorthand"].as_str()).map(str::to_string);
        let target: &mut Value = if let Some(shorthand) = mapped {
            if shorthand == *name {
                continue;
            }
            map.get_mut(&shorthand)
                .and_then(|m| m.get_mut("properties"))
                .and_then(|p| p.get_mut(name.as_str()))
                .unwrap_or_else(|| panic!("map[{}].properties[{}] is not defined", shorthand, name))
        } else if let Some(shorthand) = set {
            if shorthand == *name {
                continue;
            }
            // the longhands of a set have the same syntax
            properties.get_mut(&shorthand).unwrap_or_else(|| panic!("properties[{}] is not defined", shorthand))
        } else {
            let object = property.as_object_mut().expect("property");
            if object.get(name).is_none_or(|v| v.is_null()) {
                object.insert(name.clone(), Value::Object(Map::new()));
            }
            object.get_mut(name).unwrap()
        };
        // the equivalent number of a percentage: `100%` is `1`, the default conversion. `{ ...target.remapUnits, Perc }`
        let mut remap_units = target.get("remapUnits").and_then(|r| r.as_object()).cloned().unwrap_or_default();
        let mut perc = Map::new();
        perc.insert("typ".into(), Value::String("Number".into()));
        remap_units.insert("Perc".into(), Value::Object(perc));
        if let Value::Object(target) = target {
            target.insert("remapUnits".into(), Value::Object(remap_units));
        }
        println!(">> a percentage is the equivalent number >> {}", name);
    }

    // PropertyList.add() looks up the shorthands closed by a property only when the property overrides a group
    for (name, groups) in &resets {
        for group in groups.as_array().into_iter().flatten().filter_map(|g| g.as_str()) {
            let overridden = overrides.get(group).and_then(|o| o.as_array()).is_some_and(|o| o.iter().any(|v| v.as_str() == Some(name.as_str())));
            if !overridden {
                eprintln!(">> a property that closes a shorthand does not override its group >> {} >> {}", name, group);
            }
        }
    }

    let mut result = Map::new();
    result.insert("properties".into(), Value::Object(properties));
    result.insert("map".into(), Value::Object(map));
    result.insert("property".into(), property);
    result.insert("overrides".into(), Value::Object(overrides));
    result.insert("resets".into(), Value::Object(resets));
    result.insert("longhands".into(), Value::Object(longhands));
    result.insert("zero".into(), Value::Object(zero));
    let result = serde_json::to_string(&Value::Object(result)).expect("json");

    let output_directory = std::env::var("CSS_DATA_OUTPUT_DIR").map(PathBuf::from).unwrap_or_else(|_| repository_root().join("crates/css-parser/src/data"));
    let output_file = output_directory.join("properties.json");
    std::fs::write(&output_file, &result).unwrap_or_else(|e| panic!("{}: {}", output_file.display(), e));

    println!("{}", result);
}

/// the webref css definitions: `CSS_WEBREF` (a local file or an url), or the webref package
fn webref() -> Value {
    let location = std::env::var("CSS_WEBREF").unwrap_or_else(|_| WEBREF_URL.to_string());
    let text = if location.starts_with("http://") || location.starts_with("https://") {
        ureq::get(&location)
            .call()
            .unwrap_or_else(|e| panic!("{}: {}", location, e))
            .into_string()
            .unwrap_or_else(|e| panic!("{}: {}", location, e))
    } else {
        std::fs::read_to_string(&location).unwrap_or_else(|e| panic!("{}: {}", location, e))
    };
    serde_json::from_str(&text).expect("webref css definitions")
}

/// the vendor prefixed aliases of the library, `alias => name`: `pseudoAliases` of the constants, in their order
/// (`Object.entries(pseudoAliasMap)`)
fn pseudo_aliases() -> Vec<(String, String)> {
    let constants: Value = serde_json::from_str(CONSTANTS_JSON).expect("constants.json");
    constants["pseudoAliases"]
        .as_object()
        .expect("pseudoAliases")
        .iter()
        .filter_map(|(alias, name)| name.as_str().map(|name| (alias.clone(), name.to_string())))
        .collect()
}

/// the configuration computed from the webref definitions
struct Computed {
    /// the properties that set or reset a longhand of a group of declarations and that are not in the group, by group
    overrides: Map<String, Value>,
    /// the shorthands closed by a property, by property
    resets: Map<String, Value>,
    /// the longhands set by a standard shorthand, expanded recursively
    longhands: Map<String, Value>,
    /// the shorthands of a width, a style and a color, with the properties that set their style
    zero: Map<String, Value>,
    /// the properties whose percentage is the equivalent number, in the order of the names
    remapped: Vec<String>,
}

/// the properties that set or reset a longhand of a group of declarations and that are not in the group, by group: the
/// longhands of the group that follow such a property are not merged with the longhands that precede it. `all`
/// overrides every group. also computes `resets`, `longhands`, `zero` and the properties whose percentage is the
/// equivalent number
fn overrides(properties: &Map<String, Value>, map: &Map<String, Value>) -> Computed {
    let webref = webref();
    let list: Vec<&Value> = webref["properties"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    // `new Map(entries)`: the last definition of a name is kept
    let mut definitions: HashMap<&str, &Value> = HashMap::new();
    for property in &list {
        if let Some(name) = property["name"].as_str() {
            definitions.insert(name, property);
        }
    }
    // the vendor prefixed aliases: the webref legacy aliases, then the local aliases of the properties
    let mut aliases: HashMap<String, String> = HashMap::new();
    for property in &list {
        if let (Some(name), Some(alias_of)) = (property["name"].as_str(), property.get("legacyAliasOf").and_then(|a| a.as_str())) {
            aliases.insert(name.to_string(), alias_of.to_string());
        }
    }
    for (alias, name) in pseudo_aliases() {
        if alias.starts_with('-') && !aliases.contains_key(&alias) && !definitions.contains_key(alias.as_str()) && definitions.contains_key(name.as_str()) {
            aliases.insert(alias, name);
        }
    }
    let strings = |value: &Value, key: &str| -> Vec<String> {
        value.get(key).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    // the longhands a property sets or resets, expanded recursively: `border` resets `border-image`
    let affected = |name: &str| -> HashSet<String> {
        let target = aliases.get(name).cloned().unwrap_or_else(|| name.to_string());
        let mut stack: Vec<String> = vec![target.clone()];
        if let Some(property) = definitions.get(target.as_str()) {
            stack.extend(strings(property, "resetLonghands"));
        }
        let mut result = HashSet::new();
        while let Some(current) = stack.pop() {
            let longhands = definitions.get(current.as_str()).map(|p| strings(p, "longhands")).unwrap_or_default();
            if longhands.is_empty() {
                result.insert(current);
            } else {
                stack.extend(longhands);
            }
        }
        result
    };
    // true if two longhands may set the same value: the same property, or a flow-relative (logical) and a physical
    // property of the same logical property group, depending on the writing mode (`margin-block-start` and `margin-top`)
    let logical_pattern = regex::Regex::new(r"(^|-)(block|inline|start|end)(-|$)").unwrap();
    let group_of_property = |name: &str| definitions.get(name).and_then(|p| p.get("logicalPropertyGroup")).and_then(|g| g.as_str());
    let overlap = |a: &str, b: &str| -> bool {
        a == b
            || (group_of_property(a).is_some()
                && group_of_property(a) == group_of_property(b)
                && logical_pattern.is_match(a) != logical_pattern.is_match(b))
    };
    // the key of the group of declarations a property is merged into: the parent shorthand (`map`), or the shorthand
    let group_of = |name: &str| -> Option<String> {
        let definition = properties.get(name).filter(|v| !v.is_null()).or_else(|| map.get(name).filter(|v| !v.is_null()))?;
        definition.get("map").filter(|m| !m.is_null()).or_else(|| definition.get("shorthand")).and_then(|v| v.as_str()).map(str::to_string)
    };
    // the members of the groups, in the order of the groups
    let mut members: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for name in properties.keys().chain(map.keys()) {
        if !seen.insert(name.as_str()) {
            continue;
        }
        if let Some(group) = group_of(name) {
            match members.iter_mut().find(|(g, _)| *g == group) {
                Some((_, names)) => {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
                None => members.push((group, vec![name.clone()])),
            }
        }
    }
    let mut names: Vec<String> = definitions.keys().map(|k| k.to_string()).chain(aliases.keys().cloned()).collect::<HashSet<String>>().into_iter().collect();
    names.sort();
    let affected_names: HashMap<&str, HashSet<String>> = names.iter().map(|n| (n.as_str(), affected(n))).collect();
    let mut result = Map::new();
    for (group, group_members) in &members {
        let longhands: Vec<String> = group_members.iter().flat_map(|p| affected(p)).collect();
        let mut values: Vec<Value> = vec![Value::String("all".into())];
        for name in &names {
            if name == "all" || group_members.contains(name) {
                continue;
            }
            if affected_names[name.as_str()].iter().any(|value| longhands.iter().any(|longhand| overlap(value, longhand))) {
                values.push(Value::String(name.clone()));
            }
        }
        result.insert(group.clone(), Value::Array(values));
    }

    // the longhands set by a property, expanded recursively, without the longhands that are only reset
    let set_longhands = |name: &str| -> HashSet<String> {
        let mut stack: Vec<String> = vec![name.to_string()];
        let mut result = HashSet::new();
        while let Some(current) = stack.pop() {
            let values = definitions.get(current.as_str()).map(|p| strings(p, "longhands")).unwrap_or_default();
            if values.is_empty() {
                result.insert(current);
            } else {
                stack.extend(values);
            }
        }
        result
    };

    // the longhands set by a standard shorthand, expanded recursively: `border-block` sets `border-block-start-color`,
    // ... the longhands that are only reset, the legacy aliases and the vendor prefixed properties are not expanded,
    // `all` is handled separately
    let mut longhands = Map::new();
    for property in &list {
        let Some(name) = property["name"].as_str() else { continue };
        if name != "all" && property.get("legacyAliasOf").is_none_or(|a| a.is_null()) && !name.starts_with('-') {
            let mut values: Vec<String> = set_longhands(name).into_iter().collect();
            values.sort();
            if values.len() > 1 || values[0] != name {
                longhands.insert(name.to_string(), Value::Array(values.into_iter().map(Value::String).collect()));
            }
        }
    }

    // the longhands of the values of a shorthand that webref does not list: the syntax of `view-timeline` includes
    // `view-timeline-inset`, webref only lists `view-timeline-name` and `view-timeline-axis`. `view-timeline-name: --a
    // !important; view-timeline-axis: x !important; view-timeline: --b 10px` sets `view-timeline-inset`
    for definition in map.values() {
        let (Some(shorthand), Some(pattern)) = (definition["shorthand"].as_str(), definition.get("pattern").and_then(|p| p.as_str())) else {
            continue;
        };
        let Some(existing) = longhands.get(shorthand) else {
            continue;
        };
        let mut values: Vec<String> = existing.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        for property in pattern.split(' ') {
            for longhand in set_longhands(property) {
                if !values.contains(&longhand) {
                    values.push(longhand);
                }
            }
        }
        values.sort();
        longhands.insert(shorthand.to_string(), Value::Array(values.into_iter().map(Value::String).collect()));
    }

    // the shorthands closed by a property, by property: the shorthand resets the property without setting it. the reset
    // properties are the longhands that the shorthand, or a property of its group, resets (`resetLonghands`: `border`
    // resets `border-image`, `font` resets `font-kerning`), and the properties that set the same values (the vendor
    // prefixed aliases). a closed shorthand is not constructed from the longhands that follow the property, it would
    // reset it: `border-image: url(a.png); border-width: 1px; border-style: solid; border-color: red` is not
    // `border-image: url(a.png); border: 1px solid red`, see PropertyList::add(), PropertyMap::close() and
    // PropertySet::close(). a property that closes a shorthand overrides its group (`overrides`): PropertyList::add()
    // looks it up only for the declarations that close groups
    let mut resets = Map::new();
    for (group, group_members) in &members {
        let Some(definition) = map.get(group).filter(|v| !v.is_null()).or_else(|| properties.get(group).filter(|v| !v.is_null())) else {
            continue;
        };
        // the properties of the group and the properties of the shorthand: `grid-template` is a property of `grid`
        let mut own: Vec<String> = group_members.clone();
        let definition_properties: Vec<String> = match definition.get("properties") {
            Some(Value::Array(items)) => items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            Some(Value::Object(object)) => object.keys().cloned().collect(),
            _ => Vec::new(),
        };
        for property in definition_properties {
            if !own.contains(&property) {
                own.push(property);
            }
        }
        let mut set: HashSet<String> = HashSet::new();
        let mut reset: Vec<String> = Vec::new();
        for property in &own {
            let values = set_longhands(aliases.get(property).map(String::as_str).unwrap_or(property));
            // the values of the shorthand are the values of the other properties of the group: the shorthand resets the
            // values that they do not set (`-webkit-mask-box-image` resets `-webkit-mask-box-image-width`)
            if property != group {
                set.extend(values.iter().cloned());
            }
            for value in affected(property) {
                if (property == group || !values.contains(&value)) && !reset.contains(&value) {
                    reset.push(value);
                }
            }
        }
        // the values that a property of the group sets are not reset: `font` sets `font-variant-caps`, a property of its
        // group
        let values: Vec<&String> = reset.iter().filter(|value| !set.contains(*value)).collect();
        if values.is_empty() {
            continue;
        }
        for name in &names {
            if name != "all"
                && !own.contains(name)
                && affected_names[name.as_str()].iter().any(|value| values.iter().any(|longhand| overlap(value, longhand)))
            {
                match resets.get_mut(name) {
                    Some(Value::Array(groups)) => groups.push(Value::String(group.clone())),
                    _ => {
                        resets.insert(name.clone(), Value::Array(vec![Value::String(group.clone())]));
                    }
                }
            }
        }
    }

    // the syntaxes of the webref types, by name
    let mut webref_types: HashMap<String, String> = HashMap::new();
    for typ in webref["types"].as_array().into_iter().flatten() {
        if let (Some(name), Some(syntax)) = (typ["name"].as_str(), typ.get("syntax").and_then(|s| s.as_str())) {
            webref_types.insert(name.to_string(), syntax.to_string());
        }
    }
    let syntax_of = |name: &str| -> Option<String> {
        definitions.get(aliases.get(name).map(String::as_str).unwrap_or(name)).and_then(|p| p.get("syntax")).and_then(|s| s.as_str()).map(str::to_string)
    };
    // the types and the properties referenced by a syntax, expanded recursively: `<opacity-value>` is `number`,
    // `percentage`. the ranges are ignored: `<number [0,∞]>` is `number`
    let reference_pattern = regex::Regex::new(r"<(?:'([a-z-]+)'|([a-z-]+(?:\(\))?))(?:\s+\[[^\]]*\])?>").unwrap();
    fn referenced_types(
        syntax: &str,
        visited: &mut HashSet<String>,
        pattern: &regex::Regex,
        types: &HashMap<String, String>,
        syntax_of: &dyn Fn(&str) -> Option<String>,
    ) -> HashSet<String> {
        let mut result = HashSet::new();
        for captures in pattern.captures_iter(syntax) {
            let quoted = captures.get(1).map(|m| m.as_str());
            let key = match quoted {
                None => captures[2].to_string(),
                Some(quoted) => format!("'{}'", quoted),
            };
            if visited.contains(&key) {
                continue;
            }
            visited.insert(key.clone());
            result.insert(key);
            let referenced = match quoted {
                None => types.get(&captures[2]).cloned(),
                Some(quoted) => syntax_of(quoted),
            };
            if let Some(referenced) = referenced {
                result.extend(referenced_types(&referenced, visited, pattern, types, syntax_of));
            }
        }
        result
    }
    // the computed value of a property: the computed value of the property its syntax is when it has none
    // (`stop-opacity: <'opacity'>`)
    let reference_syntax = regex::Regex::new(r"^<'([a-z-]+)'>$").unwrap();
    fn computed_value_of(
        name: &str,
        definitions: &HashMap<&str, &Value>,
        aliases: &HashMap<String, String>,
        reference_syntax: &regex::Regex,
    ) -> Option<String> {
        let definition = definitions.get(aliases.get(name).map(String::as_str).unwrap_or(name))?;
        if let Some(computed) = definition.get("computedValue").and_then(|c| c.as_str()) {
            return Some(computed.to_string());
        }
        let reference = definition.get("syntax").and_then(|s| s.as_str()).and_then(|s| reference_syntax.captures(s)).map(|c| c[1].to_string())?;
        computed_value_of(&reference, definitions, aliases, reference_syntax)
    }
    // a percentage is the equivalent number for the properties whose syntax accepts a number and a percentage and whose
    // computed value is a number, as their specifications define it (webref `computedValue`): `opacity: 50%` is
    // `opacity: .5`, `zoom: 150%` is `zoom: 1.5`. `line-height: 150%` is not `line-height: 1.5`: the computed value of a
    // percentage is a length, which is inherited, a number is inherited as a factor. the lengths of the computed value
    // exclude the property
    let number_pattern = regex::Regex::new(r"\bnumbers?\b|<number>").unwrap();
    let length_pattern = regex::Regex::new(r"length|percentage").unwrap();
    let converted_pattern = regex::Regex::new(r"<percentage>s? converted to [^,.;]*<number>").unwrap();
    let mut remapped: Vec<String> = Vec::new();
    for name in &names {
        let (Some(syntax), Some(computed)) = (syntax_of(name), computed_value_of(name, &definitions, &aliases, &reference_syntax)) else {
            continue;
        };
        let types = referenced_types(&syntax, &mut HashSet::new(), &reference_pattern, &webref_types, &syntax_of);
        if types.contains("number")
            && types.contains("percentage")
            && number_pattern.is_match(&computed)
            // the percentage is converted to a number: `<percentage> converted to the equivalent <number>`
            && !length_pattern.is_match(&converted_pattern.replace_all(&computed, ""))
        {
            remapped.push(name.clone());
        }
    }

    // the shorthands of a width, a style and a color (`border`, `border-top`, `outline`, `column-rule`), with the
    // properties that set their style: `none` is minified into `0`, see PropertyList::minify_none()
    let mut zero = Map::new();
    for name in &names {
        let values = set_longhands(aliases.get(name).map(String::as_str).unwrap_or(name));
        if values.len() > 1
            && values.iter().all(|v| v.ends_with("-width") || v.ends_with("-style") || v.ends_with("-color"))
            && values.iter().any(|v| v.ends_with("-style"))
            && values.iter().any(|v| v.ends_with("-width"))
        {
            let styles: Vec<&String> = values.iter().filter(|v| v.ends_with("-style")).collect();
            let setters: Vec<Value> = names
                .iter()
                .filter(|other| affected_names[other.as_str()].iter().any(|value| styles.iter().any(|style| overlap(value, style))))
                .map(|other| Value::String(other.clone()))
                .collect();
            zero.insert(name.clone(), Value::Array(setters));
        }
    }

    Computed { overrides: result, resets, longhands, zero, remapped }
}

/// the root of the repository (the parent of `scripts/`)
fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("repository root").to_path_buf()
}
