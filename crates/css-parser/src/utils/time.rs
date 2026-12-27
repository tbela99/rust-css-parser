//! `performance.now()`: milliseconds. native: a monotonic clock, wasm: the host clock (imported `css_now`)

#[cfg(not(target_arch = "wasm32"))]
/// the current time, in milliseconds
pub fn now() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

#[cfg(target_arch = "wasm32")]
pub fn now() -> f64 {
    #[link(wasm_import_module = "env")]
    extern "C" {
        fn css_now() -> f64;
    }
    // SAFETY: the host provides `css_now`
    unsafe { css_now() }
}

/// `${ms.toFixed(2)}ms`
pub fn format_ms(ms: f64) -> String {
    format!("{}ms", crate::utils::number::to_fixed(ms, 2))
}

/// a duration of the statistics, in milliseconds: formatted (`${ms.toFixed(2)}ms`) only when it is read as text. the
/// bindings send the number, javascript formats it. not measured (the default): `0ms`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Millis(pub f64);

impl Millis {
    /// a duration that is not measured: `0ms`
    pub const UNSET: Millis = Millis(f64::NAN);

    /// the duration in milliseconds, `None` when it is not measured
    pub fn ms(self) -> Option<f64> {
        (!self.0.is_nan()).then_some(self.0)
    }
}

impl Default for Millis {
    fn default() -> Self {
        Millis::UNSET
    }
}

impl std::fmt::Display for Millis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.ms() {
            Some(ms) => write!(f, "{}ms", crate::utils::number::to_fixed(ms, 2)),
            None => f.write_str("0ms"),
        }
    }
}
