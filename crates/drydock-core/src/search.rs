use std::path::PathBuf;

use pinyin::ToPinyinMulti;

/// Origin / behavior kind for an item shown in the Quick Launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickLaunchKind {
    DrydockInstalled,
    DrydockCatalog,
    CustomLocal,
    StartMenu,
    UnityProject,
    /// A live session. Selection opens a reviewed file handoff, never a process.
    Device,
}

/// Unified launchable or installable entry displayed in the Quick Launcher (`Alt+Space`).
#[derive(Debug, Clone)]
pub struct QuickLaunchItem {
    /// Stable key used for launch history & tray menu dispatch (`drydock:<id>`, `custom:<id>`, `startmenu:<key>`, `unityproj:<id>`).
    pub key: String,
    pub app_id: String,
    pub name: String,
    pub subtitle: String,
    pub category: String,
    pub source_label: String,
    pub kind: QuickLaunchKind,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub launch_count: u32,
    pub last_launched_ms: i64,
    pub open_dir_path: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub search_keys: PinyinKeys,
}

/// Precomputed searchable forms for Chinese + English Pinyin fuzzy matching (including polyphones).
#[derive(Debug, Clone)]
pub struct PinyinKeys {
    pub raw_lower: String,
    pub full_pinyins: Vec<String>,
    pub initials_list: Vec<String>,
    pub extra_lower: Vec<String>,
}

impl PinyinKeys {
    pub fn build(primary: &str, extras: &[&str]) -> Self {
        let raw_lower = primary.to_ascii_lowercase();
        let (full_pinyins, initials_list) = to_pinyin_variants(primary);
        let mut extra_lower = Vec::new();
        for s in extras {
            if s.trim().is_empty() {
                continue;
            }
            let low = s.to_ascii_lowercase();
            extra_lower.push(low);
            let (fps, inits) = to_pinyin_variants(s);
            for v in fps.into_iter().chain(inits) {
                if !v.is_empty() && !extra_lower.contains(&v) {
                    extra_lower.push(v);
                }
            }
        }
        Self {
            raw_lower,
            full_pinyins,
            initials_list,
            extra_lower,
        }
    }

    /// Returns a match score (`Some(score)`, higher is better) if `query` matches,
    /// supporting exact text, Chinese Pinyin full spelling (`weixin`), Pinyin initials
    /// (`wx`, `wyyy`), polyphones (`音乐` -> `yinyue` & `yinle`), mixed Chinese+ASCII
    /// (`unitybjq`), and subsequence fuzzy matching.
    pub fn score(&self, query: &str) -> Option<i64> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Some(0);
        }

        if let Some(s) = score_direct_text(&self.raw_lower, &q) {
            return Some(s);
        }

        let q_compact: String = q.chars().filter(|c| !c.is_whitespace()).collect();
        if !q_compact.is_empty()
            && let Some(s) = score_pinyin_lists(&self.full_pinyins, &self.initials_list, &q_compact)
        {
            return Some(s);
        }

        for extra in &self.extra_lower {
            if extra == &q {
                return Some(600);
            }
            if extra.starts_with(&q) {
                return Some(520);
            }
            if extra.contains(&q) {
                return Some(440);
            }
        }

        for init in &self.initials_list {
            if let Some(s) = fuzzy_subsequence_score(&q_compact, init) {
                return Some(380 + s);
            }
        }
        for full in &self.full_pinyins {
            if let Some(s) = fuzzy_subsequence_score(&q_compact, full) {
                return Some(320 + s);
            }
        }
        fuzzy_subsequence_score(&q_compact, &self.raw_lower).map(|s| 300 + s)
    }
}

fn score_direct_text(raw_lower: &str, q: &str) -> Option<i64> {
    if raw_lower == q {
        return Some(1000);
    }
    if raw_lower.starts_with(q) {
        return Some(850);
    }
    raw_lower.find(q).map(|pos| 700 - (pos as i64).min(200))
}

fn score_pinyin_lists(fulls: &[String], initials: &[String], q_compact: &str) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut consider = |val: i64| {
        best = Some(best.map_or(val, |cur| cur.max(val)));
    };

    for init in initials {
        if init == q_compact {
            consider(900);
        } else if init.starts_with(q_compact) {
            consider(820);
        } else if init.contains(q_compact) {
            consider(680);
        }
    }
    for full in fulls {
        if full == q_compact {
            consider(880);
        } else if full.starts_with(q_compact) {
            consider(780);
        } else if full.contains(q_compact) {
            consider(640);
        }
    }
    best
}

/// Converts a string into its primary `(full_pinyin, initials)` pair.
pub fn to_pinyin_forms(text: &str) -> (String, String) {
    let (mut fulls, mut inits) = to_pinyin_variants(text);
    (
        fulls.drain(..).next().unwrap_or_default(),
        inits.drain(..).next().unwrap_or_default(),
    )
}

