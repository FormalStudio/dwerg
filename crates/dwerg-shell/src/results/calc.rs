//! Arithmetic in the overview. A partial expression leaves the other results alone.

pub(super) fn calculate(text: &str) -> Option<String> {
    let mut input = text.trim().trim_end_matches('=').trim_end();
    if input.len() > 512 || !input.contains(['+', '-', '−', '*', '×', '/', '÷', '^', '%']) {
        return None;
    }
    let value = expression(&mut input, 0, 0)?;
    if !input.is_empty() || !value.is_finite() {
        return None;
    }
    if value == 0. {
        return Some("0".into());
    }
    if !(1e-10..1e15).contains(&value.abs()) {
        return Some(format!("{value:e}"));
    }
    Some(format!("{value:.12}").trim_end_matches('0').trim_end_matches('.').into())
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
        for (text, answer) in [
            ("2 + 3 × 4", "14"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("(5-3)÷4", "0.5"),
            ("50% * 8", "4"),
            ("0.1+0.2=", "0.3"),
        ] {
            assert_eq!(calculate(text).as_deref(), Some(answer), "{text}");
        }
        for text in ["2 +", "3/0", "1 2+3", "42", "12*3px", "(4+3", "3.4.5-2", "++1", &"-".repeat(513)] {
            assert_eq!(calculate(text), None, "{text}");
        }
    }
}
