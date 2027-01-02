//! Miscellaneous tools to format and parse numbers, durations, etc.
//!
//! TODO(emilk): move some of this numeric formatting into `emath` so we can use it in `egui_plot`.

mod duration;
mod plural;
pub mod time;
mod timestamp_format;

use std::fmt::{Display, Write as _};

use re_int::UnsignedAbs;

pub use self::duration::DurationFormatOptions;
pub use self::plural::{format_plural_s, format_plural_signed_s};
pub use self::timestamp_format::{DateVisibility, TimestampFormat, TimestampFormatKind};

// --- Numbers ---

/// The minus character: <https://www.compart.com/en/unicode/U+2212>
///
/// Looks slightly different from the normal hyphen `-`.
pub const MINUS: char = '−';

/// A narrow no-break space, used for thousands separators, like `1 234`.
///
/// As narrow as a thin space, but text layout should not break a line at it.
///
/// <https://www.compart.com/en/unicode/U+202F>
pub const NARROW_NO_BREAK_SPACE: char = '\u{202F}';

/// A thin space, accepted as a thousands separator when removing number formatting.
const THIN_SPACE: char = '\u{2009}';

/// Prepare a string containing a number for parsing
pub fn strip_whitespace_and_normalize(text: &str) -> String {
    text.chars()
        // Ignore whitespace (trailing, leading, and thousands separators):
        .filter(|c| !c.is_whitespace())
        // Replace special minus character with normal minus (hyphen):
        .map(|c| if c == MINUS { '-' } else { c })
        .collect()
}

enum FmtBuf {
    Stack([u8; 64], usize),
    Heap(String),
}

impl FmtBuf {
    fn as_str(&self) -> &str {
        match self {
            Self::Stack(b, n) => std::str::from_utf8(b.get(..*n).unwrap_or(&[])).unwrap_or(""),
            Self::Heap(s) => s,
        }
    }
}

impl std::fmt::Write for FmtBuf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if let Self::Stack(b, n) = self {
            if let Some(dst) = b.get_mut(*n..n.saturating_add(s.len())) {
                dst.copy_from_slice(s.as_bytes());
                *n += s.len();
                return Ok(());
            }
            let mut heap = String::with_capacity(*n + s.len());
            heap.push_str(self.as_str());
            *self = Self::Heap(heap);
        }
        if let Self::Heap(heap) = self {
            heap.push_str(s);
        }
        Ok(())
    }
}

/// Pretty format a signed number by using thousands separators for readability.
///
/// The returned value is for human eyes only, and can not be parsed
/// by the normal `usize::from_str` function.
pub fn format_int<Int>(number: Int) -> String
where
    Int: Display + PartialOrd + num_traits::Zero + UnsignedAbs,
    Int::Unsigned: Display + num_traits::Unsigned,
{
    if number < Int::zero() {
        format_display_separated("−", &number.unsigned_abs())
    } else {
        format_display_separated("", &number)
    }
}

/// Pretty format an unsigned integer by using thousands separators for readability.
///
/// The returned value is for human eyes only, and can not be parsed
/// by the normal `usize::from_str` function.
#[expect(clippy::needless_pass_by_value)]
pub fn format_uint<Uint>(number: Uint) -> String
where
    Uint: Display + num_traits::Unsigned,
{
    format_display_separated("", &number)
}

fn format_display_separated(prefix: &str, value: &impl Display) -> String {
    let mut buf = FmtBuf::Stack([0; 64], 0);
    write!(buf, "{value}").ok();
    format_separated(prefix, buf.as_str(), None)
}

