//! N-API backend: the functions of the native addon, called by `backend.js` of the `css-parser-napi` package. The N-API functions are resolved
//! when node loads the addon (`-undefined dynamic_lookup` on macOS, see `build.rs`), or looked up in the process on
//! windows (see [`napi_functions`]).
//!
//! The exchange buffer and the arena columns are external `ArrayBuffer`s over the rust memory (no copy). A node
//! built with the V8 sandbox refuses external buffers: the column buffers are then copies, the exchange buffer too.

#![allow(non_camel_case_types)]

use rust_css_parser::bindings::{self, EXCHANGE};

/// the allocator of the addon: thread caches make the many small allocations of a call cheap (the system allocator of
/// macos is slow for them)
#[cfg(not(target_os = "windows"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::raw::c_char;
use std::ptr;

type napi_env = *mut c_void;
type napi_value = *mut c_void;
type napi_ref = *mut c_void;
type napi_callback_info = *mut c_void;
type napi_status = i32;
type napi_callback = unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value;
type napi_finalize = unsafe extern "C" fn(napi_env, *mut c_void, *mut c_void);

const NAPI_OK: napi_status = 0;

/// the N-API functions, provided by the host process (node, deno, bun, electron, ...):
///
/// - macOS and the other unix systems: imported, the symbols are resolved when the addon is loaded (`-undefined
///   dynamic_lookup` on macOS, see `build.rs`; the undefined symbols of a shared library on linux)
/// - windows: a library cannot import undefined symbols. the functions are looked up in the executable of the process
///   when they are called for the first time (`GetProcAddress`): no import library (`node.lib`) is linked, the addon
///   works with any host executable (`node.exe`, `electron.exe`, `bun.exe`, ...)
macro_rules! napi_functions {
    ($(fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty;)*) => {
        #[cfg(not(windows))]
        extern "C" {
            $(fn $name($($arg: $ty),*) -> $ret;)*
        }

        $(
            #[cfg(windows)]
            unsafe fn $name($($arg: $ty),*) -> $ret {
                static ADDRESS: std::sync::atomic::AtomicPtr<c_void> = std::sync::atomic::AtomicPtr::new(ptr::null_mut());
                let mut address = ADDRESS.load(std::sync::atomic::Ordering::Relaxed);
                if address.is_null() {
                    address = windows::symbol(concat!(stringify!($name), "\0").as_bytes());
                    ADDRESS.store(address, std::sync::atomic::Ordering::Relaxed);
                }
                // SAFETY: the symbol is the N-API function of the same name, with this signature
                let function: unsafe extern "C" fn($($ty),*) -> $ret = std::mem::transmute(address);
                function($($arg),*)
            }
        )*
    };
}

/// the lookup of the N-API functions on windows, see [`napi_functions`]
#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::os::raw::c_char;
    use std::ptr;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    /// the address of an N-API function (a nul terminated name): exported by the executable of the process, or by
    /// the node library of a process that embeds node (`libnode.dll`, `node.dll`)
    pub(crate) fn symbol(name: &[u8]) -> *mut c_void {
        let libraries: [&str; 2] = ["libnode.dll", "node.dll"];
        // SAFETY: the module handles are not freed (GetModuleHandleW does not increment the reference count), the names
        // are nul terminated
        unsafe {
            let address = GetProcAddress(GetModuleHandleW(ptr::null()), name.as_ptr() as *const c_char);
            if !address.is_null() {
                return address;
            }
            for library in libraries {
                let wide: Vec<u16> = library.encode_utf16().chain(std::iter::once(0)).collect();
                let module = GetModuleHandleW(wide.as_ptr());
                if !module.is_null() {
                    let address = GetProcAddress(module, name.as_ptr() as *const c_char);
                    if !address.is_null() {
                        return address;
                    }
                }
            }
        }
        let name = String::from_utf8_lossy(&name[..name.len() - 1]);
        eprintln!("css-parser-napi: the N-API function {name} is not exported by the process");
        std::process::abort();
    }
}