/// Generates polyphone-aware `(full_pinyins, initials_list)` variants, capped at 16
/// combinations to guarantee bounded memory and instant indexing.
pub fn to_pinyin_variants(text: &str) -> (Vec<String>, Vec<String>) {
    const MAX_VARIANTS: usize = 16;

    let mut fulls = vec![String::with_capacity(text.len() * 2)];
    let mut inits = vec![String::with_capacity(text.len())];
    let mut prev_was_alnum = false;

    for ch in text.chars() {
        if let Some(multi) = ch.to_pinyin_multi() {
            let mut readings: Vec<&str> = Vec::new();
            for py in multi {
                let plain = py.plain();
                if !readings.contains(&plain) {
                    readings.push(plain);
                }
            }
            if !readings.is_empty() {
                expand_variants(&mut fulls, &readings, MAX_VARIANTS);
                let mut first_letters: Vec<String> = Vec::new();
                for r in &readings {
                    if let Some(c) = r.chars().next() {
                        let s = c.to_string();
                        if !first_letters.contains(&s) {
                            first_letters.push(s);
                        }
                    }
                }
                let refs: Vec<&str> = first_letters.iter().map(String::as_str).collect();
                expand_variants(&mut inits, &refs, MAX_VARIANTS);
            }
            prev_was_alnum = false;
        } else if ch.is_ascii_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            let keep_in_init =
                !prev_was_alnum || ch.is_ascii_uppercase() || ch.is_ascii_digit() || fulls[0].len() <= 12;
            for f in &mut fulls {
                f.push(lower);
            }
            if keep_in_init {
                for i in &mut inits {
                    i.push(lower);
                }
            }
            prev_was_alnum = true;
        } else {
            prev_was_alnum = false;
        }
    }

    (fulls, inits)
}

fn expand_variants(acc: &mut Vec<String>, choices: &[&str], cap: usize) {
    if choices.len() == 1 || acc.len() >= cap {
        for s in acc.iter_mut() {
            s.push_str(choices[0]);
        }
        return;
    }
    let mut next = Vec::with_capacity((acc.len() * choices.len()).min(cap));
    for base in acc.iter() {
        for choice in choices {
            if next.len() >= cap {
                break;
            }
            let mut s = base.clone();
            s.push_str(choice);
            next.push(s);
        }
    }
    *acc = next;
}

fn fuzzy_subsequence_score(needle: &str, haystack: &str) -> Option<i64> {
    if needle.is_empty() || haystack.is_empty() {
        return None;
    }
    let mut n_iter = needle.chars();
    let mut current = n_iter.next()?;
    let mut matched = 0usize;
    let mut consecutive = 0i64;
    let mut bonus = 0i64;
    let mut last_hit = false;

    for ch in haystack.chars() {
        if ch == current {
            matched += 1;
            if last_hit {
                consecutive += 1;
                bonus += consecutive * 8;
            } else {
                consecutive = 0;
            }
            last_hit = true;
            match n_iter.next() {
                Some(next) => current = next,
                None => {
                    let coverage = ((matched * 100) / haystack.chars().count().max(1)) as i64;
                    return Some((bonus + coverage).min(180));
                }
            }
        } else {
            last_hit = false;
        }
    }
    None
}

/// Convenience helper for filtering catalog apps with Pinyin support.
pub fn matches_pinyin_query(query: &str, primary: &str, extras: &[&str]) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    PinyinKeys::build(primary, extras).score(q).is_some()
}

/// Ranks a slice of [`QuickLaunchItem`]s for the Quick Launcher query.
/// Empty queries show recently launched & installed apps first.
pub fn search_quick_launch(
    items: &[QuickLaunchItem],
    query: &str,
    limit: usize,
) -> Vec<(QuickLaunchItem, i64)> {
    let trimmed = query.trim();
    let mut scored: Vec<(QuickLaunchItem, i64)> = items
        .iter()
        .filter_map(|item| {
            let text_score = if trimmed.is_empty() {
                0
            } else {
                item.search_keys.score(trimmed)?
            };

            let kind_boost = match item.kind {
                QuickLaunchKind::UnityProject => 200,
                QuickLaunchKind::DrydockInstalled => 180,
                QuickLaunchKind::CustomLocal => 150,
                QuickLaunchKind::StartMenu => 110,
                QuickLaunchKind::Device => 130,
                QuickLaunchKind::DrydockCatalog => 20,
            };

            let pin_boost = if item.pinned { 600 } else { 0 };
            let freq_boost = (i64::from(item.launch_count) * 45).min(360);
            let recency_boost = if item.last_launched_ms > 0 {
                // Recent usage pushes top-of-mind apps clearly above never-launched ones.
                250 + (item.last_launched_ms / 86_400_000).min(100)
            } else {
                0
            };

            let total = if trimmed.is_empty() {
                pin_boost + recency_boost * 2 + freq_boost + kind_boost
            } else {
                text_score * 3 + pin_boost / 3 + kind_boost + freq_boost + (recency_boost / 2)
            };

            Some((item.clone(), total))
        })
        .collect();

    scored.sort_by(|(a, sa), (b, sb)| {
        sb.cmp(sa)
            .then_with(|| b.last_launched_ms.cmp(&a.last_launched_ms))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    scored.truncate(limit);
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_chinese_full_pinyin_and_initials() {
        let keys = PinyinKeys::build("网易云音乐", &["music", "媒体"]);
        assert!(keys.score("网易").is_some());
        assert!(keys.score("wangyiyunyinyue").is_some());
        assert!(keys.score("wyyy").is_some());
        assert!(keys.score("mt").is_some());
        assert!(keys.score("xyz123").is_none());
    }

    #[test]
    fn matches_mixed_english_and_chinese() {
        let keys = PinyinKeys::build("Unity 编辑器 2022", &["unity-2022"]);
        assert!(keys.score("unitybjq").is_some());
        assert!(keys.score("unitybianjiqi").is_some());
        assert!(keys.score("bjq").is_some());
    }
}
