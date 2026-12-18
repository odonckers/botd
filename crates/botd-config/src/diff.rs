//! A unified diff of two texts, for the activity log and for the approvals
//! that show a person what a change would do.
//!
//! It compares whole lines with a longest-common-subsequence table, and
//! shows two lines of context around each change. Files here are at most
//! some thousands of lines, so the table stays small; a pair too large for it
//! is shown as the old text removed and the new text added.

use crate::key::ResolvedKey;
use crate::secrets::hide;

/// What the diff of a change to a secret key says in place of the change.
pub const SECRET_NOTE: &str = "(the value is a secret and is not shown)\n";

/// The diff of a change to `key` from `before` to `after`, safe to show to
/// anyone: the key's own value is not in it when it is a secret, and no
/// other secret of the file is, even in the lines around the change.
pub fn change(key: &ResolvedKey, before: &str, after: &str) -> String {
    if before == after {
        String::new()
    } else if key.secret() {
        SECRET_NOTE.to_owned()
    } else {
        unified(&hide(key.kind(), before), &hide(key.kind(), after))
    }
}

/// Lines of context kept around a change.
const CONTEXT: usize = 2;

/// The largest table, in cells, the diff builds.
const MAX_CELLS: usize = 4_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op<'a> {
    Keep(&'a str),
    Remove(&'a str),
    Add(&'a str),
}

/// The unified diff from `before` to `after`, or empty when they are equal.
/// Each line starts with a space (kept), `-` (removed) or `+` (added), and a
/// gap between changes reads `…`.
pub fn unified(before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let ops = ops(&lines(before), &lines(after));
    let mut shown = vec![false; ops.len()];
    for (at, op) in ops.iter().enumerate() {
        if !matches!(op, Op::Keep(_)) {
            let from = at.saturating_sub(CONTEXT);
            let to = (at + CONTEXT + 1).min(ops.len());
            shown[from..to].fill(true);
        }
    }
    let mut out = String::new();
    let mut gap = false;
    for (op, show) in ops.iter().zip(shown) {
        if !show {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push_str("…\n");
        }
        gap = false;
        let (mark, line) = match op {
            Op::Keep(line) => (' ', line),
            Op::Remove(line) => ('-', line),
            Op::Add(line) => ('+', line),
        };
        out.push(mark);
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().collect()
}

fn ops<'a>(before: &[&'a str], after: &[&'a str]) -> Vec<Op<'a>> {
    // The common start and end need no table.
    let start = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let end = before[start..]
        .iter()
        .rev()
        .zip(after[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (
        &before[start..before.len() - end],
        &after[start..after.len() - end],
    );
    let mut ops: Vec<Op> = before[..start].iter().map(|l| Op::Keep(l)).collect();
    ops.extend(middle(old, new));
    ops.extend(before[before.len() - end..].iter().map(|l| Op::Keep(l)));
    ops
}

fn middle<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<Op<'a>> {
    let (rows, cols) = (old.len() + 1, new.len() + 1);
    if rows.saturating_mul(cols) > MAX_CELLS {
        return old
            .iter()
            .map(|l| Op::Remove(l))
            .chain(new.iter().map(|l| Op::Add(l)))
            .collect();
    }
    // `table[i][j]` is the length of the longest common run of `old[i..]` and
    // `new[j..]`.
    let mut table = vec![0_u32; rows * cols];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i * cols + j] = if old[i] == new[j] {
                table[(i + 1) * cols + j + 1] + 1
            } else {
                table[(i + 1) * cols + j].max(table[i * cols + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut ops = Vec::new();
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            ops.push(Op::Keep(old[i]));
            i += 1;
            j += 1;
        } else if table[(i + 1) * cols + j] >= table[i * cols + j + 1] {
            ops.push(Op::Remove(old[i]));
            i += 1;
        } else {
            ops.push(Op::Add(new[j]));
            j += 1;
        }
    }
    ops.extend(old[i..].iter().map(|l| Op::Remove(l)));
    ops.extend(new[j..].iter().map(|l| Op::Add(l)));
    ops
}

#[cfg(test)]
mod tests {
    use super::unified;

    #[test]
    fn equal_texts_have_no_diff() {
        assert_eq!(unified("a\nb\n", "a\nb\n"), "");
    }

    #[test]
    fn a_changed_line_shows_with_its_neighbours() {
        let diff = unified("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nc\nX\ne\nf\ng\n");
        assert_eq!(diff, " b\n c\n-d\n+X\n e\n f\n");
    }

    #[test]
    fn two_changes_far_apart_are_joined_by_a_gap_mark() {
        let before = (0..20)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let after = before
            .replace("\n2\n", "\ntwo\n")
            .replace("\n17\n", "\nseventeen\n");
        let diff = unified(&before, &after);
        assert!(diff.contains("-2\n+two\n"));
        assert!(diff.contains("…\n"));
        assert!(diff.contains("-17\n+seventeen\n"));
    }

    #[test]
    fn a_new_file_is_all_additions() {
        assert_eq!(unified("", "a\nb\n"), "+a\n+b\n");
    }
}
