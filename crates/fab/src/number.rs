//! Text forms of nanometer lengths and angles for fabrication files. Every form is built
//! from the integer itself, so nothing is rounded through floating point.

use tron_core::Nm;

/// A Gerber coordinate in format 4.6 millimeters: one unit is a nanometer, so the text is
/// the integer itself, with leading zeros omitted.
pub fn gerber_coordinate(value: Nm) -> String {
    value.0.to_string()
}

/// Millimeters with exactly six decimals, as aperture sizes and placement positions are
/// written: `0.800000`.
pub fn mm_fixed(value: Nm) -> String {
    let sign = if value.0 < 0 { "-" } else { "" };
    let absolute = value.0.unsigned_abs();
    format!("{sign}{}.{:06}", absolute / 1_000_000, absolute % 1_000_000)
}

/// Millimeters with as few decimals as the value needs, and always a decimal point, so
/// Excellon readers never apply zero suppression: `10.0`, `10.825`, `-0.0005`.
pub fn mm_decimal(value: Nm) -> String {
    let fixed = mm_fixed(value);
    let trimmed = fixed.trim_end_matches('0');
    if trimmed.ends_with('.') {
        format!("{trimmed}0")
    } else {
        trimmed.to_owned()
    }
}

/// Tenths of a degree as degrees with one decimal: `900` is `90.0`.
pub fn degrees(decidegrees: i32) -> String {
    let sign = if decidegrees < 0 { "-" } else { "" };
    let absolute = decidegrees.unsigned_abs();
    format!("{sign}{}.{}", absolute / 10, absolute % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_print_exactly() {
        assert_eq!(gerber_coordinate(Nm(-10_825_000)), "-10825000");
        assert_eq!(gerber_coordinate(Nm::ZERO), "0");
        assert_eq!(mm_fixed(Nm(800_000)), "0.800000");
        assert_eq!(mm_fixed(Nm(-1_500)), "-0.001500");
        assert_eq!(mm_decimal(Nm(10_000_000)), "10.0");
        assert_eq!(mm_decimal(Nm(10_825_000)), "10.825");
        assert_eq!(mm_decimal(Nm(-500)), "-0.0005");
        assert_eq!(mm_decimal(Nm::ZERO), "0.0");
    }

    #[test]
    fn angles_print_in_degrees() {
        assert_eq!(degrees(900), "90.0");
        assert_eq!(degrees(2705), "270.5");
        assert_eq!(degrees(0), "0.0");
    }
}
