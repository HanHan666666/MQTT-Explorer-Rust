#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum BudgetUnit {
    Megabytes,
    Gigabytes,
    #[default]
    Mebibytes,
    Gibibytes,
    Bytes,
}

impl BudgetUnit {
    pub(super) const ALL: [Self; 5] = [
        Self::Megabytes,
        Self::Gigabytes,
        Self::Mebibytes,
        Self::Gibibytes,
        Self::Bytes,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Megabytes => "MB",
            Self::Gigabytes => "GB",
            Self::Mebibytes => "MiB",
            Self::Gibibytes => "GiB",
            Self::Bytes => "B",
        }
    }

    fn scale(self) -> u64 {
        match self {
            Self::Megabytes => 1_000_000,
            Self::Gigabytes => 1_000_000_000,
            Self::Mebibytes => 1 << 20,
            Self::Gibibytes => 1 << 30,
            Self::Bytes => 1,
        }
    }

    pub(super) fn format(self, bytes: u64) -> String {
        let scale = self.scale();
        let mut amount = (bytes / scale).to_string();
        let mut remainder = bytes % scale;
        if remainder != 0 {
            amount.push('.');
            while remainder != 0 {
                remainder *= 10;
                amount.push(char::from(b'0' + (remainder / scale) as u8));
                remainder %= scale;
            }
        }
        amount
    }

    pub(super) fn parse(self, amount: &str) -> Result<u64, &'static str> {
        const INVALID: &str = "Enter a non-negative number (for example, 0.5).";
        const TOO_LARGE: &str = "The hot payload budget is too large.";
        let amount = amount.trim();
        let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
        if (whole.is_empty() && fraction.is_empty())
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|digit| digit.is_ascii_digit())
        {
            return Err(INVALID);
        }
        let scale = self.scale();
        let whole = if whole.is_empty() {
            0
        } else {
            whole.parse::<u64>().map_err(|_| TOO_LARGE)?
        };
        let fractional_tenths = fraction.bytes().rev().fold(0, |tenths, digit| {
            u64::from(digit - b'0') * scale + tenths / 10
        });
        whole
            .checked_mul(scale)
            .and_then(|bytes| bytes.checked_add((fractional_tenths + 5) / 10))
            .filter(|&bytes| bytes <= i64::MAX as u64)
            .ok_or(TOO_LARGE)
    }
}

#[cfg(test)]
mod tests {
    use super::BudgetUnit::{self, *};

    #[test]
    fn decimal_and_binary_units_use_distinct_scales_and_round_to_bytes() {
        assert_eq!(Megabytes.parse("256"), Ok(256_000_000));
        assert_eq!(Mebibytes.parse("256"), Ok(268_435_456));
        assert_eq!(Gigabytes.parse(" 1.5 "), Ok(1_500_000_000));
        assert_eq!(Gibibytes.parse(".5"), Ok(536_870_912));
        assert_eq!(Gibibytes.parse("0.1"), Ok(107_374_182));
        assert_eq!(Megabytes.parse("0.0000005"), Ok(1));
        assert_eq!(Megabytes.parse("0.000000499999"), Ok(0));
        assert_eq!(Mebibytes.format(268_435_456), "256");
    }

    #[test]
    fn switching_units_preserves_even_odd_byte_counts() {
        for bytes in [0, 1, 16_777_217, 268_435_456, i64::MAX as u64] {
            for unit in BudgetUnit::ALL {
                assert_eq!(unit.parse(&unit.format(bytes)), Ok(bytes), "{unit:?}");
            }
        }
    }

    #[test]
    fn rejects_invalid_input_and_overflow() {
        for amount in ["", ".", "-1", "1e3", "1,000", "1.2.3", "NaN", "1 GB"] {
            assert!(Megabytes.parse(amount).is_err(), "{amount}");
        }
        assert!(Bytes.parse("9223372036854775807.5").is_err());
        assert!(Gibibytes.parse(&i64::MAX.to_string()).is_err());
        assert!(Gigabytes.parse("18446744073709551616").is_err());
    }
}
