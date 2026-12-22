// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Splitting a command line into arguments.

use crate::ProcessError;

/// Splits `line` by the rules documented on `ChildProcess::start_command_line`.
pub(crate) fn split(line: &str) -> Result<Vec<String>, ProcessError> {
    let mut args = Vec::new();
    // `None` between arguments, so that `""` can still produce an empty one.
    let mut current: Option<String> = None;
    let mut open_quote: Option<usize> = None;
    for (position, c) in line.char_indices() {
        match c {
            '"' => {
                current.get_or_insert_default();
                open_quote = match open_quote {
                    Some(_) => None,
                    None => Some(position),
                };
            }
            ' ' if open_quote.is_none() => args.extend(current.take()),
            _ => current.get_or_insert_default().push(c),
        }
    }
    if let Some(position) = open_quote {
        return Err(ProcessError::UnterminatedQuote { position });
    }
    args.extend(current);
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b1_command_line_splitting_vectors() {
        let vectors: &[(&str, &[&str])] = &[
            ("", &[]),
            ("   ", &[]),
            ("prog", &["prog"]),
            ("prog a b", &["prog", "a", "b"]),
            ("  prog   a  ", &["prog", "a"]),
            (r#""my prog" a"#, &["my prog", "a"]),
            (r#"prog "a  b" c"#, &["prog", "a  b", "c"]),
            (r#"prog a"b c"d"#, &["prog", "ab cd"]),
            (r#"prog --out="x y""#, &["prog", "--out=x y"]),
            (r#"prog "" b"#, &["prog", "", "b"]),
            (r#"prog """#, &["prog", ""]),
            (r#"prog "a""b""#, &["prog", "ab"]),
            (
                r#""C:\Program Files\x.exe" C:\d\"#,
                &[r"C:\Program Files\x.exe", r"C:\d\"],
            ),
            (r#"prog "C:\d\" z"#, &["prog", r"C:\d\", "z"]),
            ("prog 'a b'", &["prog", "'a", "b'"]),
            ("prog a\tb\nc", &["prog", "a\tb\nc"]),
            ("prog $HOME *", &["prog", "$HOME", "*"]),
            ("prög \"ü é\"", &["prög", "ü é"]),
        ];
        for (line, expected) in vectors {
            assert_eq!(split(line).unwrap(), *expected, "{line:?}");
        }
    }

    #[test]
    fn b1_unterminated_quote_is_an_error() {
        for (line, position) in [("\"", 0), ("prog \"a b", 5), ("p \"a\" \"", 6)] {
            assert_eq!(
                split(line),
                Err(ProcessError::UnterminatedQuote { position }),
                "{line:?}"
            );
        }
    }
}
