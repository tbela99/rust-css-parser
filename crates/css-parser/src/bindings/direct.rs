//! Direct calls: the calls whose arguments are numbers (a node id, a string id) and the callbacks that receive
//! node ids (visitors, predicates of `find()`). There is one call per node: the numbers are passed as arguments and the
//! small results are returned as a number, nothing is encoded in the exchange buffer.
//!
//! A result is a number (see [`Val`] for the encoded values):
//!
//! | result | value |
//! |--------|-------|
//! | 0 | undefined |
//! | 1 | null |
//! | 2 / 3 | false / true |
//! | n + 4 | the integer n, positive or 0 |
//! | -length | a value of `length` bytes encoded in the exchange buffer: strings, arrays, objects, errors, ... |

use super::value::Val;
use super::{api, arena_handle, arena_of, call_js, EXCHANGE};
use crate::ast::arena::{is_node_object_type, is_numeric_token_type, is_structured_token_type, structured_fields, AstArena};
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken};
use crate::host::HostError;
use crate::types::SourceLocation;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// the backend function that runs a callback: `(callback, arena handle or 0, a, b or 0)`
pub type HostDirect = fn(u32, u32, u32, u32) -> f64;

/// the result of a direct call
pub enum DirectResult {
    /// see the module documentation
    Number(f64),
    /// a string: the N-API backend creates the javascript string, the WASM backend encodes it (see [`write_string`])
    Text(Rc<str>),
}

/// the integers returned as a number: they are exact with the offset of the result
const MAX_INTEGER: f64 = 4503599627370496.0;

/// a method of the direct calls
#[derive(Clone)]
enum Method {
    Name,
    Value,
    Unit,
    String,
    ToPlainObject,
    /// a property of the `AstArenaNode` views
    NodeGet(Rc<str>),
    /// a method of the arenas: see `arena_method()`
    Arena(Rc<str>),
}

thread_local! {
    static METHODS: RefCell<Vec<Method>> = const { RefCell::new(Vec::new()) };
    static HOST_DIRECT: Cell<Option<HostDirect>> = const { Cell::new(None) };
}

/// install the backend function that runs the callbacks
pub fn set_host_direct(f: HostDirect) {
    HOST_DIRECT.with(|h| h.set(Some(f)));
}

/// the code of a method, see [`direct`]: javascript asks for it once per method
pub(super) fn direct_method(name: &str) -> u32 {
    let method = match name {
        "getName" | "getSelector" => Method::Name,
        "getValue" | "str" => Method::Value,
        "getUnit" => Method::Unit,
        "resolveString" => Method::String,
        "toPlainObject" | "nodeJSON" => Method::ToPlainObject,
        _ => match name.strip_prefix("nodeGet.") {
            Some(key) => Method::NodeGet(Rc::from(key)),
            None => Method::Arena(Rc::from(name)),
        },
    };
    METHODS.with(|m| {
        let mut methods = m.borrow_mut();
        methods.push(method);
        methods.len() as u32 - 1
    })
}

/// write a value at the start of the exchange buffer. returns the result of its length
fn write(f: impl FnOnce(&mut Vec<u8>)) -> f64 {
    EXCHANGE.with(|e| {
        let mut buffer = e.borrow_mut();
        let size = buffer.len();
        buffer.clear();
        f(&mut buffer);
        let length = buffer.len();
        if length < size {
            // SAFETY: the buffer was not reallocated (its capacity is at least `size`), its first `size` bytes are
            // initialized. javascript keeps a view of the whole length
            unsafe { buffer.set_len(size) };
        }
        -(length as f64)
    })
}

/// encode a string in the exchange buffer
pub fn write_string(s: &str) -> f64 {
    write(|out| {
        out.push(5);
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    })
}

fn result_of(value: Val) -> f64 {
    match value {
        Val::Undefined => 0.0,
        Val::Null => 1.0,
        Val::Bool(b) => 2.0 + b as u8 as f64,
        Val::Num(n) if n >= 0.0 && n < MAX_INTEGER && n.fract() == 0.0 && !n.is_sign_negative() => n + 4.0,
        value => write(|out| value.encode(out)),
    }
}

/// the result of a direct call: a string is not encoded
fn direct_result(value: Val) -> DirectResult {
    match value {
        Val::Str(s) => DirectResult::Text(s),
        value => DirectResult::Number(result_of(value)),
    }
}

/// an argument: a missing argument is `NaN`
fn id(n: f64) -> u32 {
    // NaN and the negative numbers are 0
    n as u32
}

/// run a method with at most two numbers, the missing arguments are `NaN`. returns a result, see the module
/// documentation. a panic is returned as an error
pub fn direct(method: u32, arena: u32, a: f64, b: f64) -> DirectResult {
    let Some(method) = METHODS.with(|m| m.borrow().get(method as usize).cloned()) else {
        return direct_result(Val::Error(Rc::from("unknown method")));
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&method, arena, a, b)));
    match result {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => direct_result(Val::Error(Rc::from(error.0.as_str()))),
        Err(panic) => direct_result(super::panic_error(panic, "a direct call")),
    }
}

