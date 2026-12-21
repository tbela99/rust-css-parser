//! Port of `scripts/constants.ts`: the constants of the library that are derived from the syntax file
//! (`crates/css-parser/src/data/validation.json`) and from the local patch (`scripts/local-patch.json`). they are
//! written to `crates/css-parser/src/data/constants.json`, which is read by `src/syntax/constants.rs`:
//!
//! - colorFunctions: the color functions, the functions that the definition of <color> references (`rgb()`,
//!   `color-mix()`, `light-dark()`), and the functions of `colorFunctions` in the local patch (`color-layers()`)
//! - imageFunctions: the image functions, the functions that the definition of <image> references (`linear-gradient()`,
//!   `image-set()`) that are not urls or colors, and the functions of `imageFunctions` in the local patch (`paint()`)
//! - colorSpaces: the color spaces of `color()` (<predefined-rgb> and <xyz-space>) and the rectangular color spaces
//!   (<rectangular-color-space>: `lab`, `oklab`)
//! - rectangularColorSpaces: the color spaces of the interpolation method of `color-mix()` (<rectangular-color-space>)
//! - predefinedRgbColorSpaces: the rgb color spaces of `color()` (<predefined-rgb>), their channels are `r`, `g`, `b`
//! - namedColors: the named colors (<named-color>) and their hex value, and the named colors of the local patch
//!   (`transparent`). the hex values are resolved from [`COLOR_NAMES_URL`] when they are not defined by the local
//!   patch: a named color whose value is not resolved is not added
//! - pseudoAliases, vendorExtensions: copied from the local patch
//!
//! the module has no side effect: it is used by `scripts/webref.rs` (`npm run syntax-update`) and by
//! `scripts/update_constants.rs` (`npm run constants-update`)

#![allow(dead_code)]

use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashSet;

/// the values of the named colors (name -> [r, g, b]), a module of the color-name package, which follows the named
/// colors of CSS Color. the version is pinned: the generated file must not change when a new version is published
pub const COLOR_NAMES_URL: &str = "https://cdn.jsdelivr.net/npm/color-name@2.1.1/index.js";

/// split a syntax at its top level `|`: the `|` inside `[ ]`, `( )` and `{ }` are not separators
/// (`splitTopLevelAlternatives()`)
pub fn split_top_level_alternatives(syntax: &str) -> Vec<String> {
    let chars: Vec<char> = syntax.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut depth: i32 = 0;
    let mut start: usize = 0;
    let mut quote: Option<char> = None;

    for i in 0..chars.len() {
        let c = chars[i];

        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c == '[' || c == '(' || c == '{' {
            depth += 1;
        } else if c == ']' || c == ')' || c == '}' {
            depth -= 1;
        } else if c == '|' && depth == 0 && (i == 0 || chars[i - 1] != '|') && chars.get(i + 1) != Some(&'|') {
            parts.push(chars[start..i].iter().collect::<String>().trim().to_string());
            start = i + 1;
        }
    }

    parts.push(chars[start..].iter().collect::<String>().trim().to_string());
    parts
}

/// the syntax of a type (`color`) or of a function (`rgb()`), like lookupNode() in src/validation/config.ts: the
/// `syntaxes` group first, then the `types` group
fn syntax_of<'a>(json: &'a Value, name: &str) -> Option<&'a str> {
    json.get("syntaxes")
        .and_then(|g| g.get(name))
        .and_then(|d| d.get("syntax"))
        .and_then(Value::as_str)
        .or_else(|| json.get("types").and_then(|g| g.get(name)).and_then(|d| d.get("syntax")).and_then(Value::as_str))
}

/// true if the first bracket of the syntax is closed by its last character: `[ a | b ]`, not `[ a ] | [ b ]`
fn is_enclosed(syntax: &str) -> bool {
    let chars: Vec<char> = syntax.chars().collect();
    let mut depth: i32 = 0;

    for (i, &c) in chars.iter().enumerate() {
        if c == '[' {
            depth += 1;
        } else if c == ']' {
            depth -= 1;
            if depth == 0 {
                return i == chars.len() - 1;
            }
        }
    }

    false
}

/// the top level alternatives of a syntax, the alternatives of a bracketed group are expanded: `[ a | b ] | c` is
/// `a`, `b`, `c`
fn alternatives_of(syntax: &str) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();

    for alternative in split_top_level_alternatives(syntax) {
        if alternative.starts_with('[') && alternative.ends_with(']') && is_enclosed(&alternative) {
            result.extend(alternatives_of(&alternative[1..alternative.len() - 1]));
        } else {
            result.push(alternative);
        }
    }

    result
}

