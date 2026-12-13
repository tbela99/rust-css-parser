//! Port of `src/parser/declaration/remap.ts`.

use crate::ast::arena::{AstArena, TokenValue};
use crate::ast::types::EnumToken;
use crate::parser::utils::config::get_config;
use crate::printer::render::{render_value, RenderOptions};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;


/// `value != null`
fn non_null(value: Option<&'static Value>) -> Option<&'static Value> {
    value.filter(|v| !v.is_null())
}

/// a setting of a property: in `property` for the properties that are not a part of a shorthand, in the definition of
/// the longhand in its mapped shorthand (`map`), or in the definition of its set (`properties`). `name`: the property
/// name, lowercase
fn setting_of(name: &str, setting: &str) -> Option<&'static Value> {
    let config = get_config();
    let mapped = non_null(config["map"].get(name));
    let set = non_null(config["properties"].get(name));
    non_null(config["property"].get(name).and_then(|p| p.get(setting)))
        .or_else(|| {
            let shorthand = mapped?.get("shorthand")?.as_str()?;
            non_null(config["map"].get(shorthand)?.get("properties")?.get(name)?.get(setting))
        })
        .or_else(|| {
            let shorthand = set?.get("shorthand")?.as_str()?;
            non_null(config["properties"].get(shorthand)?.get(setting))
        })
}

thread_local! {
    static RENDER_OPTIONS: RenderOptions = RenderOptions { minify: Some(true), ..RenderOptions::default() };
    /// the remapped units, by property name
    static REMAP_UNITS: RefCell<HashMap<String, Option<&'static Value>>> = RefCell::new(HashMap::new());
    /// the token types whose zero keeps its unit, by property name
    static KEEP_ZERO_UNIT: RefCell<HashMap<String, Vec<u8>>> = RefCell::new(HashMap::new());
    /// the remapped values, by token type, by address of the configuration
    static REMAPS: RefCell<HashMap<usize, Vec<(u8, u8, f64)>>> = RefCell::new(HashMap::new());
}

/// the token types whose values are the equivalent values of another token type for a property, see
/// `SinglePropertyTypeMapping.remapUnits`. `name`: the property name, lowercase
pub fn remap_units_of(name: &str) -> Option<&'static Value> {
    if let Some(cached) = REMAP_UNITS.with(|cache| cache.borrow().get(name).copied()) {
        return cached;
    }
    let value = setting_of(name, "remapUnits");
    REMAP_UNITS.with(|cache| cache.borrow_mut().insert(name.to_string(), value));
    value
}

/// true if a zero of a token type keeps its unit in the value of a property (see
/// `SinglePropertyTypeMapping.keepZeroUnit`): `flex-basis: 0%` is not `flex-basis: 0`. the zero of a mapped shorthand
/// keeps its unit when the zero of one of its longhands keeps it: `flex: 1 0%`. `name`: the property name, lowercase
pub fn keeps_zero_unit(name: &str, typ: u8) -> bool {
    if let Some(found) = KEEP_ZERO_UNIT.with(|cache| cache.borrow().get(name).map(|types| types.contains(&typ))) {
        return found;
    }
    let mut types: Vec<u8> = Vec::new();
    let definition = non_null(get_config()["map"].get(name));
    let mut names: Vec<&str> = vec![name];
    if let Some(definition) = definition {
        if non_null(definition.get("pattern")).is_some() {
            if let Some(properties) = non_null(definition.get("properties")).and_then(|p| p.as_object()) {
                names.extend(properties.keys().map(|k| k.as_str()));
            }
        }
    }
    for property in names {
        for typ in setting_of(property, "keepZeroUnit").and_then(|v| v.as_array()).into_iter().flatten() {
            if let Some(t) = typ.as_str().and_then(EnumToken::value) {
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
    }
    let found = types.contains(&typ);
    KEEP_ZERO_UNIT.with(|cache| cache.borrow_mut().insert(name.to_string(), types));
    found
}

/// replace the values of a property by their equivalent values of another token type when they are not longer (see
/// `SinglePropertyTypeMapping.remapUnits`): a percentage is divided by 100, `{"Perc": {"typ": "Number"}}`: `opacity:
/// 50%` is `opacity: .5`, `opacity: 1%` is not `opacity: .01`. the value is kept with `keepValue`: `50%` is `50`.
/// only when the declarations are minified
pub fn remap_units(arena: &AstArena, tokens: impl IntoIterator<Item = u32>, remap_units: Option<&'static Value>) {
    let Some(remap_units) = remap_units.filter(|v| !v.is_null()) else {
        return;
    };
    let key = remap_units as *const Value as usize;
    let types = REMAPS.with(|remaps| {
        remaps
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                remap_units
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(from, to)| {
                        let typ = EnumToken::value(from)?;
                        let target = to.get("typ").and_then(|t| t.as_str()).and_then(EnumToken::value)?;
                        let keep_value = to.get("keepValue").and_then(|v| v.as_bool()).unwrap_or(false);
                        let divisor = if !keep_value && typ == EnumToken::PercentageTokenType { 100.0 } else { 1.0 };
                        Some((typ, target, divisor))
                    })
                    .collect()
            })
            .clone()
    });
    for token in tokens {
        let typ = arena.data_types.get(token);
        let Some(&(_, target, divisor)) = types.iter().find(|(from, _, _)| *from == typ) else {
            continue;
        };
        let value = arena.numeric_value.get(token);
        let length = RENDER_OPTIONS.with(|o| render_value(arena, token, o)).encode_utf16().count();
        arena.reset_token(token, target, TokenValue::Num(value / divisor), None);
        // the value is kept when the equivalent value is longer
        if RENDER_OPTIONS.with(|o| render_value(arena, token, o)).encode_utf16().count() > length {
            arena.reset_token(token, typ, TokenValue::Num(value), None);
        }
    }
}