fn run(method: &Method, arena: u32, a: f64, b: f64) -> Result<DirectResult, HostError> {
    let arena = arena_of(arena)?;
    Ok(match method {
        Method::Name => DirectResult::Text(arena.get_name(id(a)).into()),
        Method::Value => DirectResult::Text(arena.get_value(id(a)).into()),
        Method::Unit => DirectResult::Text(arena.get_unit(id(a)).into()),
        Method::String => DirectResult::Text(arena.resolve_string(id(a)).into()),
        Method::ToPlainObject => DirectResult::Number(write(|out| encode_node(&arena, id(a), out))),
        Method::NodeGet(key) => direct_result(api::node_get(&arena, id(a), key)),
        Method::Arena(name) => {
            let mut args = vec![Val::Arena(arena_handle(&arena))];
            args.extend([a, b].into_iter().take_while(|n| !n.is_nan()).map(Val::Num));
            direct_result(api::arena_method(name, &args)?)
        }
    })
}

/// call a javascript callback with node ids: `callback(arena, a)`, or `callback(arena, a, b)` when `b` is not 0
pub fn call_js_direct(callback: u32, arena: Option<&Rc<AstArena>>, a: u32, b: u32) -> Result<Val, HostError> {
    let Some(host) = HOST_DIRECT.with(|h| h.get()) else {
        let mut args = vec![Val::Num(a as f64)];
        if b != 0 {
            args.push(Val::Num(b as f64));
        }
        return call_js(callback, arena, args);
    };
    let result = host(callback, arena.map_or(0, arena_handle), a, b);
    Ok(if result >= 4.0 {
        Val::Num(result - 4.0)
    } else if result >= 0.0 {
        match result as u32 {
            0 => Val::Undefined,
            1 => Val::Null,
            n => Val::Bool(n == 3),
        }
    } else {
        let length = -result as usize;
        match EXCHANGE.with(|e| Val::decode(&e.borrow()[..length], &mut 0)) {
            Val::Error(message) => return Err(HostError(message.to_string())),
            value => value,
        }
    })
}

// ---- plain objects ---------------------------------------------------------------------------------------------------

/// the keys of the plain nodes: they are encoded as their index. the list is sent to javascript once (`plainKeys`)
pub const PLAIN_KEYS: [&str; 20] = [
    "sel", "nam", "val", "chi", "loc", "state", "tokens", "errors", "raw", "optimized", "op", "sign", "l", "r", "cal", "attr", "unit", "kin", "op1", "op2",
];

const fn key(name: &str) -> u8 {
    let name = name.as_bytes();
    let mut i = 0;
    while i < PLAIN_KEYS.len() {
        let key = PLAIN_KEYS[i].as_bytes();
        if key.len() == name.len() {
            let mut j = 0;
            while j < key.len() && key[j] == name[j] {
                j += 1;
            }
            if j == key.len() {
                return i as u8;
            }
        }
        i += 1;
    }
    panic!("not a key of the plain nodes")
}

/// the encoder of a plain node: tag 15, the type, the number of keys, then the keys (index) and their values. a key may
/// be written again: the last value is used, like an assignment
struct Node<'a> {
    out: &'a mut Vec<u8>,
    count: usize,
}

impl<'a> Node<'a> {
    fn new(out: &'a mut Vec<u8>, typ: u8) -> Self {
        out.extend_from_slice(&[15, typ, 0]);
        let count = out.len() - 1;
        Self { out, count }
    }

    fn key(&mut self, key: u8) -> &mut Vec<u8> {
        self.out[self.count] += 1;
        self.out.push(key);
        self.out
    }

