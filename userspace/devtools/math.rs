#![no_std]

extern crate libm;

macro_rules! unary {
    ($ty:ty => $($name:ident),*) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name(x: $ty) -> $ty {
            libm::$name(x)
        }
    )*};
}

macro_rules! binary {
    ($ty:ty => $($name:ident),*) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name(x: $ty, y: $ty) -> $ty {
            libm::$name(x, y)
        }
    )*};
}

unary!(f64 =>
    acos, acosh, asin, asinh, atan, atanh, cbrt, ceil, cos, cosh, erf, erfc, exp, exp2,
    expm1, fabs, floor, lgamma, log, log1p, log10, log2, rint, round, sin, sinh, sqrt,
    tan, tanh, tgamma, trunc
);
unary!(f32 =>
    acosf, acoshf, asinf, asinhf, atanf, atanhf, cbrtf, ceilf, cosf, coshf, erff, erfcf, expf,
    exp2f, expm1f, fabsf, floorf, lgammaf, logf, log1pf, log10f, log2f, rintf, roundf,
    sinf, sinhf, sqrtf, tanf, tanhf, tgammaf, truncf
);
binary!(f64 =>
    atan2, copysign, fdim, fmax, fmin, fmod, hypot, nextafter, pow, remainder
);
binary!(f32 =>
    atan2f, copysignf, fdimf, fmaxf, fminf, fmodf, hypotf, nextafterf, powf, remainderf
);