napi_functions! {
    fn napi_create_function(env: napi_env, name: *const c_char, length: usize, cb: napi_callback, data: *mut c_void, result: *mut napi_value) -> napi_status;
    fn napi_set_named_property(env: napi_env, object: napi_value, name: *const c_char, value: napi_value) -> napi_status;
    fn napi_get_cb_info(env: napi_env, info: napi_callback_info, argc: *mut usize, argv: *mut napi_value, this: *mut napi_value, data: *mut *mut c_void) -> napi_status;
    fn napi_get_value_double(env: napi_env, value: napi_value, result: *mut f64) -> napi_status;
    fn napi_create_double(env: napi_env, value: f64, result: *mut napi_value) -> napi_status;
    fn napi_create_string_latin1(env: napi_env, data: *const c_char, length: usize, result: *mut napi_value) -> napi_status;
    fn napi_create_string_utf8(env: napi_env, data: *const c_char, length: usize, result: *mut napi_value) -> napi_status;
    fn napi_create_external_arraybuffer(env: napi_env, data: *mut c_void, length: usize, finalize: Option<napi_finalize>, hint: *mut c_void, result: *mut napi_value) -> napi_status;
    fn napi_create_arraybuffer(env: napi_env, length: usize, data: *mut *mut c_void, result: *mut napi_value) -> napi_status;
    fn napi_call_function(env: napi_env, recv: napi_value, func: napi_value, argc: usize, argv: *const napi_value, result: *mut napi_value) -> napi_status;
    fn napi_create_reference(env: napi_env, value: napi_value, count: u32, result: *mut napi_ref) -> napi_status;
    fn napi_get_reference_value(env: napi_env, reference: napi_ref, result: *mut napi_value) -> napi_status;
    fn napi_get_undefined(env: napi_env, result: *mut napi_value) -> napi_status;
    fn napi_get_and_clear_last_exception(env: napi_env, result: *mut napi_value) -> napi_status;
    fn napi_is_exception_pending(env: napi_env, result: *mut bool) -> napi_status;
    fn napi_adjust_external_memory(env: napi_env, change_in_bytes: i64, adjusted_value: *mut i64) -> napi_status;

}

thread_local! {
    /// the env of the call being run: the callbacks are called with it
    static ENV: Cell<napi_env> = const { Cell::new(ptr::null_mut()) };
    /// the javascript host function: `(length) => responseLength`
    static HOST: Cell<napi_ref> = const { Cell::new(ptr::null_mut()) };
    /// the javascript host function of the direct callbacks: `(callback, arena, a, b) => result`
    static HOST_DIRECT: Cell<napi_ref> = const { Cell::new(ptr::null_mut()) };
    /// address of the exchange buffer given to javascript: javascript asks for a new buffer when it changes
    static BUFFER_PTR: Cell<*const u8> = const { Cell::new(ptr::null()) };
    /// the external buffers are refused (V8 sandbox): copies are returned
    static NO_EXTERNAL: Cell<bool> = const { Cell::new(false) };
    /// the copy of the exchange buffer when the external buffers are refused
    static COPY: RefCell<napi_ref> = const { RefCell::new(ptr::null_mut()) };
}

unsafe fn args<const N: usize>(env: napi_env, info: napi_callback_info) -> [napi_value; N] {
    let mut argv = [ptr::null_mut(); N];
    let mut argc = N;
    napi_get_cb_info(env, info, &mut argc, argv.as_mut_ptr(), ptr::null_mut(), ptr::null_mut());
    argv
}

unsafe fn number(env: napi_env, value: napi_value) -> f64 {
    let mut n = 0.0;
    napi_get_value_double(env, value, &mut n);
    n
}

unsafe fn js_number(env: napi_env, n: f64) -> napi_value {
    let mut v = ptr::null_mut();
    napi_create_double(env, n, &mut v);
    v
}

unsafe fn js_string(env: napi_env, s: &str) -> napi_value {
    let mut v = ptr::null_mut();
    let data = s.as_ptr() as *const c_char;
    if s.is_ascii() {
        napi_create_string_latin1(env, data, s.len(), &mut v);
    } else {
        napi_create_string_utf8(env, data, s.len(), &mut v);
    }
    v
}

unsafe fn undefined(env: napi_env) -> napi_value {
    let mut v = ptr::null_mut();
    napi_get_undefined(env, &mut v);
    v
}

/// an `ArrayBuffer` over rust memory: external when allowed, a copy otherwise
unsafe fn array_buffer(env: napi_env, data: *const u8, length: usize) -> napi_value {
    let mut result = ptr::null_mut();
    if !NO_EXTERNAL.with(|n| n.get()) && length > 0 {
        if napi_create_external_arraybuffer(env, data as *mut c_void, length, None, ptr::null_mut(), &mut result) == NAPI_OK {
            return result;
        }
        NO_EXTERNAL.with(|n| n.set(true));
    }
    let mut target: *mut c_void = ptr::null_mut();
    napi_create_arraybuffer(env, length, &mut target, &mut result);
    if length > 0 {
        ptr::copy_nonoverlapping(data, target as *mut u8, length);
    }
    result
}

