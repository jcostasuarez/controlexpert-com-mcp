//! "Did you mean...?" suggestions based on substring matching and Levenshtein distance.

use std::collections::HashSet;

/// Levenshtein edit distance (in Unicode scalar values) between `a` and `b`.
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (m, n) = (a.len(), b.len());
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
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
    let q_len = q.chars().count();

    let mut seen: HashSet<String> = HashSet::new();
    let mut scored: Vec<(u8, usize, usize, String, String)> = Vec::new();

    for cand in candidates {
        let orig = cand.as_ref().trim();
        if orig.is_empty() {
            continue;
        }
        let cl = orig.to_lowercase();
        if !seen.insert(cl.clone()) {
            continue;
        }
        let c_len = cl.chars().count();
        let min_len = q_len.min(c_len);
        let max_len = q_len.max(c_len);
        let is_exact = cl == q;
        let is_prefix = cl.starts_with(&q) || (min_len >= 2 && q.starts_with(&cl));
        let is_substr = min_len >= 2 && (cl.contains(&q) || q.contains(&cl));
        let dist = levenshtein(&q, &cl);
        let max_dist = match max_len {
            0..=2 => 1,
            3..=5 => 2,
            6..=12 => 3,
            _ => 4,
        };

        let tier = if is_exact {
            0
        } else if is_prefix {
            1
        } else if is_substr {
            2
        } else if dist <= max_dist {
            3
        } else {
            continue;
        };

        let len_diff = q_len.abs_diff(c_len);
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