    fn string(&mut self, key: u8, s: &str) {
        let out = self.key(key);
        out.push(5);
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn number(&mut self, key: u8, n: f64) {
        Val::Num(n).encode(self.key(key));
    }

    fn integer(&mut self, key: u8, n: u32) {
        let out = self.key(key);
        out.push(16);
        out.extend_from_slice(&n.to_le_bytes());
    }

    fn null(&mut self, key: u8) {
        self.key(key).push(1);
    }

    fn plain(&mut self, key: u8, value: &crate::plain::Plain) {
        Val::from_plain(value).encode(self.key(key));
    }

    fn location(&mut self, key: u8, location: Option<SourceLocation>) {
        match location {
            None => self.null(key),
            Some(l) => {
                let out = self.key(key);
                out.push(17);
                for n in [l.sta, l.end, l.src_id] {
                    out.extend_from_slice(&n.to_le_bytes());
                }
            }
        }
    }

    /// the nodes of a linked list
    fn list(&mut self, key: u8, arena: &AstArena, first: u32, encode: fn(&AstArena, u32, &mut Vec<u8>)) {
        let out = self.key(key);
        out.push(7);
        let position = out.len();
        out.extend_from_slice(&[0; 4]);
        let mut count = 0u32;
        let mut id = first;
        while id != 0 {
            encode(arena, id, out);
            count += 1;
            id = arena.next_sibling.get(id);
        }
        out[position..position + 4].copy_from_slice(&count.to_le_bytes());
    }
}

/// encode [`AstArena::to_plain_object`] without creating it
pub(super) fn encode_node(arena: &AstArena, id: u32, out: &mut Vec<u8>) {
    let typ = arena.data_types.get(id);
    if !is_node_object_type(typ) {
        return encode_token(arena, id, out);
    }
    let flags = arena.flags.get(id);
    let mut node = Node::new(out, typ);
    match typ {
        EnumToken::StyleSheetNodeType => {}
        EnumToken::RuleNodeType | EnumToken::KeyframesRuleNodeType => node.string(const { key("sel") }, &arena.get_name(id)),
        EnumToken::AtRuleNodeType | EnumToken::KeyframesAtRuleNodeType => {
            node.string(const { key("nam") }, &arena.get_name(id));
            node.string(const { key("val") }, &arena.get_value(id));
        }
        EnumToken::CommentNodeType | EnumToken::CDOCOMMNodeType => node.string(const { key("val") }, &arena.get_value(id)),
        _ => {
            node.string(const { key("nam") }, &arena.get_name(id));
            node.list(const { key("val") }, arena, arena.first_token.get(id), encode_token);
        }
    }
    if flags & EnumAstNodeStatus::HasChildren != 0 {
        node.list(const { key("chi") }, arena, arena.first_child.get(id), encode_node);
    }
    if flags & EnumAstNodeStatus::HasLocation != 0 {
        node.location(const { key("loc") }, arena.get_location(id));
    }
    if flags & EnumAstNodeStatus::StateMask != 0 {
        node.integer(const { key("state") }, flags & EnumAstNodeStatus::StateMask);
    }
    if flags & EnumAstNodeStatus::HasValues == 0 && arena.first_token.get(id) != 0 {
        node.list(const { key("tokens") }, arena, arena.first_token.get(id), encode_token);
    }
    // rare: the errors and the selectors kept by the minifier
    if arena.has_plain_extras(id) {
        for (name, value) in arena.plain_extras(id) {
            node.plain(key(name), &value);
        }
    }
}

/// encode [`AstArena::token_to_object`] without creating it
fn encode_token(arena: &AstArena, id: u32, out: &mut Vec<u8>) {
    let typ = arena.data_types.get(id);
    let mut token = Node::new(out, typ);
    if arena.name.get(id) != 0 {
        token.string(const { key("nam") }, &arena.get_name(id));
    }
    if typ == EnumToken::BinaryExpressionTokenType {
        token.number(const { key("op") }, arena.numeric_value.get(id));
    } else if typ == EnumToken::UnaryExpressionTokenType {
        token.number(const { key("sign") }, arena.numeric_value.get(id));
        match arena.first_child.get(id) {
            0 => token.null(const { key("val") }),
            child => encode_token(arena, child, token.key(const { key("val") })),
        }
    } else if typ == EnumToken::FractionTokenType {
        encode_token(arena, arena.first_child.get(id), token.key(const { key("l") }));
        encode_token(arena, arena.last_child.get(id), token.key(const { key("r") }));
    } else if is_numeric_token_type(typ) {
        match arena.get_fraction(id) {
            0 => token.number(const { key("val") }, arena.numeric_value.get(id)),
            fraction => encode_token(arena, fraction, token.key(const { key("val") })),
        }
    } else if arena.string_value.get(id) != 0 || typ == EnumToken::IdenTokenType || typ == EnumToken::StringTokenType {
        token.string(const { key("val") }, &arena.get_value(id));
    }
    if arena.unit.get(id) != 0 {
        let name = match typ {
            EnumToken::ColorTokenType => const { key("cal") },
            EnumToken::MatchExpressionTokenType => const { key("attr") },
            _ => const { key("unit") },
        };
        token.string(name, &arena.get_unit(id));
    }
    if typ == EnumToken::ColorTokenType && arena.color_type.get(id) != ColorType::NONE {
        token.integer(const { key("kin") }, arena.color_type.get(id) as u32);
    }
    if arena.first_token.get(id) != 0 {
        let name = match typ {
            EnumToken::DeclarationNodeType | EnumToken::CssVariableTokenType | EnumToken::CssVariableImportTokenType => const { key("val") },
            _ => const { key("chi") },
        };
        token.list(name, arena, arena.first_token.get(id), encode_token);
    }
    if is_structured_token_type(typ) {
        for (name, field, single) in structured_fields(typ) {
            let Some(list) = arena.get_child_at(id, field) else {
                continue;
            };
            let first = arena.first_token.get(list);
            if !single {
                token.list(key(name), arena, first, encode_token);
            } else if first == 0 {
                token.null(key(name));
            } else {
                encode_token(arena, first, token.key(key(name)));
            }
        }
    }
    if arena.flags.get(id) & EnumAstNodeStatus::HasLocation != 0 {
        token.location(const { key("loc") }, arena.get_location(id));
    }
}
