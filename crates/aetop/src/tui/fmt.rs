// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Number and text formatting for the terminal view. The shared helpers come
//! from `aekit::fmt`; money and dates stay here.

pub use aekit::fmt::*;

/// `$1,234.56`.
pub fn money(usd: f64) -> String {
    let cents = (usd.abs() * 100.0).round() as u64;
    let sign = if usd < 0.0 && cents > 0 { "-" } else { "" };
    format!("{sign}${}.{:02}", grouped(cents / 100), cents % 100)
}

/// `$1,235`: rounded to the whole dollar.
pub fn money_whole(usd: f64) -> String {
    let dollars = usd.abs().round() as u64;
    let sign = if usd < 0.0 && dollars > 0 { "-" } else { "" };
    format!("{sign}${}", grouped(dollars))
}

/// `1,234,567`: digits in groups of three.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `Aug 31` from a date that starts `YYYY-MM-DD`.
pub fn month_day(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let part = |from: usize| {
        iso.get(from..from + 2)
            .and_then(|p| p.parse::<usize>().ok())
    };
    let month = part(5).unwrap_or(1).clamp(1, MONTHS.len());
    format!("{} {}", MONTHS[month - 1], part(8).unwrap_or(1))
}

/// `+$1.20`, `-$0.50`, or `$0.00` when the change rounds to no cents.
pub fn signed_money(usd: f64) -> String {
    match money(usd.abs()) {
        zero if zero == "$0.00" => zero,
        text if usd < 0.0 => format!("-{text}"),
        text => format!("+{text}"),
    }
}

/// The decimals an axis label keeps unless a small step needs more.
const AXIS_DECIMALS: usize = 3;

/// A number with at most `decimals` decimals and no trailing zeros: `2.5`,
/// `0.05`.
fn trimmed(n: f64, decimals: usize) -> String {
    let text = format!("{n:.decimals$}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// An axis label in dollars: `$0`, `$0.25`, `$12.5`, `$250`, `$2.5K`.
pub fn axis_money(usd: f64) -> String {
    format!("${}", axis_number(usd, AXIS_DECIMALS))
}

/// An axis label in dollars on an axis whose lines are `step` apart, with
/// enough decimals that no two lines read the same.
pub fn axis_money_for_step(usd: f64, step: f64) -> String {
    let needed = if step.is_finite() && step > 0.0 {
        (-step.log10().floor()).max(0.0) as usize
    } else {
        0
    };
    format!("${}", axis_number(usd, needed.max(AXIS_DECIMALS)))
}

/// An axis label in tokens: `0`, `250`, `500K`, `2.5M`.
pub fn axis_tokens(n: f64) -> String {
    axis_number(n, AXIS_DECIMALS)
}

fn axis_number(n: f64, decimals: usize) -> String {
    const UNITS: [(f64, &str); 3] = [(1e9, "B"), (1e6, "M"), (1e3, "K")];
    for (size, suffix) in UNITS {
        if n >= size * 0.9995 {
            return format!("{}{suffix}", trimmed(n / size, decimals));
        }
    }
    if n >= 100.0 {
        format!("{n:.0}")
    } else {
        trimmed(n, decimals)
    }
}

/// `Mon` to `Sun` for a weekday index with Monday as 0.
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// A horizontal bar `width` cells wide, filled to `fraction` (0 to 1).
pub fn bar(fraction: f64, width: usize) -> String {
    let filled = ((fraction.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    format!(
        "{}{}",
        "\u{2588}".repeat(filled),
        "\u{2591}".repeat(width - filled)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_groups_thousands_and_rounds_cents() {
        assert_eq!(money(0.0), "$0.00");
        assert_eq!(money(1234.567), "$1,234.57");
        assert_eq!(money(1_000_000.0), "$1,000,000.00");
        assert_eq!(money(-0.001), "$0.00");
        assert_eq!(money(-5.5), "-$5.50");
    }

    #[test]
    fn whole_money_groups_thousands_and_rounds_to_the_dollar() {
        assert_eq!(money_whole(0.0), "$0");
        assert_eq!(money_whole(986.4), "$986");
        assert_eq!(money_whole(1500.0), "$1,500");
        assert_eq!(money_whole(1_234_567.5), "$1,234,568");
        assert_eq!(money_whole(-0.4), "$0");
        assert_eq!(money_whole(-1234.0), "-$1,234");
    }

    #[test]
    fn axis_labels_are_short_and_round() {
        for (n, money, tokens) in [
            (0.0, "$0", "0"),
            (0.05, "$0.05", "0.05"),
            (0.25, "$0.25", "0.25"),
            (1.25, "$1.25", "1.25"),
            (12.5, "$12.5", "12.5"),
            (250.0, "$250", "250"),
            (999.9, "$1K", "1K"),
            (2_500.0, "$2.5K", "2.5K"),
            (500_000.0, "$500K", "500K"),
            (2_500_000.0, "$2.5M", "2.5M"),
            (1_000_000_000.0, "$1B", "1B"),
        ] {
            assert_eq!(axis_money(n), money, "{n}");
            assert_eq!(axis_tokens(n), tokens, "{n}");
        }
    }

    #[test]
    fn changes_in_money_carry_their_sign_and_no_sign_for_nothing() {
        assert_eq!(signed_money(1.2), "+$1.20");
        assert_eq!(signed_money(-0.5), "-$0.50");
        assert_eq!(signed_money(0.001), "$0.00");
        assert_eq!(signed_money(-0.001), "$0.00");
    }

    #[test]
    fn bar_fills_in_proportion_and_clamps() {
        assert_eq!(bar(0.5, 4), "\u{2588}\u{2588}\u{2591}\u{2591}");
        assert_eq!(bar(2.0, 2), "\u{2588}\u{2588}");
        assert_eq!(bar(-1.0, 2), "\u{2591}\u{2591}");
    }
}