/// the reference of an alternative: `<color-base>` is `color-base`, `<rgb()>` is `rgb()`. None if the alternative is
/// not a single reference
fn reference_of(alternative: &str) -> Option<String> {
    thread_local! {
        static PATTERN: Regex = Regex::new(r"^<([a-zA-Z0-9-]+(?:\(\))?)>$").unwrap();
    }
    PATTERN.with(|p| p.captures(alternative).map(|c| c[1].to_string()))
}

/// the values without the duplicates, in their order (`[...new Set(values)]`)
fn unique(values: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    values.into_iter().filter(|v| seen.insert(v.clone())).collect()
}

/// the keywords of a type, and of the types it references: `<rectangular-color-space>` is `srgb`, ..., `lab`, `oklab`,
/// `xyz`, `xyz-d50`, `xyz-d65`. lowercase, in the order of the syntax
pub fn keywords_of(json: &Value, name: &str, warn: &mut dyn FnMut(String)) -> Vec<String> {
    fn visit(json: &Value, name: &str, visited: &mut HashSet<String>, keywords: &mut Vec<String>, warn: &mut dyn FnMut(String)) {
        thread_local! {
            static KEYWORD: Regex = Regex::new(r"^[a-zA-Z][a-zA-Z0-9-]*$").unwrap();
        }

        if !visited.insert(name.to_string()) {
            return;
        }

        let Some(syntax) = syntax_of(json, name) else {
            warn(format!(">> constants: undefined type >> <{}>", name));
            return;
        };

        for alternative in alternatives_of(syntax) {
            if let Some(reference) = reference_of(&alternative) {
                visit(json, &reference, visited, keywords, warn);
            } else if KEYWORD.with(|k| k.is_match(&alternative)) {
                keywords.push(alternative.to_lowercase());
            }
        }
    }

    let mut keywords: Vec<String> = Vec::new();
    visit(json, name, &mut HashSet::new(), &mut keywords, warn);
    unique(keywords)
}

/// the functions that a type references, and the functions of the types it references, without visiting the
/// arguments of the functions: `<color>` is `rgb`, `rgba`, ..., `color-mix`, `contrast-color`, `device-cmyk`,
/// `light-dark`. the name of a function is the name of the function token of its syntax (`<hdr-color()> = color-hdr(
/// ... )` is `color-hdr`). lowercase, in the order of the syntax
pub fn functions_of(json: &Value, name: &str, warn: &mut dyn FnMut(String)) -> Vec<String> {
    fn visit(json: &Value, name: &str, visited: &mut HashSet<String>, functions: &mut Vec<String>, warn: &mut dyn FnMut(String)) {
        thread_local! {
            static FUNCTION: Regex = Regex::new(r"^([a-zA-Z-][a-zA-Z0-9-]*)\(").unwrap();
        }

        if !visited.insert(name.to_string()) {
            return;
        }

        let Some(syntax) = syntax_of(json, name) else {
            // the types without a syntax (`<hex-color>`) are tokens
            if name.ends_with("()") {
                warn(format!(">> constants: undefined function >> {}", name));
            }
            return;
        };

        for alternative in alternatives_of(syntax) {
            if let Some(reference) = reference_of(&alternative) {
                visit(json, &reference, visited, functions, warn);
                continue;
            }

            let Some(func) = FUNCTION.with(|f| f.captures(&alternative).map(|c| c[1].to_lowercase())) else {
                continue;
            };

            if name.ends_with("()") && name[..name.len() - 2].to_lowercase() != func {
                warn(format!(">> constants: the function token differs from the name of the definition >> {} >> {}(", name, func));
            }

            functions.push(func);
        }
    }

    let mut functions: Vec<String> = Vec::new();
    visit(json, name, &mut HashSet::new(), &mut functions, warn);
    unique(functions)
}

/// the named colors of a module of the color-name package (`aliceblue: [240, 248, 255],`), as hex values: `#f0f8ff`
pub fn parse_color_names(source: &str) -> Map<String, Value> {
    let pattern = Regex::new(r#"(?m)^\s*["']?([a-zA-Z]+)["']?\s*:\s*\[\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\]"#).unwrap();
    let mut colors = Map::new();

    for captures in pattern.captures_iter(source) {
        let channels: Vec<u64> = (2..=4).map(|i| captures[i].parse::<u64>().unwrap_or(u64::MAX)).collect();

        if channels.iter().all(|&channel| channel <= 255) {
            let hex: String = channels.iter().map(|channel| format!("{:02x}", channel)).collect();
            colors.insert(captures[1].to_lowercase(), Value::String(format!("#{}", hex)));
        }
    }

    colors
}

/// true if the value is a hex color: `#f0f8ff`, `#00000000`
fn is_hex_color(value: &str) -> bool {
    thread_local! {
        static HEX: Regex = Regex::new(r"^#([0-9a-f]{6}|[0-9a-f]{8})$").unwrap();
    }
    HEX.with(|h| h.is_match(value))
}

fn object<'a>(value: Option<&'a Value>) -> Option<&'a Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// add the functions of the local patch to the functions that a type references. `kind`: the name of the type
fn add_functions(kind: &str, functions: &mut Vec<String>, patch: Option<&Value>, warn: &mut dyn FnMut(String)) {
    for name in object(patch).into_iter().flat_map(|o| o.keys()) {
        let func = name.strip_suffix("()").unwrap_or(name).to_lowercase();

        if functions.contains(&func) {
            warn(format!(">> constants: the {kind} function of the local patch is referenced by <{kind}> >> {name}"));
        } else {
            functions.push(func);
        }
    }
}

