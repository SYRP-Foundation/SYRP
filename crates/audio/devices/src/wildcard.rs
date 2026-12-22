// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Device name patterns.

/// Whether all of `name` matches `pattern`, where `*` stands for any run of characters and `?`
/// for any one. Letters match in either case.
pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where to resume when a match fails: after the last `*`, one character further into `name`.
    let mut resume = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                p += 1;
                resume = Some((p, n));
            }
            Some(&c) if c == '?' || c == name[n] => (p, n) = (p + 1, n + 1),
            _ => match &mut resume {
                Some((after, start)) => {
                    *start += 1;
                    (p, n) = (*after, *start);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn b1_device_name_patterns() {
        for (pattern, name, expected) in [
            ("USB Audio", "usb audio", true),
            ("USB", "USB Audio", false),
            ("USB*", "USB Audio", true),
            ("*audio", "USB Audio Audio", true),
            ("*a*b*c", "xxaxxbxxbc", true),
            ("*a*b*c", "xxaxxbxxcb", false),
            ("U?B", "USB", true),
            ("U?B", "UB", false),
            ("**", "", true),
            ("?", "", false),
            ("", "", true),
            ("", "x", false),
            ("?", "é", true),
        ] {
            assert_eq!(matches(pattern, name), expected, "{pattern:?} {name:?}");
        }
    }
}