fn format_separated(sign: &str, text: &str, min_frac_sep: Option<usize>) -> String {
    let (integer, fractional) = match min_frac_sep.and_then(|m| Some((m, text.split_once('.')?))) {
        Some((min, (i, f))) => (i, Some((f, f.len() >= min))),
        None => (text, None),
    };
    let sep = |n: usize| n + (n.saturating_sub(1) / 3) * NARROW_NO_BREAK_SPACE.len_utf8();
    let frac_cap = fractional.map_or(0, |(f, s)| 1 + if s { sep(f.len()) } else { f.len() });
    let mut out = String::with_capacity(sign.len() + sep(integer.len()) + frac_cap);
    out.push_str(sign);
    if integer.is_ascii() {
        let first = (integer.len() + 2) % 3 + 1;
        let (head, mut rem) = integer.split_at_checked(first).unwrap_or((integer, ""));
        out.push_str(head);
        while let Some((chunk, tail)) = rem.split_at_checked(3) {
            out.push(NARROW_NO_BREAK_SPACE);
            out.push_str(chunk);
            rem = tail;
        }
    } else {
        let count = integer.chars().count();
        for (i, c) in integer.chars().enumerate() {
            if i > 0 && (count - i).is_multiple_of(3) {
                out.push(NARROW_NO_BREAK_SPACE);
            }
            out.push(c);
        }
    }
    if let Some((mut frac, sep)) = fractional {
        out.push('.');
        while sep && frac.len() > 3 {
            let (chunk, tail) = frac.split_at_checked(3).unwrap_or((frac, ""));
            out.push_str(chunk);
            out.push(NARROW_NO_BREAK_SPACE);
            frac = tail;
        }
        out.push_str(frac);
    }
    out
}

#[test]
fn test_format_uint() {
    assert_eq!(format_uint(42_u32), "42");
    assert_eq!(format_uint(999_u32), "999");
    assert_eq!(format_uint(1_000_u32), "1 000");
    assert_eq!(format_uint(123_456_u32), "123 456");
    assert_eq!(format_uint(1_234_567_u32), "1 234 567");
    assert_eq!(format_uint(u64::MAX), "18 446 744 073 709 551 615");
    assert_eq!(format_int(i64::MIN), "−9 223 372 036 854 775 808");
}

/// Options for how to format a floating point number, e.g. an [`f64`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FloatFormatOptions {
    /// Always show the sign, even if it is positive (`+`).
    pub always_sign: bool,

    /// Maximum digits of precision to use.
    ///
    /// This includes both the integer part and the fractional part.
    pub precision: usize,

    /// Max number of decimals to show after the decimal point.
    ///
    /// If not specified, [`Self::precision`] is used instead.
    pub num_decimals: Option<usize>,

    pub strip_trailing_zeros: bool,

    /// Only add thousands separators to decimals if there are at least this many decimals.
    pub min_decimals_for_thousands_separators: usize,
}

impl FloatFormatOptions {
    /// Default options for formatting an [`half::f16`].
    #[expect(non_upper_case_globals)]
    pub const DEFAULT_f16: Self = Self {
        always_sign: false,
        precision: 5,
        num_decimals: None,
        strip_trailing_zeros: true,
        min_decimals_for_thousands_separators: 6,
    };

    /// Default options for formatting an [`f32`].
    #[expect(non_upper_case_globals)]
    pub const DEFAULT_f32: Self = Self {
        always_sign: false,
        precision: 7,
        num_decimals: None,
        strip_trailing_zeros: true,
        min_decimals_for_thousands_separators: 6,
    };

    /// Default options for formatting an [`f64`].
    #[expect(non_upper_case_globals)]
    pub const DEFAULT_f64: Self = Self {
        always_sign: false,
        precision: 15,
        num_decimals: None,
        strip_trailing_zeros: true,
        min_decimals_for_thousands_separators: 6,
    };

    /// Always show the sign, even if it is positive (`+`).
    #[inline]
    pub fn with_always_sign(mut self, always_sign: bool) -> Self {
        self.always_sign = always_sign;
        self
    }

    /// Show at most this many digits of precision,
    /// including both the integer part and the fractional part.
    #[inline]
    pub fn with_precision(mut self, precision: usize) -> Self {
        self.precision = precision;
        self
    }

    /// Max number of decimals to show after the decimal point.
    ///
    /// If not specified, [`Self::precision`] is used instead.
    #[inline]
    pub fn with_decimals(mut self, num_decimals: usize) -> Self {
        self.num_decimals = Some(num_decimals);
        self
    }

