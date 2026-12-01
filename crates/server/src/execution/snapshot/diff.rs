use super::{CONTEXT_LINES, MAX_DIFF_BYTES, MAX_LCS_CELLS};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Equal(usize),
    Delete(usize),
    Insert(usize),
}

pub(super) fn unified_diff(path: &str, old: Option<&str>, new: Option<&str>) -> Option<String> {
    let old_lines = old.map(split_lines).unwrap_or_default();
    let new_lines = new.map(split_lines).unwrap_or_default();
    let edits = edits(&old_lines, &new_lines)?;
    let old_header = if old.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let new_header = if new.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    let mut out = format!("--- {old_header}\n+++ {new_header}\n");
    let changed: Vec<_> = edits
        .iter()
        .enumerate()
        .filter_map(|(index, edit)| (!matches!(edit, Edit::Equal(_))).then_some(index))
        .collect();
    if changed.is_empty() {
        // The /dev/null header records creation or deletion of an empty file.
        // There are no content lines for a hunk.
        return (out.len() <= MAX_DIFF_BYTES).then_some(out);
    }
    let mut groups = Vec::<(usize, usize)>::new();
    let mut first = changed[0];
    let mut last = changed[0];
    for &next in changed.iter().skip(1) {
        let gap = edits[last + 1..next]
            .iter()
            .filter(|edit| matches!(edit, Edit::Equal(_)))
            .count();
        if gap > CONTEXT_LINES * 2 {
            groups.push(context_range(&edits, first, last));
            first = next;
        }
        last = next;
    }
    groups.push(context_range(&edits, first, last));

    let mut previous_end = 0;
    let (mut old_before, mut new_before) = (0, 0);
    for (start, end) in groups {
        let (old_gap, new_gap) = counts(&edits[previous_end..start]);
        old_before += old_gap;
        new_before += new_gap;
        let (old_count, new_count) = counts(&edits[start..end]);
        let old_start = if old_count == 0 {
            old_before
        } else {
            old_before + 1
        };
        let new_start = if new_count == 0 {
            new_before
        } else {
            new_before + 1
        };
        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for edit in &edits[start..end] {
            match *edit {
                Edit::Equal(index) => render_line(&mut out, ' ', old_lines[index]),
                Edit::Delete(index) => render_line(&mut out, '-', old_lines[index]),
                Edit::Insert(index) => render_line(&mut out, '+', new_lines[index]),
            }
        }
        if out.len() > MAX_DIFF_BYTES {
            return None;
        }
        previous_end = end;
        old_before += old_count;
        new_before += new_count;
    }
    (out.len() <= MAX_DIFF_BYTES).then_some(out)
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn edits(old: &[&str], new: &[&str]) -> Option<Vec<Edit>> {
    let mut prefix = 0;
    while prefix < old.len().min(new.len()) && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix
        < old
            .len()
            .saturating_sub(prefix)
            .min(new.len().saturating_sub(prefix))
        && old[old.len() - suffix - 1] == new[new.len() - suffix - 1]
    {
        suffix += 1;
    }
    let old_middle = &old[prefix..old.len() - suffix];
    let new_middle = &new[prefix..new.len() - suffix];
    let cells = old_middle
        .len()
        .checked_add(1)?
        .checked_mul(new_middle.len().checked_add(1)?)?;
    let mut result = Vec::with_capacity(old.len() + new.len());
    result.extend((0..prefix).map(Edit::Equal));
    if cells > MAX_LCS_CELLS {
        // Keep the unchanged ends and represent the entire middle as one
        // replacement when finding the shortest edit would exceed the budget.
        result.extend((prefix..old.len() - suffix).map(Edit::Delete));
        result.extend((prefix..new.len() - suffix).map(Edit::Insert));
        result.extend((old.len() - suffix..old.len()).map(Edit::Equal));
        return Some(result);
    }
    let columns = new_middle.len() + 1;
    let mut table = vec![0u32; cells];
    for i in (0..old_middle.len()).rev() {
        for j in (0..new_middle.len()).rev() {
            table[i * columns + j] = if old_middle[i] == new_middle[j] {
                table[(i + 1) * columns + j + 1] + 1
            } else {
                table[(i + 1) * columns + j].max(table[i * columns + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < old_middle.len() && j < new_middle.len() {
        if old_middle[i] == new_middle[j] {
            result.push(Edit::Equal(prefix + i));
            i += 1;
            j += 1;
        } else if table[(i + 1) * columns + j] >= table[i * columns + j + 1] {
            result.push(Edit::Delete(prefix + i));
            i += 1;
        } else {
            result.push(Edit::Insert(prefix + j));
            j += 1;
        }
    }
    while i < old_middle.len() {
        result.push(Edit::Delete(prefix + i));
        i += 1;
    }
    while j < new_middle.len() {
        result.push(Edit::Insert(prefix + j));
        j += 1;
    }
    result.extend((old.len() - suffix..old.len()).map(Edit::Equal));
    Some(result)
}

fn context_range(edits: &[Edit], first: usize, last: usize) -> (usize, usize) {
    let mut start = first;
    let mut before = 0;
    while start > 0 && before < CONTEXT_LINES {
        if matches!(edits[start - 1], Edit::Equal(_)) {
            start -= 1;
            before += 1;
        } else {
            break;
        }
    }
    let mut end = last + 1;
    let mut after = 0;
    while end < edits.len() && after < CONTEXT_LINES {
        if matches!(edits[end], Edit::Equal(_)) {
            end += 1;
            after += 1;
        } else {
            break;
        }
    }
    (start, end)
}

fn counts(edits: &[Edit]) -> (usize, usize) {
    edits.iter().fold((0, 0), |(old, new), edit| match edit {
        Edit::Equal(_) => (old + 1, new + 1),
        Edit::Delete(_) => (old + 1, new),
        Edit::Insert(_) => (old, new + 1),
    })
}

fn render_line(out: &mut String, prefix: char, line: &str) {
    out.push(prefix);
    out.push_str(line);
    if !line.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
}