fn host_call(request: &[u8]) -> Vec<u8> {
    bindings::write_exchange(request);
    let env = ENV.with(|e| e.get());
    // SAFETY: called while a javascript call runs (the env is valid); the host function is referenced
    unsafe {
        let mut function = ptr::null_mut();
        napi_get_reference_value(env, HOST.with(|h| h.get()), &mut function);
        let changed = buffer_changed();
        let argv = [js_number(env, request.len() as f64), js_number(env, changed as u8 as f64)];
        let mut result = ptr::null_mut();
        napi_call_function(env, undefined(env), function, 2, argv.as_ptr(), &mut result);
        let mut pending = false;
        napi_is_exception_pending(env, &mut pending);
        if pending {
            let mut exception = ptr::null_mut();
            napi_get_and_clear_last_exception(env, &mut exception);
            let mut out = Vec::new();
            bindings::value::Val::Error(std::rc::Rc::from("javascript callback threw")).encode(&mut out);
            return out;
        }
        let length = number(env, result) as usize;
        EXCHANGE.with(|e| { let b = e.borrow(); b[..length.min(b.len())].to_vec() })
    }
}

/// run a callback that receives node ids, see `bindings::direct`. the exceptions are caught by the host function
fn host_direct(callback: u32, arena: u32, a: u32, b: u32) -> f64 {
    let env = ENV.with(|e| e.get());
    // SAFETY: called while a javascript call runs (the env is valid); the host function is referenced
    unsafe {
        let mut function = ptr::null_mut();
        napi_get_reference_value(env, HOST_DIRECT.with(|h| h.get()), &mut function);
        let argv = [js_number(env, callback as f64), js_number(env, arena as f64), js_number(env, a as f64), js_number(env, b as f64)];
        let mut result = ptr::null_mut();
        if napi_call_function(env, undefined(env), function, 4, argv.as_ptr(), &mut result) != NAPI_OK {
            // the thread is being terminated
            return 0.0;
        }
        number(env, result)
    }
}

/// true when the exchange buffer moved since javascript received it
fn buffer_changed() -> bool {
    EXCHANGE.with(|e| e.borrow().as_ptr()) != BUFFER_PTR.with(|p| p.get())
}

/// `buffer(capacity)`: the exchange buffer, at least `capacity` bytes
unsafe extern "C" fn buffer(env: napi_env, info: napi_callback_info) -> napi_value {
    let [capacity] = args::<1>(env, info);
    let capacity = number(env, capacity) as usize;
    let (data, length) = EXCHANGE.with(|e| {
        let mut buffer = e.borrow_mut();
        if buffer.len() < capacity.max(1 << 16) {
            buffer.resize(capacity.max(1 << 16), 0);
        }
        (buffer.as_ptr(), buffer.len())
    });
    BUFFER_PTR.with(|p| p.set(data));
    array_buffer(env, data, length)
}

/// `call(length)`: run the call encoded in the exchange buffer. returns the result length, negative when the buffer
/// moved (javascript asks for the new buffer)
unsafe extern "C" fn call(env: napi_env, info: napi_callback_info) -> napi_value {
    let [length] = args::<1>(env, info);
    let length = number(env, length) as usize;
    let previous = ENV.with(|e| e.replace(env));
    let copied = NO_EXTERNAL.with(|n| n.get());
    let result = bindings::call(length);
    ENV.with(|e| e.set(previous));
    // the memory of the arenas created or released by the call: V8 schedules the garbage collection (and the release
    // of the arenas by the finalization registry of bindings/ast/arena.js) according to it
    let change = bindings::take_external_memory();
    if change != 0 {
        let mut adjusted = 0i64;
        napi_adjust_external_memory(env, change, &mut adjusted);
    }
    let moved = buffer_changed() || copied;
    js_number(env, if moved { -(result as f64) - 1.0 } else { result as f64 })
}

/// `direct(method, arena, a, b)`: run a method whose arguments are numbers, see `bindings::direct`. a negative result
/// is `-(2 * length + moved)`: the value is in the exchange buffer, `moved` is 1 when javascript asks for the new
/// buffer. a string is returned as is
unsafe extern "C" fn direct(env: napi_env, info: napi_callback_info) -> napi_value {
    let [method, arena, a, b] = args::<4>(env, info);
    let previous = ENV.with(|e| e.replace(env));
    let result = bindings::direct::direct(number(env, method) as u32, number(env, arena) as u32, number(env, a), number(env, b));
    ENV.with(|e| e.set(previous));
    let result = match result {
        bindings::direct::DirectResult::Number(n) if n >= 0.0 => return js_number(env, n),
        bindings::direct::DirectResult::Number(n) => n,
        bindings::direct::DirectResult::Text(s) => return js_string(env, &s),
    };
    let moved = buffer_changed() || NO_EXTERNAL.with(|n| n.get());
    js_number(env, 2.0 * result - moved as u8 as f64)
}