    /// Strip trailing zeros from decimal expansion?
    #[inline]
    pub fn with_strip_trailing_zeros(mut self, strip_trailing_zeros: bool) -> Self {
        self.strip_trailing_zeros = strip_trailing_zeros;
        self
    }

    /// The returned value is for human eyes only, and can not be parsed
    /// by the normal `f64::from_str` function.
    pub fn format(&self, value: impl Into<f64>) -> String {
        self.format_f64(value.into())
    }

    fn format_f64(&self, mut value: f64) -> String {
        let Self {
            always_sign,
            precision,
            num_decimals,
            strip_trailing_zeros,
            min_decimals_for_thousands_separators,
        } = *self;

        if value.is_nan() {
            return "NaN".to_owned();
        }

        let sign = if value < 0.0 {
            value = -value;
            "−" // NOTE: the minus character: <https://www.compart.com/en/unicode/U+2212>
        } else if always_sign {
            "+"
        } else {
            ""
        };

        if value == f64::INFINITY {
            format!("{sign}∞")
        } else {
            let magnitude = value.log10();
            let max_decimals = precision as f64 - magnitude.max(0.0);

            if max_decimals < 0.0 {
                // A very large number (more digits than we have precision),
                // so use scientific notation.
                // TODO(emilk): nice formatting of scientific notation with thousands separators
                let mut out = String::with_capacity(sign.len() + precision + 8);
                write!(out, "{sign}{:.*e}", precision.saturating_sub(1), value).ok();
                out
            } else {
                let max_decimals = max_decimals as usize;

                let num_decimals = if let Some(num_decimals) = num_decimals {
                    num_decimals.min(max_decimals)
                } else {
                    max_decimals
                };

                let mut buf = FmtBuf::Stack([0; 64], 0);
                write!(buf, "{value:.num_decimals$}").ok();
                let mut formatted = buf.as_str();
                if strip_trailing_zeros && formatted.contains('.') {
                    formatted = formatted.trim_end_matches('0').trim_end_matches('.');
                }
                format_separated(sign, formatted, Some(min_decimals_for_thousands_separators))
            }
        }
    }
}

/// Format a number with about 15 decimals of precision.
///
/// The returned value is for human eyes only, and can not be parsed
/// by the normal `f64::from_str` function.
pub fn format_f64(value: f64) -> String {
    FloatFormatOptions::DEFAULT_f64.format(value)
}

/// Format a number with about 7 decimals of precision.
///
/// The returned value is for human eyes only, and can not be parsed
/// by the normal `f64::from_str` function.
pub fn format_f32(value: f32) -> String {
    FloatFormatOptions::DEFAULT_f32.format(value)
}

/// Format a number with about 5 decimals of precision.
///
/// The returned value is for human eyes only, and can not be parsed
/// by the normal `f64::from_str` function.
pub fn format_f16(value: half::f16) -> String {
    FloatFormatOptions::DEFAULT_f16.format(value)
}

/// Format a latitude or longitude value.
///
/// For human eyes only.
pub fn format_lat_lon(value: f64) -> String {
    format!(
        "{}°",
        FloatFormatOptions {
            always_sign: true,
            precision: 10,
            num_decimals: Some(6),
            strip_trailing_zeros: false,
            min_decimals_for_thousands_separators: 10,
        }
        .format_f64(value)
    )
}

#[test]
fn test_format_f32() {
    let cases = [
        (f32::NAN, "NaN"),
        (f32::INFINITY, "∞"),
        (f32::NEG_INFINITY, "−∞"),
        (0.0, "0"),
        (42.0, "42"),
        (10_000.0, "10 000"),
        (1_000_000.0, "1 000 000"),
        (10_000_000.0, "10 000 000"),
        (11_000_000.0, "1.100000e7"),
        (-42.0, "−42"),
        (-4.20, "−4.2"),
        (123_456.78, "123 456.8"),
        (78.4321, "78.4321"), // min_decimals_for_thousands_separators
        (-std::f32::consts::PI, "−3.141 593"),
        (-std::f32::consts::PI * 1e6, "−3 141 593"),
        (-std::f32::consts::PI * 1e20, "−3.141593e20"), // We switch to scientific notation to not show false precision
    ];
    for (value, expected) in cases {
        let got = format_f32(value);
        assert!(
            got == expected,
            "Expected to format {value} as '{expected}', but got '{got}'"
        );
    }
}

