pub(super) fn wildcard(pattern: &str, path: &str) -> bool {
    let pattern: Vec<_> = pattern.chars().collect();
    let path: Vec<_> = path.chars().collect();
    let mut previous = vec![false; path.len() + 1];
    let mut next = previous.clone();
    previous[0] = true;
    let mut index = 0;
    while index < pattern.len() {
        let token = pattern[index];
        index += 1;
        if token == '*' {
            let start = index - 1;
            while pattern.get(index) == Some(&'*') {
                index += 1;
            }
            let double = index - start >= 2
                && (start == 0 || pattern[start - 1] == '/')
                && (index == pattern.len() || pattern[index] == '/');
            if double && pattern.get(index) == Some(&'/') {
                index += 1;
                let mut reachable = previous[0];
                next[0] = reachable;
                for (i, character) in path.iter().enumerate() {
                    next[i + 1] = previous[i + 1] || (reachable && *character == '/');
                    reachable |= previous[i + 1];
                }
            } else {
                next[0] = previous[0];
                for (i, character) in path.iter().enumerate() {
                    next[i + 1] = previous[i + 1] || (next[i] && (double || *character != '/'));
                }
            }
        } else {
            let (token, escaped) = if token == '\\' && index < pattern.len() {
                index += 1;
                (pattern[index - 1], true)
            } else {
                (token, false)
            };
            let class = (token == '[' && !escaped)
                .then(|| pattern[index..].iter().position(|c| *c == ']'))
                .flatten()
                .map(|end| &pattern[index..index + end]);
            if let Some(class) = class {
                index += class.len() + 1;
            }
            next[0] = false;
            for (i, character) in path.iter().enumerate() {
                next[i + 1] = previous[i]
                    && match class {
                        Some(class) => *character != '/' && character_class(class, *character),
                        None if token == '?' && !escaped => *character != '/',
                        None => *character == token,
                    };
            }
        }
        std::mem::swap(&mut previous, &mut next);
    }
    previous[path.len()]
}

fn character_class(class: &[char], character: char) -> bool {
    let negated = matches!(class.first(), Some('!' | '^'));
    let mut values = &class[usize::from(negated)..];
    while let Some(&first) = values.first() {
        let (matched, count) = match values {
            [start, '-', end, ..] => ((*start..=*end).contains(&character), 3),
            _ => (first == character, 1),
        };
        if matched {
            return !negated;
        }
        values = &values[count..];
    }
    negated
}