/// `setHost(fn, direct)`: the javascript functions that run the callbacks
unsafe extern "C" fn set_host(env: napi_env, info: napi_callback_info) -> napi_value {
    let [function, direct] = args::<2>(env, info);
    for (function, host) in [(function, &HOST), (direct, &HOST_DIRECT)] {
        let mut reference = ptr::null_mut();
        napi_create_reference(env, function, 1, &mut reference);
        host.with(|h| h.set(reference));
    }
    bindings::set_host_call(host_call);
    bindings::direct::set_host_direct(host_direct);
    undefined(env)
}

/// `column(handle, index)`: an `ArrayBuffer` over a column of an arena
unsafe extern "C" fn column(env: napi_env, info: napi_callback_info) -> napi_value {
    let [handle, index] = args::<2>(env, info);
    let (handle, index) = (number(env, handle) as u32, number(env, index) as u32);
    let Ok(arena) = bindings::arena_of(handle) else {
        return undefined(env);
    };
    let (data, length) = arena.column_raw(index);
    let size = match index {
        0 | 13 => 1,
        10 | 14 => 8,
        _ => 4,
    };
    array_buffer(env, data, length * size)
}

/// `generation(handle)`: the generation counter of an arena (an `ArrayBuffer` of 4 bytes)
unsafe extern "C" fn generation(env: napi_env, info: napi_callback_info) -> napi_value {
    let [handle] = args::<1>(env, info);
    let Ok(arena) = bindings::arena_of(number(env, handle) as u32) else {
        return undefined(env);
    };
    array_buffer(env, arena.generation_ptr() as *const u8, 4)
}

unsafe extern "C" fn free_output(_env: napi_env, _data: *mut c_void, hint: *mut c_void) {
    drop(Box::from_raw(hint as *mut Vec<u8>));
}

/// `output(id)`: the `ArrayBuffer` of a buffer given by rust. it owns the rust memory (no copy)
unsafe extern "C" fn output(env: napi_env, info: napi_callback_info) -> napi_value {
    let [id] = args::<1>(env, info);
    let Some(bytes) = bindings::take_output(number(env, id) as u32) else {
        return undefined(env);
    };
    if !NO_EXTERNAL.with(|n| n.get()) && !bytes.is_empty() {
        let boxed = Box::new(bytes);
        let (data, length) = (boxed.as_ptr() as *mut c_void, boxed.len());
        let hint = Box::into_raw(boxed) as *mut c_void;
        let mut result = ptr::null_mut();
        if napi_create_external_arraybuffer(env, data, length, Some(free_output), hint, &mut result) == NAPI_OK {
            return result;
        }
        NO_EXTERNAL.with(|n| n.set(true));
        let bytes = Box::from_raw(hint as *mut Vec<u8>);
        return array_buffer(env, bytes.as_ptr(), bytes.len());
    }
    array_buffer(env, bytes.as_ptr(), bytes.len())
}

/// `external()`: true when the buffers are views of the rust memory (false: copies)
unsafe extern "C" fn external(env: napi_env, _info: napi_callback_info) -> napi_value {
    js_number(env, (!NO_EXTERNAL.with(|n| n.get())) as u8 as f64)
}

unsafe fn export(env: napi_env, exports: napi_value, name: &[u8], cb: napi_callback) {
    let mut function = ptr::null_mut();
    napi_create_function(env, name.as_ptr() as *const c_char, name.len() - 1, cb, ptr::null_mut(), &mut function);
    napi_set_named_property(env, exports, name.as_ptr() as *const c_char, function);
}

/// module initialization: called by node when the addon is loaded
#[no_mangle]
pub unsafe extern "C" fn napi_register_module_v1(env: napi_env, exports: napi_value) -> napi_value {
    export(env, exports, b"buffer\0", buffer);
    export(env, exports, b"call\0", call);
    export(env, exports, b"direct\0", direct);
    export(env, exports, b"setHost\0", set_host);
    export(env, exports, b"column\0", column);
    export(env, exports, b"generation\0", generation);
    export(env, exports, b"external\0", external);
    export(env, exports, b"output\0", output);
    exports
}
