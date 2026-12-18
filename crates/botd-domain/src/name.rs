//! The one shape every name in an address has: a bot's, a person's, a
//! daemon's and a device's. Anything that becomes the part of an address
//! before or after the `@` goes through here.

/// The longest a name may be.
pub(crate) const NAME_MAX: usize = 64;

/// Checks that `name` is 1 to 64 lowercase letters, digits and `-`. `what`
/// finishes "is not ..." in the error.
pub(crate) fn check(what: &str, name: &str) -> Result<(), String> {
    let shaped = (1..=NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if shaped {
        Ok(())
    } else {
        Err(format!(
            "`{name}` is not {what}: 1 to {NAME_MAX} lowercase letters, digits and `-`"
        ))
    }
}

/// Lowercases `text`, makes every character that cannot be in a name `-`,
/// and trims `-` from both ends, at most 64 characters. `None` when nothing
/// is left.
pub(crate) fn tidy(text: &str) -> Option<String> {
    let mut name: String = text
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect();
    name.truncate(NAME_MAX);
    let name = name.trim_matches('-');
    (!name.is_empty()).then(|| name.to_owned())
}