/// build the constants from the syntax file and from the local patch
///
/// - `json`: the syntax file
/// - `patch`: the constants of the local patch
/// - `color_values`: the values of the named colors (see [`parse_color_names`]), name -> hex
/// - `warn`: reports the problems
pub fn build_constants(json: &Value, patch: &Value, color_values: &Map<String, Value>, warn: &mut dyn FnMut(String)) -> Value {
    let mut color_functions = functions_of(json, "color", warn);

    add_functions("color", &mut color_functions, patch.get("colorFunctions"), warn);

    // the urls (`url()`, `src()`) and the colors (`light-dark()`) have their own token type
    let url_functions = functions_of(json, "url", warn);
    let mut image_functions = functions_of(json, "image", warn);

    image_functions.retain(|func| !url_functions.contains(func) && !color_functions.contains(func));
    add_functions("image", &mut image_functions, patch.get("imageFunctions"), warn);

    let rectangular_color_spaces = keywords_of(json, "rectangular-color-space", warn);
    let predefined_rgb_color_spaces = keywords_of(json, "predefined-rgb", warn);
    let mut color_spaces: Vec<String> = predefined_rgb_color_spaces.clone();
    color_spaces.extend(keywords_of(json, "xyz-space", warn));
    color_spaces.extend(rectangular_color_spaces.iter().cloned());
    color_spaces.extend(object(patch.get("colorSpaces")).map(|o| o.keys().map(|k| k.to_lowercase()).collect::<Vec<_>>()).unwrap_or_default());
    let color_spaces = unique(color_spaces);

    let patch_colors = object(patch.get("namedColors"));
    let mut named_colors = Map::new();

    for name in keywords_of(json, "named-color", warn) {
        let value = patch_colors
            .and_then(|c| c.get(&name))
            .and_then(|c| c.get("value"))
            .and_then(Value::as_str)
            .or_else(|| color_values.get(&name).and_then(Value::as_str));

        match value {
            Some(value) if is_hex_color(value) => {
                named_colors.insert(name, Value::String(value.to_string()));
            }
            // the named color is not added: a named color is converted to its value
            _ => warn(format!(">> constants: the value of the named color is not resolved >> {}", name)),
        }
    }

    for (name, color) in patch_colors.into_iter().flatten() {
        if !named_colors.contains_key(name) {
            let value = color.get("value").and_then(Value::as_str).unwrap_or("");

            if !is_hex_color(value) {
                warn(format!(">> constants: invalid value of the named color of the local patch >> {} >> {}", name, value));
                continue;
            }

            named_colors.insert(name.clone(), Value::String(value.to_string()));
        }
    }

    for name in color_values.keys() {
        if !named_colors.contains_key(name) {
            warn(format!(">> constants: named color of {} that is not a <named-color> >> {}", COLOR_NAMES_URL, name));
        }
    }

    // the pseudo classes and the pseudo elements of the aliases are defined
    let selectors = object(json.get("selectors"));

    for (alias, target) in object(patch.get("pseudoAliases")).into_iter().flatten() {
        let target = target.as_str().unwrap_or("");

        if let Some(selectors) = selectors {
            if target.starts_with(':') && !selectors.contains_key(target) && !selectors.contains_key(&format!("{}()", target)) {
                warn(format!(">> constants: the target of the pseudo alias is not a defined selector >> {} >> {}", alias, target));
            }
        }
    }

    let strings = |values: Vec<String>| Value::Array(values.into_iter().map(Value::String).collect());
    let mut result = Map::new();
    result.insert("colorFunctions".into(), strings(color_functions));
    result.insert("imageFunctions".into(), strings(image_functions));
    result.insert("colorSpaces".into(), strings(color_spaces));
    result.insert("rectangularColorSpaces".into(), strings(rectangular_color_spaces));
    result.insert("predefinedRgbColorSpaces".into(), strings(predefined_rgb_color_spaces));
    result.insert("namedColors".into(), Value::Object(named_colors));
    result.insert("pseudoAliases".into(), Value::Object(object(patch.get("pseudoAliases")).cloned().unwrap_or_default()));
    result.insert("vendorExtensions".into(), Value::Object(object(patch.get("vendorExtensions")).cloned().unwrap_or_default()));
    Value::Object(result)
}

