#![no_std]

extern crate libm;

macro_rules! unary {
    ($($name:ident),*) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name(x: f64) -> f64 {
            libm::$name(x)
        }
    )*};
}

macro_rules! binary {
    ($($name:ident),*) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name(x: f64, y: f64) -> f64 {
            libm::$name(x, y)
        }
    )*};
}

unary!(
    acos, asin, ceil, cos, exp, fabs, floor, log, log10, log2, sin, sqrt, tan
);
binary!(atan2, fmod, pow);

#[unsafe(no_mangle)]
extern "C" fn modf(x: f64, integer: &mut f64) -> f64 {
    let (fraction, whole) = libm::modf(x);
    *integer = whole;
    fraction
}

#[unsafe(no_mangle)]
extern "C" fn ldexp(x: f64, exponent: i32) -> f64 {
    libm::ldexp(x, exponent)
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

#[unsafe(no_mangle)]
extern "C" fn frexp(x: f64, exponent: &mut i32) -> f64 {
    let (fraction, shift) = libm::frexp(x);
    *exponent = shift;
    fraction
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
