//! "Did you mean...?" suggestions based on substring matching and Levenshtein distance.

use std::collections::HashSet;

/// Exact leading-window prefilter: if `a` and `b` have edit distance `<= max_dist`
/// and `a.len() > max_dist`, at least one of the first `max_dist + 1` chars of `a`
/// must match a char within `b[..b.len().min(2 * max_dist + 1)]`.
/// Proof: matching `a[0..=max_dist]` at index `>= 2 * max_dist + 1` in `b` requires
/// at least `(2 * max_dist + 1) - max_dist = max_dist + 1` insertions; not matching
/// any of them requires `max_dist + 1` deletions/substitutions. Zero false negatives.
fn passes_leading_window_prefilter(a: &[char], b: &[char], max_dist: usize) -> bool {
    if a.len() <= max_dist || b.len() <= max_dist {
        return true;
    }
    let a_prefix = &a[..=max_dist];
    let b_window = &b[..b.len().min(2 * max_dist + 1)];
    a_prefix.iter().any(|ch| b_window.contains(ch))
}

/// Thresholded Levenshtein edit distance reusing scratch rows.
/// Returns `None` early as soon as no edit path can finish with distance `<= max_dist`.
fn levenshtein_bounded(
    a: &[char],
    b: &[char],
    max_dist: usize,
    prev: &mut Vec<usize>,
    curr: &mut Vec<usize>,
) -> Option<usize> {
    let (m, n) = (a.len(), b.len());
    if m.abs_diff(n) > max_dist {
        return None;
    }
    if m == 0 {
        return (n <= max_dist).then_some(n);
    }
    if n == 0 {
        return (m <= max_dist).then_some(m);
    }
    prev.clear();
    prev.extend(0..=n);
    curr.resize(n + 1, 0);
    for (i, &ac) in a.iter().enumerate() {
        let row = i + 1;
        curr[0] = row;
        let mut row_min = row;
        for (j, &bc) in b.iter().enumerate() {
            let cost = usize::from(ac != bc);
            let v = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
            curr[j + 1] = v;
            if v < row_min {
                row_min = v;
            }
        }
        if row_min > max_dist {
            return None;
        }
        std::mem::swap(prev, curr);
    }
    let dist = prev[n];
    (dist <= max_dist).then_some(dist)
}

/// Returns up to `max` candidates similar to `query` (case-insensitive),
/// prioritizing exact, prefix, substring matches, and smaller Levenshtein distance.
pub fn suggest_similar(
    query: &str,
    candidates: impl IntoIterator<Item = impl AsRef<str>>,
    max: usize,
) -> Vec<String> {
    let q_trim = query.trim();
    if q_trim.is_empty() || max == 0 {
        return Vec::new();
    }
    let q = q_trim.to_lowercase();
    let q_chars: Vec<char> = q.chars().collect();
    let q_len = q_chars.len();

    let mut seen: HashSet<String> = HashSet::new();
    let mut scored: Vec<(u8, usize, usize, String, String)> = Vec::new();
    let mut c_chars: Vec<char> = Vec::new();
    let mut prev: Vec<usize> = Vec::new();
    let mut curr: Vec<usize> = Vec::new();

    for cand in candidates {
        let orig = cand.as_ref().trim();
        if orig.is_empty() {
            continue;
        }
        let cl = orig.to_lowercase();
        if !seen.insert(cl.clone()) {
            continue;
        }
        c_chars.clear();
        c_chars.extend(cl.chars());
        let c_len = c_chars.len();
        let min_len = q_len.min(c_len);
        let max_len = q_len.max(c_len);
        let len_diff = q_len.abs_diff(c_len);

        let is_exact = cl == q;
        let is_prefix = !is_exact && (cl.starts_with(&q) || (min_len >= 2 && q.starts_with(&cl)));
        let is_substr =
            !is_exact && !is_prefix && min_len >= 2 && (cl.contains(&q) || q.contains(&cl));

        let (tier, dist) = if is_exact {
            (0, 0)
        } else if is_prefix {
            // When one string is a prefix/substring of the other, Levenshtein == len_diff.
            (1, len_diff)
        } else if is_substr {
            (2, len_diff)
        } else {
            let max_dist = match max_len {
                0..=2 => 1,
                3..=5 => 2,
                6..=12 => 3,
                _ => 4,
            };
            if len_diff > max_dist || !passes_leading_window_prefilter(&q_chars, &c_chars, max_dist)
            {
                continue;
            }
            let Some(d) = levenshtein_bounded(&q_chars, &c_chars, max_dist, &mut prev, &mut curr)
            else {
                continue;
            };
            (3, d)
        };

        scored.push((tier, dist, len_diff, cl, orig.to_owned()));
    }

    scored.sort_by(|a, b| (a.0, a.1, a.2, &a.3).cmp(&(b.0, b.1, b.2, &b.3)));
    scored.into_iter().take(max).map(|x| x.4).collect()
}

/// Formats up to 3 suggestions as `"; did you mean: 'A', 'B'?"`, or empty string if none.
pub fn format_suggestions(
    query: &str,
    candidates: impl IntoIterator<Item = impl AsRef<str>>,
) -> String {
    let matches = suggest_similar(query, candidates, 3);
    if matches.is_empty() {
        return String::new();
    }
    let list: Vec<String> = matches.into_iter().map(|s| format!("'{s}'")).collect();
    format!("; did you mean: {}?", list.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_by_typo_and_substring() {
        let vars = ["Motor1_Speed", "Motor2_Speed", "Pump_Run", "Temp_Furnace"];
        assert_eq!(
            suggest_similar("motor1_sped", vars, 3),
            vec!["Motor1_Speed", "Motor2_Speed"]
        );
        assert_eq!(
            suggest_similar("motor", vars, 3),
            vec!["Motor1_Speed", "Motor2_Speed"]
        );
        assert_eq!(suggest_similar("furnace", vars, 3), vec!["Temp_Furnace"]);
        assert!(suggest_similar("zzzzzzzz", vars, 3).is_empty());
    }

    #[test]
    fn formats_did_you_mean() {
        let items = ["MAST", "FAST", "AUX0"];
        assert_eq!(
            format_suggestions("MASTT", items),
            "; did you mean: 'MAST', 'FAST'?"
        );
        assert_eq!(format_suggestions("nope_xyz_123", items), "");
    }
}
