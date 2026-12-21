//! Port of `src/parser/utils/config.ts`: the shorthand properties configuration (`src/data/properties.json`).

use std::sync::OnceLock;

/// the configuration of the shorthands (`properties.json`)
pub static PROPERTIES_JSON: &str = include_str!("../../data/properties.json");

/// the properties configuration (`getConfig()`)
pub fn get_config() -> &'static serde_json::Value {
    static CONFIG: OnceLock<serde_json::Value> = OnceLock::new();
    CONFIG.get_or_init(|| serde_json::from_str(PROPERTIES_JSON).expect("properties.json"))
}

/// the groups of the properties configuration (`properties`, `map`, `property`) indexed by name: the lookups of the
/// minifier hash the name once with the fast hasher instead of the json object lookups
pub struct ConfigIndex {
    /// the shorthands whose longhands have the same type, and their longhands
    pub properties: crate::utils::fx::HashMap<&'static str, &'static serde_json::Value>,
    /// the shorthands whose longhands have different types, and their longhands
    pub map: crate::utils::fx::HashMap<&'static str, &'static serde_json::Value>,
    /// the rules of the single properties
    pub property: crate::utils::fx::HashMap<&'static str, &'static serde_json::Value>,
    /// the groups of declarations closed by a property, by property name (`overrides`): the property sets or resets a
    /// longhand of the group
    pub closed_by: crate::utils::fx::HashMap<&'static str, Vec<&'static str>>,
    /// the longhands set by a standard shorthand, expanded recursively, by shorthand (`longhands`). the longhands that
    /// are only reset, the legacy aliases and the vendor prefixed properties are not included
    pub longhands: crate::utils::fx::HashMap<&'static str, Vec<&'static str>>,
    /// the shorthands of a width, a style and a color (`border-top`, `outline`), with the properties that set their
    /// style (`zero`): `none` is minified into `0`
    pub zero: crate::utils::fx::HashMap<&'static str, Vec<&'static str>>,
    /// the groups whose shorthand is closed by a property, by property name (`resets`): the shorthand resets the
    /// property without setting it, see `PropertyMap::close`
    pub resets: crate::utils::fx::HashMap<&'static str, Vec<&'static str>>,
    /// the group of declarations of a property (`groupOf()` of `PropertyList`): the shorthand of a set (`margin` for
    /// `margin-top`), the shorthand of a map (`outline` for `outline-color`), or the parent shorthand of a shorthand
    /// that is merged into another one (`grid-area` for `grid-row`). the properties that are not merged with other
    /// properties are not included
    pub groups: crate::utils::fx::HashMap<&'static str, &'static str>,
}

/// `null`: the value of a missing key (`config[group][name]`)
pub static NULL: serde_json::Value = serde_json::Value::Null;

impl ConfigIndex {
    /// `config[group][name]`: `null` when the name is not defined
    pub fn get(map: &crate::utils::fx::HashMap<&'static str, &'static serde_json::Value>, name: &str) -> &'static serde_json::Value {
        map.get(name).copied().unwrap_or(&NULL)
    }
}

/// the index of the properties configuration
pub fn config_index() -> &'static ConfigIndex {
    static INDEX: OnceLock<ConfigIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let config = get_config();
        let group = |key: &str| {
            config[key].as_object().map(|o| o.iter().map(|(k, v)| (k.as_str(), v)).collect()).unwrap_or_default()
        };
        let mut closed_by: crate::utils::fx::HashMap<&'static str, Vec<&'static str>> = Default::default();
        for (group, properties) in config["overrides"].as_object().into_iter().flatten() {
            for property in properties.as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
                closed_by.entry(property).or_default().push(group.as_str());
            }
        }
        let lists = |key: &str| -> crate::utils::fx::HashMap<&'static str, Vec<&'static str>> {
            config[key]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.as_str(), v.as_array().into_iter().flatten().filter_map(|s| s.as_str()).collect()))
                .collect()
        };
        let mut groups: crate::utils::fx::HashMap<&'static str, &'static str> = Default::default();
        for (name, definition) in config["map"].as_object().into_iter().flatten() {
            // `mapping.map ?? mapping.shorthand`
            if let Some(group) = definition.get("map").filter(|m| !m.is_null()).or_else(|| definition.get("shorthand")).and_then(|v| v.as_str()) {
                groups.insert(name.as_str(), group);
            }
        }
        // the definition of a property takes precedence: `"map" in definition ? definition.map : definition.shorthand`
        for (name, definition) in config["properties"].as_object().into_iter().flatten() {
            let group = match definition.get("map") {
                Some(map) => map.as_str(),
                None => definition.get("shorthand").and_then(|v| v.as_str()),
            };
            match group {
                Some(group) => {
                    groups.insert(name.as_str(), group);
                }
                None => {
                    groups.remove(name.as_str());
                }
            }
        }
        ConfigIndex {
            groups,
            properties: group("properties"),
            map: group("map"),
            property: group("property"),
            closed_by,
            longhands: lists("longhands"),
            zero: lists("zero"),
            resets: lists("resets"),
        }
    })
}
