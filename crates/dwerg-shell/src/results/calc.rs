//! Arithmetic in the overview. A partial expression leaves the other results alone.

pub(super) fn calculate(text: &str) -> Option<String> {
    let input = text.trim();
    if input.len() > 512 || !input.contains(['+', '-', '−', '*', '×', '/', '÷', '^', '%']) {
        return None;
    }
    let point = dwerg_services::clock::decimal_point(|name| std::env::var(name).ok());
    answer(input, point)
}

fn answer(text: &str, point: &str) -> Option<String> {
    let text = text.trim_end_matches('=').trim_end();
    let normalized;
    let mut input = if point != "." && text.contains(point) {
        normalized = text.replace(point, ".");
        normalized.as_str()
    } else {
        text
    };
    let value = expression(&mut input, 0, 0)?;
    if !input.is_empty() || !value.is_finite() {
        return None;
    }
    if value == 0. {
        return Some("0".into());
    }
    // Count places from the first nonzero digit. Rounding can move the decimal point.
    let scientific = format!("{value:.14e}");
    let (mantissa, exponent) = scientific.split_once('e')?;
    let exponent = exponent.parse::<i32>().ok()?;
    let trim = |digits: &str| digits.trim_end_matches('0').trim_end_matches('.').to_owned();
    let result = match exponent {
        -10..=13 => {
            let places = (14 - exponent) as usize;
            trim(&format!("{value:.places$}"))
        }
        14 => format!("{value:.0}"),
        _ => format!("{}e{exponent}", trim(mantissa)),
    };
    Some(result.replace('.', point))
}

/// Binding powers increase with precedence. Exponents bind from the right.
fn expression(input: &mut &str, minimum: u8, depth: u8) -> Option<f64> {
    if depth > 32 {
        return None;
    }
    *input = input.trim_start();
    let mut left = if let Some(after) = input.strip_prefix('(') {
        *input = after;
        let inner = expression(input, 0, depth + 1)?;
        *input = input.strip_prefix(')')?;
        inner
    } else if let Some(after) = input.strip_prefix(['-', '−']) {
        *input = after;
        -expression(input, 3, depth + 1)?
    } else {
        let end = input.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(input.len());
        let number = input[..end].parse::<f64>().ok()?;
        *input = &input[end..];
        number
    };
    loop {
        *input = input.trim_start();
        let Some(op) = input.chars().next() else { break };
        let precedence = match op {
            '+' | '-' | '−' => 1,
            '*' | '×' | '/' | '÷' => 2,
            '^' => 3,
            '%' => 4,
            _ => break,
        };
        if precedence < minimum {
            break;
        }
        *input = &input[op.len_utf8()..];
        if op == '%' {
            left /= 100.;
            continue;
        }
        let right = expression(input, precedence + u8::from(op != '^'), depth + 1)?;
        left = match op {
            '+' => left + right,
            '-' | '−' => left - right,
            '*' | '×' => left * right,
            '/' | '÷' => left / right,
            '^' => left.powf(right),
            _ => return None,
        };
        if !left.is_finite() {
            return None;
        }
    }
    Some(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_uses_precedence_and_can_be_incomplete() {
        for (text, expected) in [
            ("2 + 3 × 4", "14"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("(5-3)÷4", "0.5"),
            ("50% * 8", "4"),
            ("0.1+0.2=", "0.3"),
            ("1000000.1+0.2", "1000000.3"),
            ("123456.7*1000", "123456700"),
            ("1/3", "0.333333333333333"),
            ("10^14", "100000000000000"),
            ("1.5*10^18", "1.5e18"),
            ("10^-12", "1e-12"),
        ] {
            assert_eq!(answer(text, ".").as_deref(), Some(expected), "{text}");
        }
        for text in ["2 +", "3/0", "1 2+3", "42", "12*3px", "(4+3", "3.4.5-2", "++1", &"-".repeat(513)] {
            assert_eq!(calculate(text), None, "{text}");
        }
    }

    #[test]
    fn decimal_comma_is_used_in_the_answer_too() {
        for (text, expected) in [("1,5*2", "3"), ("1.5+0.2", "1,7"), ("1,5+0.25", "1,75"), ("1,5*10^18", "1,5e18")] {
            assert_eq!(answer(text, ",").as_deref(), Some(expected), "{text}");
        }
        for text in ["1.000,5+2", "1,000.5+2", "1,2,3+1"] {
            assert_eq!(answer(text, ","), None);
        }
        assert_eq!(answer("1,5*2", "."), None);
    }
}