#[test]
fn test_format_f64() {
    let cases = [
        (f64::NAN, "NaN"),
        (f64::INFINITY, "∞"),
        (f64::NEG_INFINITY, "−∞"),
        (0.0, "0"),
        (42.0, "42"),
        (-42.0, "−42"),
        (-4.20, "−4.2"),
        (123_456_789.0, "123 456 789"),
        (123_456_789.123_45, "123 456 789.12345"), // min_decimals_for_thousands_separators
        (0.000_012_345_678_9, "0.000 012 345 678 9"),
        (0.123_456_789, "0.123 456 789"),
        (1.234_567_89, "1.234 567 89"),
        (12.345_678_9, "12.345 678 9"),
        (123.456_789, "123.456 789"),
        (1_234.567_89, "1 234.56789"), // min_decimals_for_thousands_separators
        (12_345.678_9, "12 345.6789"), // min_decimals_for_thousands_separators
        (78.4321, "78.4321"),          // min_decimals_for_thousands_separators
        (-std::f64::consts::PI, "−3.141 592 653 589 79"),
        (-std::f64::consts::PI * 1e6, "−3 141 592.653 589 79"),
        (-std::f64::consts::PI * 1e20, "−3.14159265358979e20"), // We switch to scientific notation to not show false precision
    ];
    for (value, expected) in cases {
        let got = format_f64(value);
        assert!(
            got == expected,
            "Expected to format {value} as '{expected}', but got '{got}'"
        );
    }
}

#[test]
fn test_format_f16() {
    use half::f16;

    let cases = [
        (f16::from_f32(f32::NAN), "NaN"),
        (f16::INFINITY, "∞"),
        (f16::NEG_INFINITY, "−∞"),
        (f16::ZERO, "0"),
        (f16::from_f32(42.0), "42"),
        (f16::from_f32(-42.0), "−42"),
        (f16::from_f32(-4.20), "−4.1992"), // f16 precision limitation
        (f16::from_f32(12_345.0), "12 344"), // f16 precision limitation
        (f16::PI, "3.1406"),               // f16 precision limitation
    ];
    for (value, expected) in cases {
        let got = format_f16(value);
        assert_eq!(
            got, expected,
            "Expected to format {value} as '{expected}', but got '{got}'"
        );
    }
}

#[test]
fn test_format_f64_custom() {
    let cases = [(
        FloatFormatOptions::DEFAULT_f64.with_decimals(2),
        123.456789,
        "123.46",
    )];
    for (options, value, expected) in cases {
        let got = options.format(value);
        assert!(
            got == expected,
            "Expected to format {value} as '{expected}', but got '{got}'. Options: {options:#?}"
        );
    }

    let mut wide = FloatFormatOptions::DEFAULT_f64.with_precision(100);
    wide.num_decimals = Some(70);
    wide.strip_trailing_zeros = false;
    assert_eq!(wide.format(1.5), format!("1.500{} 0", " 000".repeat(22)));
}

/// Parses a number, ignoring whitespace (e.g. thousand separators),
/// and treating the special minus character `MINUS` (−) as a minus sign.
pub fn parse_f64(text: &str) -> Option<f64> {
    let text = strip_whitespace_and_normalize(text);
    text.parse().ok()
}

/// Parses a number, ignoring whitespace (e.g. thousand separators),
/// and treating the special minus character `MINUS` (−) as a minus sign.
pub fn parse_i64(text: &str) -> Option<i64> {
    let text = strip_whitespace_and_normalize(text);
    text.parse().ok()
}