macro_rules! math_abi {
    ($ty:ty, $fma:ident, $ilogb:ident, $scale:ident, $ldexp:ident,
     $frexp:ident, $modf:ident, $sincos:ident) => {
        #[unsafe(no_mangle)]
        extern "C" fn $fma(x: $ty, y: $ty, z: $ty) -> $ty {
            libm::$fma(x, y, z)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $ilogb(x: $ty) -> i32 {
            libm::$ilogb(x)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $scale(x: $ty, n: i32) -> $ty {
            libm::$scale(x, n)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $ldexp(x: $ty, exponent: i32) -> $ty {
            libm::$ldexp(x, exponent)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $frexp(x: $ty, exponent: &mut i32) -> $ty {
            let (fraction, shift) = libm::$frexp(x);
            *exponent = shift;
            fraction
        }
        #[unsafe(no_mangle)]
        extern "C" fn $modf(x: $ty, integer: &mut $ty) -> $ty {
            let (fraction, whole) = libm::$modf(x);
            *integer = whole;
            fraction
        }
        #[unsafe(no_mangle)]
        extern "C" fn $sincos(x: $ty, sine: &mut $ty, cosine: &mut $ty) {
            (*sine, *cosine) = libm::$sincos(x);
        }
    };
}

math_abi!(f64, fma, ilogb, scalbn, ldexp, frexp, modf, sincos);
math_abi!(f32, fmaf, ilogbf, scalbnf, ldexpf, frexpf, modff, sincosf);

// LP64: both long and long long are signed 64-bit. CVTSD2SI honors
// the caller's MXCSR rounding mode, unlike Rust's truncating float casts.
fn rounded_integer(x: f64) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!("cvtsd2si {dst}, {src}", dst = out(reg) result,
                         src = in(xmm_reg) x, options(nostack, nomem));
    }
    result
}

// nearbyint follows MXCSR like lrint, but must not set the inexact flag.
// Large finite doubles are already integral. Preserve the sign of zero.
// Keep this private. LLVM can fold (float)nearbyint((double)x) into a
// recursive call to the public nearbyintf symbol.
fn nearby_integer(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= (1u64 << 52) as f64 {
        return x;
    }
    let mut saved = 0u32;
    let integer: i64;
    unsafe {
        core::arch::asm!("stmxcsr [{p}]", p = in(reg) &mut saved, options(nostack));
        let masked = saved | (1 << 12);
        core::arch::asm!(
            "ldmxcsr [{masked}]",
            "cvtsd2si {dst}, {src}",
            "ldmxcsr [{saved}]",
            masked = in(reg) &masked, saved = in(reg) &saved,
            dst = out(reg) integer, src = in(xmm_reg) x, options(nostack)
        );
    }
    libm::copysign(integer as f64, x)
}

#[unsafe(no_mangle)]
extern "C" fn nearbyint(x: f64) -> f64 {
    nearby_integer(x)
}

#[unsafe(no_mangle)]
extern "C" fn nearbyintf(x: f32) -> f32 {
    nearby_integer(x as f64) as f32
}

macro_rules! math_extra {
    ($ty:ty, $lr:ident, $llr:ident, $lo:ident, $llo:ident, $round:ident,
     $scale:ident, $scalbln:ident, $remquo:ident, $logb:ident, $ilogb:ident) => {
        #[unsafe(no_mangle)]
        extern "C" fn $lr(x: $ty) -> i64 {
            rounded_integer(x as f64)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $llr(x: $ty) -> i64 {
            $lr(x)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $lo(x: $ty) -> i64 {
            rounded_integer(libm::$round(x) as f64)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $llo(x: $ty) -> i64 {
            $lo(x)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $scalbln(x: $ty, n: i64) -> $ty {
            libm::$scale(x, n.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
        }
        #[unsafe(no_mangle)]
        extern "C" fn $remquo(x: $ty, y: $ty, quotient: &mut i32) -> $ty {
            let (r, q) = libm::$remquo(x, y);
            *quotient = q;
            r
        }
        #[unsafe(no_mangle)]
        extern "C" fn $logb(x: $ty) -> $ty {
            if x == 0.0 {
                return <$ty>::NEG_INFINITY;
            }
            if !x.is_finite() {
                return x.abs();
            }
            libm::$ilogb(x) as $ty
        }
    };
}
math_extra!(
    f64, lrint, llrint, lround, llround, round, scalbn, scalbln, remquo, logb, ilogb
);
math_extra!(
    f32, lrintf, llrintf, lroundf, llroundf, roundf, scalbnf, scalblnf, remquof, logbf, ilogbf
);

// Precompiled core can retain a reference in its DWARF personality slot.
// Unwinding is disabled in the guest, including for the libm bridge.
#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() -> ! {
    unsafe extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

#[unsafe(no_mangle)]
extern "C" fn potom_parse_decimal(bytes: *const u8, length: usize) -> f64 {
    let bytes = unsafe { core::slice::from_raw_parts(bytes, length) };
    core::str::from_utf8(bytes)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0.0)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

struct Buffer<'a> {
    bytes: &'a mut [u8],
    length: usize,
}

impl core::fmt::Write for Buffer<'_> {
    fn write_str(&mut self, value: &str) -> core::fmt::Result {
        let end = self.length + value.len();
        self.bytes
            .get_mut(self.length..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(value.as_bytes());
        self.length = end;
        Ok(())
    }
}

impl Buffer<'_> {
    fn trim_fraction(&mut self) {
        if self.bytes[..self.length].contains(&b'.') {
            while self.bytes[..self.length].last() == Some(&b'0') {
                self.length -= 1;
            }
            if self.bytes[..self.length].last() == Some(&b'.') {
                self.length -= 1;
            }
        }
    }
}

fn format_float(
    out: &mut Buffer<'_>,
    value: f64,
    kind: u8,
    precision: usize,
    explicit: bool,
) -> core::fmt::Result {
    use core::fmt::Write as _;
    let upper = kind.is_ascii_uppercase();
    if value.is_sign_negative() {
        out.write_str("-")?;
    }
    let value = value.abs();
    if value.is_nan() {
        return out.write_str(if upper { "NAN" } else { "nan" });
    }
    if value.is_infinite() {
        return out.write_str(if upper { "INF" } else { "inf" });
    }
    match kind.to_ascii_lowercase() {
        b'f' => write!(out, "{value:.precision$}"),
        b'a' => {
            let (mantissa, shift) = libm::frexp(value);
            let mantissa = mantissa * 2.0;
            let shift = if value == 0.0 { 0 } else { shift - 1 };
            let fraction = mantissa.to_bits() & ((1 << 52) - 1);
            let digits = if explicit { precision.min(13) } else { 13 };
            if upper {
                write!(out, "0X{}", mantissa as u8)?;
            } else {
                write!(out, "0x{}", mantissa as u8)?;
            }
            if digits != 0 {
                out.write_str(".")?;
                let kept = fraction >> (4 * (13 - digits));
                if upper {
                    write!(out, "{kept:0digits$X}")?;
                } else {
                    write!(out, "{kept:0digits$x}")?;
                }
                if !explicit {
                    out.trim_fraction();
                }
            }
            write!(out, "{}{shift:+}", if upper { 'P' } else { 'p' })
        }
        format => {
            let significant = if format == b'g' {
                precision.max(1) - 1
            } else {
                precision
            };
            let mut space = [0; 64];
            let mut scientific = Buffer {
                bytes: &mut space,
                length: 0,
            };
            write!(&mut scientific, "{value:.significant$e}")?;
            let text = core::str::from_utf8(&scientific.bytes[..scientific.length])
                .map_err(|_| core::fmt::Error)?;
            let (mantissa, exp) = text.split_once('e').ok_or(core::fmt::Error)?;
            let exponent: i32 = exp.parse().map_err(|_| core::fmt::Error)?;
            if format == b'g' && exponent >= -4 && exponent <= significant as i32 {
                let decimals = (significant as i32 - exponent) as usize;
                write!(out, "{value:.decimals$}")?;
                out.trim_fraction();
                return Ok(());
            }
            out.write_str(mantissa)?;
            if format == b'g' {
                out.trim_fraction();
            }
            write!(out, "{}{exponent:+03}", if upper { 'E' } else { 'e' })
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn potom_format_float(
    bytes: *mut u8,
    capacity: usize,
    value: f64,
    kind: i32,
    precision: u32,
    explicit: i32,
) -> i32 {
    let bytes = unsafe { core::slice::from_raw_parts_mut(bytes, capacity) };
    let mut buffer = Buffer { bytes, length: 0 };
    match format_float(
        &mut buffer,
        value,
        kind as u8,
        precision.min(32) as usize,
        explicit != 0,
    ) {
        Ok(()) => buffer.length as i32,
        Err(_) => -1,
    }
}
