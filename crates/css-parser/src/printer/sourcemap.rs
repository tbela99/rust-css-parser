//! Port of `src/printer/sourcemap.ts`: generate and parse source maps.

use super::lib::codec::{decode, encode};
use crate::parser::utils::base64::to_base64;
use crate::plain::{Plain, PlainObject};
use base64::Engine;
use crate::utils::fx::{HashMap, HashSet};
use std::rc::Rc;

/// `SourceMapObject`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceMapObject {
    /// Source map version
    pub version: u32,
    /// Source file
    pub file: Option<String>,
    /// Source root
    pub source_root: Option<String>,
    /// Source files
    pub sources: Vec<Option<Rc<str>>>,
    /// Source files content
    pub sources_content: Vec<Option<Rc<str>>>,
    /// Variable names
    pub names: Option<Vec<String>>,
    /// Mappings
    pub mappings: String,
}

impl SourceMapObject {
    /// plain object (`toJSON()`): version, sources, sourcesContent, mappings
    pub fn to_plain(&self) -> Plain {
        let mut o = PlainObject::new();
        o.set("version", self.version);
        o.set("sources", Plain::Array(self.sources.iter().map(|s| Plain::from(s.clone())).collect()));
        o.set("sourcesContent", Plain::Array(self.sources_content.iter().map(|s| Plain::from(s.clone())).collect()));
        o.set("mappings", self.mappings.as_str());
        Plain::Object(o)
    }

    /// Convert to JSON object
    pub fn to_json(&self) -> String {
        self.to_plain().to_json()
    }

    /// a source map from its json
    pub fn from_json(value: &serde_json::Value) -> Self {
        let strings = |key: &str| -> Vec<Option<Rc<str>>> {
            value[key].as_array().map(|a| a.iter().map(|s| s.as_str().map(Rc::from)).collect()).unwrap_or_default()
        };
        SourceMapObject {
            version: value["version"].as_u64().unwrap_or(3) as u32,
            file: value["file"].as_str().map(String::from),
            source_root: value["sourceRoot"].as_str().map(String::from),
            sources: strings("sources"),
            sources_content: strings("sourcesContent"),
            names: value["names"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()),
            mappings: value["mappings"].as_str().unwrap_or("").to_string(),
        }
    }
}

/// a line of the map: segments, in insertion order: `[column]` or `[column, source, line, column]`. the positions are
/// absolute and start at 0, they are encoded as deltas by `to_json()`
type Line = Vec<Vec<i64>>;

/// map keyed by line, iterated in insertion order (javascript `Map`)
#[derive(Clone, Debug, Default)]
struct LineMapOrdered {
    order: Vec<i64>,
    lines: HashMap<i64, Line>,
}

impl LineMapOrdered {
    fn set(&mut self, line: i64, value: Line) {
        if !self.lines.contains_key(&line) {
            self.order.push(line);
        }
        self.lines.insert(line, value);
    }

    fn get(&self, line: i64) -> Option<&Line> {
        self.lines.get(&line)
    }

    fn push(&mut self, line: i64, segment: Vec<i64>) {
        if let Some(segments) = self.lines.get_mut(&line) {
            segments.push(segment);
        } else {
            self.set(line, vec![segment]);
        }
    }

    fn clear(&mut self) {
        self.order.clear();
        self.lines.clear();
    }

    fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// a source map: `[file, line, column, content]` lookups, json / data url output
#[derive(Clone, Debug)]
pub struct SourceMap {
    keys: HashSet<(i64, i64, i64, i64, i64)>,
    version: u32,
    sources_map: Vec<i64>,
    sources_content: Vec<Option<Rc<str>>>,
    sources: Vec<Option<Rc<str>>>,
    map: LineMapOrdered,
    reverse_map: LineMapOrdered,
    line: i64,
}

impl Default for SourceMap {
    fn default() -> Self {
        Self::new()
    }
}

/// `decodeURIComponent()`
fn decode_uri_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl SourceMap {
    /// an empty source map
    pub fn new() -> Self {
        Self {
            keys: HashSet::default(),
            version: 3,
            sources_map: Vec::new(),
            sources_content: Vec::new(),
            sources: Vec::new(),
            map: LineMapOrdered::default(),
            reverse_map: LineMapOrdered::default(),
            line: -1,
        }
    }

    /// parse a source map: json, or a `data:` url (base64 or url encoded)
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut text = source.to_string();
        if source.starts_with("data:") {
            let offset = source.find(',').map_or(0, |i| i + 1);
            let data = &source[offset..];
            text = if source[..offset].ends_with(";base64,") {
                let decoded = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| e.to_string())?;
                String::from_utf8_lossy(&decoded).into_owned()
            } else {
                decode_uri_component(data)
            };
        }
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(Self::from_object(&SourceMapObject::from_json(&value)))
    }

    /// a source map from a source map object
    pub fn from_object(object: &SourceMapObject) -> Self {
        let mut map = Self::new();
        map.sources = object.sources.clone();
        map.sources_content = object.sources_content.clone();
        // the ids of the sources added later follow the sources of the input source map
        map.sources_map = vec![-1; map.sources.len()];
        // the fields are relative to the previous segment, across the lines
        let (mut source, mut ln, mut col) = (0, 0, 0);
        for (index, line) in object.mappings.split(';').enumerate() {
            map.line = index as i64;
            // the generated column is relative to the previous segment of the line
            let mut column = 0;
            for segment in line.split(',').map(decode) {
                if segment.is_empty() {
                    continue;
                }
                column += segment[0];
                if segment.len() < 4 {
                    map.map.push(index as i64, vec![column]);
                    continue;
                }
                source += segment[1];
                ln += segment[2];
                col += segment[3];
                // the names (fifth field) are not used
                map.map.push(index as i64, vec![column, source, ln, col]);
            }
        }
        map.compute_positions();
        map
    }

    /// add a source
    pub fn add_source_content(&mut self, id: i64, file_name: Option<&str>, content: Option<&str>) {
        if self.sources_map.contains(&id) {
            return;
        }
        self.sources_map.push(id);
        self.sources.push(file_name.filter(|f| !f.is_empty()).map(Rc::from));
        self.sources_content.push(content.filter(|c| !c.is_empty()).map(Rc::from));
    }

    /// add mappings `[newLine, newColumn, srcId, ln, col]`
    pub fn add(&mut self, maps: &[[i64; 5]]) -> Result<(), String> {
        // the positions are computed again by find()
        self.reverse_map.clear();
        for &[new_line, new_column, src_id, ln, col] in maps {
            let key = (src_id, ln, col, new_line, new_column);
            if !self.keys.insert(key) {
                continue;
            }
            let line = new_line - 1;
            if line > self.line {
                self.line = line;
            }
            let src_index = self
                .sources_map
                .iter()
                .position(|&s| s == src_id)
                .ok_or_else(|| format!("Source file {} not added to sourcemap", src_id))? as i64;
            self.map.push(line, vec![0.max(new_column - 1), src_index, ln - 1, col - 1]);
        }
        Ok(())
    }

    /// compute the original positions
    pub fn compute_positions(&mut self) {
        self.reverse_map.clear();
        for &line in &self.map.order {
            let mut segments = self.map.lines[&line].clone();
            segments.sort_by_key(|segment| segment[0]);
            self.reverse_map.set(line, segments);
        }
    }

    /// original sources, lines and columns of a position: `[source, line, column, content]`
    pub fn find(&mut self, line: i64, column: i64) -> Option<Vec<(Option<Rc<str>>, i64, i64, Option<Rc<str>>)>> {
        if self.reverse_map.is_empty() {
            self.compute_positions();
        }
        let line = line - 1;
        let records = self.reverse_map.get(line)?;
        let column = column - 1;
        let mut result = Vec::new();
        for record in records {
            // a segment without source does not have an original position
            if record.len() == 1 || record[0] < column {
                continue;
            }
            if record[0] > column {
                break;
            }
            let index = record.get(1).copied().unwrap_or(0) as usize;
            result.push((
                self.sources.get(index).cloned().flatten(),
                record.get(2).copied().unwrap_or(0) + 1,
                record.get(3).copied().unwrap_or(0) + 1,
                self.sources_content.get(index).cloned().flatten(),
            ));
        }
        if result.is_empty() {
            None
        } else {
            Some(result)
        }
    }

    /// data url
    pub fn to_url(&self) -> String {
        format!("data:application/json;charset=utf-8;base64,{}", to_base64(&self.to_json().to_json()))
    }

    /// source map object
    pub fn to_json(&self) -> SourceMapObject {
        let mut mappings: Vec<String> = Vec::new();
        // the fields are relative to the previous segment, across the lines
        let (mut source, mut ln, mut col) = (0, 0, 0);
        for i in 0..=self.line {
            let Some(segments) = self.map.get(i) else {
                mappings.push(String::new());
                continue;
            };
            let mut segments: Vec<&Vec<i64>> = segments.iter().collect();
            segments.sort_by_key(|segment| segment[0]);
            // the generated column is relative to the previous segment of the line
            let mut column = 0;
            let mut line = String::new();
            for segment in segments {
                let mut fields = vec![segment[0] - column];
                column = segment[0];
                if segment.len() > 1 {
                    fields.extend([segment[1] - source, segment[2] - ln, segment[3] - col]);
                    (source, ln, col) = (segment[1], segment[2], segment[3]);
                }
                if !line.is_empty() {
                    line.push(',');
                }
                line.push_str(&encode(&fields));
            }
            mappings.push(line);
        }
        SourceMapObject {
            version: self.version,
            sources: self.sources.clone(),
            sources_content: self.sources_content.clone(),
            mappings: mappings.join(";"),
            ..Default::default()
        }
    }
}
