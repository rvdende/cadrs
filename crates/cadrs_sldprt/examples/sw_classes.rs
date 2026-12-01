//! Counts, over many parts, the classes each part's feature tree defines (by scanning for class
//! definitions), so the most common unread ones can be found.
fn main() {
    let mut count: std::collections::BTreeMap<String, usize> = Default::default();
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let cfg = doc.active_config().unwrap_or(0);
        let Some(s) = doc.streams.get(&format!("Config-{cfg}-ResolvedFeatures")) else {
            continue;
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut i = 0;
        while i + 7 < s.len() {
            if s[i] == 0xff && s[i + 1] == 0xff && s[i + 3] == 0 && s[i + 5] == 0 {
                let n = s[i + 4] as usize;
                if (5..64).contains(&n) && i + 6 + n <= s.len() {
                    let name = &s[i + 6..i + 6 + n];
                    if (name[0].is_ascii_alphabetic())
                        && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    {
                        seen.insert(String::from_utf8_lossy(name).into_owned());
                        i += 6 + n;
                        continue;
                    }
                }
            }
            i += 1;
        }
        for c in seen {
            *count.entry(c).or_default() += 1;
        }
    }
    let mut v: Vec<_> = count.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (c, n) in v {
        println!("{n:4} {c}");
    }
}
