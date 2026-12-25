//! Human-readable sizes.

const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];

/// Formats a size in bytes with at most two decimals, as in `1.5 MiB`.
///
/// Exactly 1024 of a unit is not promoted to the next one: `1024 KiB`.
#[allow(clippy::cast_precision_loss)] // two decimals do not need 64 bits
pub fn human(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = 0;
    while size > 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    let number = format!("{size:.2}");
    let number = number.trim_end_matches('0').trim_end_matches('.');
    format!("{number} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1, "1 B"),
            (100, "100 B"),
            (512, "512 B"),
            (1023, "1023 B"),
            (1024, "1024 B"),
            (1025, "1 KiB"),
            (1536, "1.5 KiB"),
            (10_240, "10 KiB"),
            (1_048_576, "1024 KiB"),
            (1_048_577, "1 MiB"),
            (1_258_291, "1.2 MiB"),
            (1_572_864, "1.5 MiB"),
            (2_097_152, "2 MiB"),
            (2_147_483_648, "2 GiB"),
            (1_649_267_441_664, "1.5 TiB"),
            (2_251_799_813_685_249, "2 PiB"),
            (u64::MAX, "16 EiB"),
        ] {
            assert_eq!(human(bytes), expected, "{bytes}");
        }
    }
}