/// Pretty format a large number by using SI notation (base 10), e.g.
///
/// ```
/// # use re_format::approximate_large_number;
/// assert_eq!(approximate_large_number(123 as _), "123");
/// assert_eq!(approximate_large_number(12_345 as _), "12k");
/// assert_eq!(approximate_large_number(1_234_567 as _), "1.2M");
/// assert_eq!(approximate_large_number(123_456_789 as _), "123M");
/// ```
///
/// Prefer to use [`format_uint`], which outputs an exact string,
/// while still being readable thanks to half-width spaces used as thousands-separators.
pub fn approximate_large_number(number: f64) -> String {
    if number < 0.0 {
        format!("{MINUS}{}", approximate_large_number(-number))
    } else if number < 1000.0 {
        format!("{number:.0}")
    } else if number < 1_000_000.0 {
        let decimals = (number < 10_000.0) as usize;
        format!("{:.*}k", decimals, number / 1_000.0)
    } else if number < 1_000_000_000.0 {
        let decimals = (number < 10_000_000.0) as usize;
        format!("{:.*}M", decimals, number / 1_000_000.0)
    } else {
        let decimals = (number < 10_000_000_000.0) as usize;
        format!("{:.*}G", decimals, number / 1_000_000_000.0)
    }
}

#[test]
fn test_format_large_number() {
    let test_cases = [
        (999.0, "999"),
        (1000.0, "1.0k"),
        (1001.0, "1.0k"),
        (999_999.0, "1000k"),
        (1_000_000.0, "1.0M"),
        (999_999_999.0, "1000M"),
        (1_000_000_000.0, "1.0G"),
        (999_999_999_999.0, "1000G"),
        (1_000_000_000_000.0, "1000G"),
        (123.0, "123"),
        (12_345.0, "12k"),
        (1_234_567.0, "1.2M"),
        (123_456_789.0, "123M"),
    ];

    for (value, expected) in test_cases {
        assert_eq!(expected, approximate_large_number(value));
    }
}

// --- Bytes ---

/// Pretty format a number of bytes by using SI notation (base2), e.g.
///
/// ```
/// # use re_format::format_bytes;
/// assert_eq!(format_bytes(123.0), "123 B");
/// assert_eq!(format_bytes(12_345.0), "12.1 KiB");
/// assert_eq!(format_bytes(1_234_567.0), "1.2 MiB");
/// assert_eq!(format_bytes(123_456_789.0), "118 MiB");
/// ```
pub fn format_bytes(number_of_bytes: f64) -> String {
    // NOLINT_START: this is where we format bytes by hand
    if number_of_bytes < 0.0 {
        format!("{MINUS}{}", format_bytes(-number_of_bytes))
    } else if number_of_bytes == 0.0 {
        "0 B".to_owned()
    } else if number_of_bytes < 1.0 {
        format!("{number_of_bytes} B")
    } else if number_of_bytes < 20.0 {
        let is_integer = number_of_bytes.round() == number_of_bytes;
        if is_integer {
            format!("{number_of_bytes:.0} B")
        } else {
            format!("{number_of_bytes:.1} B")
        }
    } else if number_of_bytes < 10.0_f64.exp2() {
        format!("{number_of_bytes:.0} B")
    } else if number_of_bytes < 20.0_f64.exp2() {
        let decimals = (10.0 * number_of_bytes < 20.0_f64.exp2()) as usize;
        format!("{:.*} KiB", decimals, number_of_bytes / 10.0_f64.exp2())
    } else if number_of_bytes < 30.0_f64.exp2() {
        let decimals = (10.0 * number_of_bytes < 30.0_f64.exp2()) as usize;
        format!("{:.*} MiB", decimals, number_of_bytes / 20.0_f64.exp2())
    } else {
        let decimals = (10.0 * number_of_bytes < 40.0_f64.exp2()) as usize;
        format!("{:.*} GiB", decimals, number_of_bytes / 30.0_f64.exp2())
    }
    // NOLINT_END
}