/// the constants file, as written by `JSON.stringify(constants, null, 2) + "\n"`
pub fn stringify_constants(constants: &Value) -> String {
    serde_json::to_string_pretty(constants).expect("json") + "\n"
}

/// the lines of the markdown summary of the changes of the constants, empty if there is none
///
/// - `previous`: the previous constants file, None if there is none
pub fn summarize_constants_changes(previous: Option<&Value>, current: &Value) -> Vec<String> {
    let Some(previous) = previous else {
        return Vec::new();
    };

    let code = |value: &str| format!("`{}`", value);
    let list = |value: Option<&Value>| -> Vec<String> {
        value.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
    };
    let mut lines: Vec<String> = Vec::new();

    let mut compare_list = |lines: &mut Vec<String>, title: &str, before: Vec<String>, after: Vec<String>| {
        let added: Vec<String> = after.iter().filter(|v| !before.contains(v)).map(|v| code(v)).collect();
        let removed: Vec<String> = before.iter().filter(|v| !after.contains(v)).map(|v| code(v)).collect();

        if !added.is_empty() {
            lines.push(format!("- {}: added {}", title, added.join(", ")));
        }

        if !removed.is_empty() {
            lines.push(format!("- {}: removed {}", title, removed.join(", ")));
        }
    };

    let compare_map = |lines: &mut Vec<String>, compare_list: &mut dyn FnMut(&mut Vec<String>, &str, Vec<String>, Vec<String>), title: &str, before: Option<&Value>, after: Option<&Value>| {
        let empty = Map::new();
        let before = object(before).unwrap_or(&empty);
        let after = object(after).unwrap_or(&empty);
        compare_list(lines, title, before.keys().cloned().collect(), after.keys().cloned().collect());

        for (name, value) in after {
            if let Some(previous) = before.get(name) {
                if previous != value {
                    lines.push(format!(
                        "- {}: changed {}: {} -> {}",
                        title,
                        code(name),
                        code(previous.as_str().unwrap_or("")),
                        code(value.as_str().unwrap_or(""))
                    ));
                }
            }
        }
    };

    compare_list(&mut lines, "color functions", list(previous.get("colorFunctions")), list(current.get("colorFunctions")));
    compare_list(&mut lines, "image functions", list(previous.get("imageFunctions")), list(current.get("imageFunctions")));
    compare_list(&mut lines, "color spaces", list(previous.get("colorSpaces")), list(current.get("colorSpaces")));
    compare_list(&mut lines, "rectangular color spaces", list(previous.get("rectangularColorSpaces")), list(current.get("rectangularColorSpaces")));
    compare_list(&mut lines, "rgb color spaces", list(previous.get("predefinedRgbColorSpaces")), list(current.get("predefinedRgbColorSpaces")));
    compare_map(&mut lines, &mut compare_list, "named colors", previous.get("namedColors"), current.get("namedColors"));
    compare_map(&mut lines, &mut compare_list, "pseudo aliases", previous.get("pseudoAliases"), current.get("pseudoAliases"));

    let empty = Map::new();
    let previous_extensions = object(previous.get("vendorExtensions")).unwrap_or(&empty);
    let current_extensions = object(current.get("vendorExtensions")).unwrap_or(&empty);
    let mut vendors: Vec<&String> = previous_extensions.keys().collect();

    for vendor in current_extensions.keys() {
        if !vendors.contains(&vendor) {
            vendors.push(vendor);
        }
    }

    for vendor in vendors {
        compare_list(&mut lines, &format!("{} extensions", vendor), list(previous_extensions.get(vendor)), list(current_extensions.get(vendor)));
    }

    if lines.is_empty() {
        return Vec::new();
    }

    let mut result = vec![String::new(), "### constants (src/data/constants.json)".to_string(), String::new()];
    result.extend(lines);
    result
}

/// fetch a text file
pub fn fetch_text(url: &str, user_agent: &str) -> Result<String, String> {
    use std::io::Read;

    let response = match ureq::get(url).set("User-Agent", user_agent).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => return Err(format!("{}: {} {}", url, status, response.status_text())),
        Err(error) => return Err(format!("{}: {}", url, error)),
    };
    let mut body = String::new();
    response.into_reader().read_to_string(&mut body).map_err(|e| format!("{}: {}", url, e))?;
    Ok(body)
}