/// Pretty format a bitrate (bits per second) using decimal SI notation (base 10).
///
/// Note: bitrate is conventionally given in decimal (base 1000) units, not binary (base 1024) units.
///
/// ```
/// # use re_format::format_bits_per_second;
/// assert_eq!(format_bits_per_second(123.0), "123 bit/s");
/// assert_eq!(format_bits_per_second(12_345.0), "12.3 kbit/s");
/// assert_eq!(format_bits_per_second(1_234_567.0), "1.2 Mbit/s");
/// assert_eq!(format_bits_per_second(1_234_567_890.0), "1.2 Gbit/s");
/// ```
pub fn format_bits_per_second(bits_per_second: f64) -> String {
    if bits_per_second < 0.0 {
        return format!("{MINUS}{}", format_bits_per_second(-bits_per_second));
    }

    // Bitrate is conventionally given in decimal (base 1000) units.
    let (value, unit) = if bits_per_second < 1e3 {
        (bits_per_second, "bit/s")
    } else if bits_per_second < 1e6 {
        (bits_per_second / 1e3, "kbit/s")
    } else if bits_per_second < 1e9 {
        (bits_per_second / 1e6, "Mbit/s")
    } else {
        (bits_per_second / 1e9, "Gbit/s")
    };

    if unit == "bit/s" {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

#[test]
fn test_format_bytes() {
    let test_cases = [
        (0.0, "0 B"),
        (0.25, "0.25 B"),
        (1.51, "1.5 B"),
        (11.0, "11 B"),
        (12.5, "12.5 B"),
        (999.0, "999 B"),
        (1000.0, "1000 B"),
        (1001.0, "1001 B"),
        (1023.0, "1023 B"),
        (1024.0, "1.0 KiB"),
        (1025.0, "1.0 KiB"),
        (1024.0 * 1.2345, "1.2 KiB"),
        (1024.0 * 12.345, "12.3 KiB"),
        (1024.0 * 123.45, "123 KiB"),
        (1024f64.powi(2) - 1.0, "1024 KiB"),
        (1024f64.powi(2) + 0.0, "1.0 MiB"),
        (1024f64.powi(2) + 1.0, "1.0 MiB"),
        (1024f64.powi(3) - 1.0, "1024 MiB"),
        (1024f64.powi(3) + 0.0, "1.0 GiB"),
        (1024f64.powi(3) + 1.0, "1.0 GiB"),
        (1.2345 * 30.0_f64.exp2(), "1.2 GiB"),
        (12.345 * 30.0_f64.exp2(), "12.3 GiB"),
        (123.45 * 30.0_f64.exp2(), "123 GiB"),
        (1024f64.powi(4) - 1.0, "1024 GiB"),
        (1024f64.powi(4) + 0.0, "1024 GiB"),
        (1024f64.powi(4) + 1.0, "1024 GiB"),
        (123.0, "123 B"),
        (12_345.0, "12.1 KiB"),
        (1_234_567.0, "1.2 MiB"),
        (123_456_789.0, "118 MiB"),
    ];

    for (value, expected) in test_cases {
        assert_eq!(format_bytes(value), expected);
    }
}

pub fn parse_bytes_base10(bytes: &str) -> Option<i64> {
    let bytes = strip_whitespace_and_normalize(bytes);

    if bytes == "0" {
        return Some(0);
    }

    // Note: intentionally case sensitive so that we don't parse `Mb` (Megabit) as `MB` (Megabyte).
    if let Some(rest) = bytes.strip_prefix(MINUS) {
        Some(-parse_bytes_base10(rest)?)
    } else if let Some(kb) = bytes.strip_suffix("kB") {
        Some((kb.parse::<f64>().ok()? * 1e3) as _)
    } else if let Some(mb) = bytes.strip_suffix("MB") {
        Some((mb.parse::<f64>().ok()? * 1e6) as _)
    } else if let Some(gb) = bytes.strip_suffix("GB") {
        Some((gb.parse::<f64>().ok()? * 1e9) as _)
    } else if let Some(tb) = bytes.strip_suffix("TB") {
        Some((tb.parse::<f64>().ok()? * 1e12) as _)
    } else if let Some(b) = bytes.strip_suffix('B') {
        Some(b.parse::<i64>().ok()?)
    } else {
        None
    }
}

#[test]
fn test_parse_bytes_base10() {
    let test_cases = [
        ("0", 0), // Zero requires no unit
        ("-1B", -1),
        ("999B", 999),
        ("1000B", 1_000),
        // NOLINT_START: decimal units are valid input
        ("1kB", 1_000),
        ("1000kB", 1_000_000),
        ("1MB", 1_000_000),
        ("1000MB", 1_000_000_000),
        ("1GB", 1_000_000_000),
        ("1000GB", 1_000_000_000_000),
        ("1TB", 1_000_000_000_000),
        ("1000TB", 1_000_000_000_000_000),
        ("123B", 123),
        ("12kB", 12_000),
        ("123MB", 123_000_000),
        // NOLINT_END
        ("-10B", -10), // hyphen-minus
        ("−10B", -10), // proper minus
    ];
    for (value, expected) in test_cases {
        assert_eq!(Some(expected), parse_bytes_base10(value));
    }
}

pub fn parse_bytes_base2(bytes: &str) -> Option<i64> {
    let bytes = strip_whitespace_and_normalize(bytes);

    if bytes == "0" {
        return Some(0);
    }

    // Note: intentionally case sensitive so that we don't parse `Mib` (Mebibit) as `MiB` (Mebibyte).
    if let Some(rest) = bytes.strip_prefix(MINUS) {
        Some(-parse_bytes_base2(rest)?)
    } else if let Some(kb) = bytes.strip_suffix("KiB") {
        Some((kb.parse::<f64>().ok()? * 1024.0) as _)
    } else if let Some(mb) = bytes.strip_suffix("MiB") {
        Some((mb.parse::<f64>().ok()? * 1024.0 * 1024.0) as _)
    } else if let Some(gb) = bytes.strip_suffix("GiB") {
        Some((gb.parse::<f64>().ok()? * 1024.0 * 1024.0 * 1024.0) as _)
    } else if let Some(tb) = bytes.strip_suffix("TiB") {
        Some((tb.parse::<f64>().ok()? * 1024.0 * 1024.0 * 1024.0 * 1024.0) as _)
    } else if let Some(b) = bytes.strip_suffix('B') {
        Some(b.parse::<i64>().ok()?)
    } else {
        None
    }
}

#[test]
fn test_parse_bytes_base2() {
    let test_cases = [
        ("0", 0), // Zero requires no unit
        ("-1B", -1),
        ("999B", 999),
        ("1023B", 1_023),
        ("1024B", 1_024),
        ("1KiB", 1_024),
        ("1000KiB", 1_000 * 1024),
        ("1MiB", 1024 * 1024),
        ("1000MiB", 1_000 * 1024 * 1024),
        ("1GiB", 1024 * 1024 * 1024),
        ("1000GiB", 1_000 * 1024 * 1024 * 1024),
        ("1TiB", 1024 * 1024 * 1024 * 1024),
        ("1000TiB", 1_000 * 1024 * 1024 * 1024 * 1024),
        ("123B", 123),
        ("12KiB", 12 * 1024),
        ("123MiB", 123 * 1024 * 1024),
        ("-10B", -10), // hyphen-minus
        ("−10B", -10), // proper minus
    ];
    for (value, expected) in test_cases {
        assert_eq!(Some(expected), parse_bytes_base2(value));
    }
}

pub fn parse_bytes(bytes: &str) -> Option<i64> {
    parse_bytes_base10(bytes).or_else(|| parse_bytes_base2(bytes))
}

#[test]
fn test_parse_bytes() {
    let test_cases = [
        // base10
        ("0", 0), // Zero requires no unit
        ("-1B", -1),
        ("999B", 999),
        ("1000B", 1_000),
        // NOLINT_START: decimal units are valid input
        ("1kB", 1_000),
        ("1000kB", 1_000_000),
        ("1MB", 1_000_000),
        ("1000MB", 1_000_000_000),
        ("1GB", 1_000_000_000),
        ("1000GB", 1_000_000_000_000),
        ("1TB", 1_000_000_000_000),
        ("1000TB", 1_000_000_000_000_000),
        ("123B", 123),
        ("12kB", 12_000),
        ("123MB", 123_000_000),
        // NOLINT_END
        // base2
        ("999B", 999),
        ("1023B", 1_023),
        ("1024B", 1_024),
        ("1KiB", 1_024),
        ("1000KiB", 1_000 * 1024),
        ("1MiB", 1024 * 1024),
        ("1000MiB", 1_000 * 1024 * 1024),
        ("1GiB", 1024 * 1024 * 1024),
        ("1000GiB", 1_000 * 1024 * 1024 * 1024),
        ("1TiB", 1024 * 1024 * 1024 * 1024),
        ("1000TiB", 1_000 * 1024 * 1024 * 1024 * 1024),
        ("123B", 123),
        ("12KiB", 12 * 1024),
        ("123MiB", 123 * 1024 * 1024),
    ];
    for (value, expected) in test_cases {
        assert_eq!(Some(expected), parse_bytes(value));
    }
}

// --- Durations ---

/// Failed to parse a duration with [`parse_duration`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParseDurationError {
    /// The number in front of the unit suffix is invalid.
    #[error("Expected a number, got {number:?}: {source}")]
    InvalidNumber {
        /// The text that should have been a number.
        number: String,

        /// Why it is not a number.
        source: std::num::ParseFloatError,
    },

    /// The duration does not end with a known unit suffix.
    #[error("Expected a suffix of 'ms', 's', 'm' or 'h' in string {input:?}")]
    UnknownSuffix {
        /// The full text that should have been a duration.
        input: String,
    },
}

pub fn parse_duration(input: &str) -> Result<f32, ParseDurationError> {
    fn parse_num(number: &str) -> Result<f32, ParseDurationError> {
        number
            .parse()
            .map_err(|source| ParseDurationError::InvalidNumber {
                number: number.to_owned(),
                source,
            })
    }

    if let Some(ms) = input.strip_suffix("ms") {
        Ok(parse_num(ms)? * 1e-3)
    } else if let Some(s) = input.strip_suffix('s') {
        Ok(parse_num(s)?)
    } else if let Some(s) = input.strip_suffix('m') {
        Ok(parse_num(s)? * 60.0)
    } else if let Some(s) = input.strip_suffix('h') {
        Ok(parse_num(s)? * 60.0 * 60.0)
    } else {
        Err(ParseDurationError::UnknownSuffix {
            input: input.to_owned(),
        })
    }
}

#[test]
fn test_parse_duration() {
    assert_eq!(parse_duration("3.2s"), Ok(3.2));
    assert_eq!(parse_duration("250ms"), Ok(0.250));
    assert_eq!(parse_duration("3m"), Ok(3.0 * 60.0));
}

/// Remove the custom formatting
///
/// Replaces the special minus character with a hyphen, and removes the
/// thousands separators (narrow no-break spaces and thin spaces) between digits.
/// Separators elsewhere are kept, since they are common in other text (e.g. `10:30\u{202F}PM`).
/// Useful when copying text.
pub fn remove_number_formatting(s: &str) -> String {
    if !s.contains([MINUS, NARROW_NO_BREAK_SPACE, THIN_SPACE]) {
        return s.to_owned();
    }

    let bytes = s.as_bytes();
    let mut result = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        if c == MINUS {
            result.push('-');
        } else if c == NARROW_NO_BREAK_SPACE || c == THIN_SPACE {
            let prev_is_digit = i > 0 && bytes.get(i - 1).is_some_and(u8::is_ascii_digit);
            let next_is_digit = bytes.get(i + c.len_utf8()).is_some_and(u8::is_ascii_digit);
            if !prev_is_digit || !next_is_digit {
                result.push(c);
            }
        } else {
            result.push(c);
        }
    }
    result
}

#[test]
fn test_remove_number_formatting() {
    assert_eq!(
        remove_number_formatting(&format_f32(-123_456.78)),
        "-123456.8"
    );
    assert_eq!(
        remove_number_formatting(&format_f64(-123_456.78)),
        "-123456.78"
    );
    assert_eq!(
        remove_number_formatting(&format_int(-123_456_789_i32)),
        "-123456789"
    );
    assert_eq!(
        remove_number_formatting(&format_uint(123_456_789_u32)),
        "123456789"
    );
    assert_eq!(remove_number_formatting("1\u{2009}234"), "1234");
    assert_eq!(
        remove_number_formatting("10:30\u{202F}PM \u{202F}1 \u{2009}"),
        "10:30\u{202F}PM \u{202F}1 \u{2009}"
    );
}
