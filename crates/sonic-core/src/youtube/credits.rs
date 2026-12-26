use super::*;

pub(super) fn year_from_full_entry(entry: &YtDlpFullEntry) -> Option<String> {
    if let Some(y) = entry.release_year {
        return Some(y.to_string());
    }
    entry.release_date.as_ref().and_then(|d| {
        let year: String = d.chars().take(4).collect();
        (year.chars().count() == 4).then_some(year)
    })
}

pub(super) fn full_entry_artist(info: &YtDlpFullEntry) -> Option<String> {
    let title = info
        .track
        .as_deref()
        .or(info.title.as_deref())
        .unwrap_or("");
    let filtered = performer_credits(info, &[], title);
    (!filtered.is_empty()).then_some(filtered)
}

pub(super) static FEAT_RE: Lazy<regex::Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"(?i)[\(\[]\s*(?:feat|ft|featuring|with)\.?\s+([^\)\]]+)[\)\]]|\b(?:feat|ft|featuring)\.?\s+(.+)$",
    )
    .unwrap()
});

pub(super) static FEAT_SPLIT_RE: Lazy<regex::Regex> =
    Lazy::new(|| regex::Regex::new(r"(?i)\s*(?:,|&|\+|\band\b|\bx\b)\s*").unwrap());

pub(crate) fn featured_from_title(title: &str) -> Vec<String> {
    let Some(caps) = FEAT_RE.captures(title) else {
        return Vec::new();
    };
    let raw = caps
        .get(1)
        .or_else(|| caps.get(2))
        .map(|m| m.as_str())
        .unwrap_or("");
    FEAT_SPLIT_RE
        .split(raw)
        .map(|s| {
            s.trim()
                .trim_matches(|c| c == '.' || c == ')' || c == ']')
                .trim()
        })
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn contains_artist_credit(csv: &str, candidate: &str) -> bool {
    let candidate = candidate.trim();
    !candidate.is_empty()
        && csv
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(candidate))
}

// Appends featured artists named in `title` that `artist` doesn't already credit.
pub(super) fn merge_featured_artists(artist: &str, title: &str) -> String {
    let mut out = artist.trim().to_string();
    for name in featured_from_title(title) {
        if !contains_artist_credit(&out, &name) {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(&name);
        }
    }
    out
}

pub(super) static LEGAL_CREDIT_RE: Lazy<Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"^\s*(?:[A-Za-z]\.\s+)+[A-Za-z][A-Za-z'’\-]*(?:\s+[A-Za-z][A-Za-z'’\-]*)*\s*$",
    )
    .unwrap()
});
pub(super) static ROLE_LEAD_RE: Lazy<Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"(?i)^\s*(?:producer|prod\.?|writer|written\s+by|composer|lyricist|songwriter|mixer|mixed\s+by|engineer|mastering|remixer|arranger|arr\.?|programming|host|narrator|dj|feat\.?|featuring|ft\.?)(?:\b|:)",
    )
    .unwrap()
});
pub(super) static ROLE_TAIL_RE: Lazy<Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"(?i)\b(?:producer|writer|composer|lyricist|songwriter|mixer|engineer|remixer|arranger|programming|mastering|director|coordinator)\s*$",
    )
    .unwrap()
});
pub(super) static CREDIT_VALUE_SPLIT_RE: Lazy<Regex> =
    Lazy::new(|| regex::Regex::new(r"\s*(?:,|/|;)\s*").unwrap());

pub(crate) fn push_unique_credit(out: &mut Vec<String>, name: String) {
    let name = name.trim().to_string();
    if !name.is_empty() && !out.iter().any(|v| v.eq_ignore_ascii_case(&name)) {
        out.push(name);
    }
}

pub(crate) fn is_placeholder_credit(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "unknown" | "various" | "various artists" | "none" | "n/a" | "copyright control"
    )
}

pub(crate) fn is_inverted_or_alias_credit(name: &str, primary_candidates: &[String]) -> bool {
    let trimmed = name.trim();
    if trimmed.contains(',')
        && trimmed.chars().any(|c| c.is_ascii_alphabetic())
        && trimmed == trimmed.to_uppercase()
    {
        return true;
    }
    if let Some((last, first)) = trimmed.split_once(',') {
        let reordered = format!("{} {}", first.trim(), last.trim());
        if primary_candidates
            .iter()
            .any(|p| p.eq_ignore_ascii_case(reordered.trim()))
        {
            return true;
        }
    }
    false
}

pub(super) fn normalize_role_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub(super) fn is_explicit_performer_label(label: &str) -> bool {
    matches!(
        label,
        "main artist"
            | "primary artist"
            | "featured artist"
            | "featured performance"
            | "featured vocals"
            | "artist"
    )
}

pub(super) fn is_non_performer_role_label(label: &str) -> bool {
    if is_explicit_performer_label(label)
        || label == "associated performer"
        || label == "released on"
    {
        return false;
    }
    const KEYWORDS: &[&str] = &[
        "producer",
        "production",
        "additionalproducer",
        "writer",
        "written",
        "composer",
        "composed",
        "lyricist",
        "songwriter",
        "author",
        "adapter",
        "arranger",
        "arranged",
        "hornarranger",
        "stringarranger",
        "recordingarranger",
        "mixer",
        "mixed",
        "mixing",
        "re-mixer",
        "remixer",
        "mastering",
        "mastered",
        "masterer",
        "engineer",
        "programmer",
        "programming",
        "drumprogrammer",
        "studio personnel",
        "a&r",
        "a& r",
        "aandr",
        "a and r",
        "aand radministrator",
        "artwork",
        "publisher",
        "legal",
        "manager",
        "marketing",
        "contractor",
        "orchestracontractor",
        "translator",
        "musician",
        "instrumentation",
        "instruments",
        "background vocal",
        "backing vocal",
        "additionalvocalist",
        "bassvocalist",
        "rapvocalist",
        "chorus",
        "conductor",
        "stringsconductor",
        "director",
        "coordinator",
        "technician",
        "editor",
        "beats",
        "dj",
        "host",
        "narrator",
        "vocals",
        "vocalist",
        "drums",
        "bass",
        "guitar",
        "keyboards",
        "piano",
        "organ",
        "percussion",
        "strings",
        "horn",
        "trumpet",
        "saxophone",
        "violin",
        "cello",
        "flute",
        "harmonica",
        "harp",
        "synthesizer",
        "cinematography",
        "color grading",
        "styling",
        "vfx",
    ];
    KEYWORDS.iter().any(|kw| label.contains(kw))
}

pub(super) fn split_credit_values(raw: &str, out: &mut Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    push_unique_credit(out, trimmed.to_string());
    for part in CREDIT_VALUE_SPLIT_RE.split(trimmed) {
        let part = part.trim();
        if !part.is_empty() {
            push_unique_credit(out, part.to_string());
        }
    }
}

pub(super) fn description_role_names(info: &YtDlpFullEntry) -> Vec<String> {
    let Some(description) = info.description.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in description.lines() {
        let Some((raw_label, raw_value)) = line.trim().split_once(':') else {
            continue;
        };
        let label = normalize_role_label(raw_label);
        if is_non_performer_role_label(&label) {
            split_credit_values(raw_value, &mut out);
        }
    }
    out
}

pub(super) fn description_performer_names(info: &YtDlpFullEntry) -> Vec<String> {
    let Some(description) = info.description.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in description.lines() {
        let Some((raw_label, raw_value)) = line.trim().split_once(':') else {
            continue;
        };
        let label = normalize_role_label(raw_label);
        let value = raw_value.trim();
        if value.is_empty() {
            continue;
        }
        if is_explicit_performer_label(&label) {
            for part in CREDIT_VALUE_SPLIT_RE.split(value) {
                let part = part.trim();
                if !part.is_empty() && !is_placeholder_credit(part) {
                    push_unique_credit(&mut out, part.to_string());
                }
            }
        } else if label == "associated performer" {
            // Only extract featured-style lines ("X feat. Y & Z"); plain
            // Associated Performer entries are often session musicians.
            if let Some(caps) = FEAT_RE.captures(value) {
                let full_match = caps.get(0).map(|m| m.start()).unwrap_or(value.len());
                let lead = value[..full_match].trim();
                if !lead.is_empty() && !is_placeholder_credit(lead) {
                    push_unique_credit(&mut out, lead.to_string());
                }
                for feat in featured_from_title(value) {
                    if !is_placeholder_credit(&feat) {
                        push_unique_credit(&mut out, feat);
                    }
                }
            }
        }
    }
    out
}

pub(super) fn initials_match_credit(short: &str, full: &str) -> bool {
    if !LEGAL_CREDIT_RE.is_match(short) {
        return false;
    }
    let short = short.trim();
    let initial = short.chars().next().unwrap_or(' ').to_ascii_lowercase();
    let surname = short
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let full = full.trim().to_ascii_lowercase();
    surname.len() > 1 && full.starts_with(initial) && full.ends_with(&surname)
}

pub(super) fn strip_label_suffix(role: &str) -> &str {
    const SUFFIXES: &[&str] = &[
        " records",
        " recordings",
        " music",
        " muzik",
        " productions",
        " production",
        " entertainment",
        " publishing",
        " group",
        " ltd",
        " llc",
        " inc",
    ];
    let mut cur = role.trim();
    loop {
        let lower = cur.to_ascii_lowercase();
        let Some(suffix) = SUFFIXES.iter().find(|s| lower.ends_with(*s)) else {
            return cur;
        };
        let next = cur[..cur.len() - suffix.len()].trim();
        if next.is_empty() {
            return cur;
        }
        cur = next;
    }
}

pub(crate) fn role_lead_matches(name: &str) -> bool {
    ROLE_LEAD_RE.is_match(name)
}

pub(crate) fn production_role_names(info: &YtDlpFullEntry) -> Vec<String> {
    const PROD_KEYWORDS: &[&str] = &[
        "producer",
        "production",
        "additionalproducer",
        "arranger",
        "arranged",
        "hornarranger",
        "stringarranger",
        "recordingarranger",
        "mixer",
        "mixed",
        "mixing",
        "re-mixer",
        "remixer",
        "mastering",
        "mastered",
        "masterer",
        "engineer",
        "programmer",
        "programming",
        "drumprogrammer",
        "studio personnel",
        "a&r",
        "a& r",
        "aandr",
        "a and r",
        "aand radministrator",
        "artwork",
        "publisher",
        "legal",
        "manager",
        "marketing",
        "contractor",
        "orchestracontractor",
        "director",
        "coordinator",
        "technician",
        "editor",
        "beats",
    ];
    let Some(description) = info.description.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in description.lines() {
        let Some((raw_label, raw_value)) = line.trim().split_once(':') else {
            continue;
        };
        let label = normalize_role_label(raw_label);
        if !is_explicit_performer_label(&label)
            && label != "associated performer"
            && label != "released on"
            && PROD_KEYWORDS.iter().any(|kw| label.contains(kw))
        {
            split_credit_values(raw_value, &mut out);
        }
    }
    out
}

pub(crate) fn is_non_performer_credit(
    name: &str,
    role_names: &[String],
    primary_candidates: &[String],
) -> bool {
    let name = name.trim();
    if is_placeholder_credit(name) {
        return true;
    }
    if ROLE_LEAD_RE.is_match(name) || ROLE_TAIL_RE.is_match(name) {
        return true;
    }
    if LEGAL_CREDIT_RE.is_match(name) {
        return true;
    }
    if is_inverted_or_alias_credit(name, primary_candidates) {
        return true;
    }
    role_names.iter().any(|role| {
        role.eq_ignore_ascii_case(name)
            || strip_label_suffix(role).eq_ignore_ascii_case(name)
            || initials_match_credit(name, role)
    })
}

// YTM's `artists` list often mixes writers, producers, engineers, and legal
// aliases alongside performers (for example "Buju Banton, Anthony St Aubyn
// Kelly, Mark Myrie" or "Don Carlos, CARLOS, DON, Arr: PALMER, ROBERT"). Keep
// only primary + featured artists: explicit performer hints, YTM-credited
// performers that aren't contradicted by production roles in the description,
// Topic-channel artist names, channel names matching a credited artist,
// `Main Artist` / `Featured Artist` description credits, featured names in the
// title, and the track's primary non-role credit.
pub(crate) fn performer_credits(info: &YtDlpFullEntry, hints: &[String], title: &str) -> String {
    performer_credits_with_ytm(info, hints, &[], title)
}

pub(crate) fn performer_credits_with_ytm(
    info: &YtDlpFullEntry,
    hints: &[String],
    ytm_credits: &[String],
    title: &str,
) -> String {
    let raw: Vec<&str> = info
        .artists
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let raw = if raw.is_empty() {
        info.artist
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        raw
    };

    let role_names = description_role_names(info);
    let prod_roles = production_role_names(info);
    let mut allowed: Vec<String> = Vec::new();
    for hint in hints {
        if !is_placeholder_credit(hint) {
            push_unique_credit(&mut allowed, hint.clone());
        }
    }
    let explicit_performers = description_performer_names(info);
    let has_explicit_performers = !explicit_performers.is_empty();
    for name in explicit_performers {
        push_unique_credit(&mut allowed, name);
    }
    for credit in ytm_credits {
        let credit = credit.trim();
        if credit.is_empty() || is_placeholder_credit(credit) {
            continue;
        }
        if allowed.iter().any(|p| p.eq_ignore_ascii_case(credit))
            || !is_non_performer_credit(credit, &prod_roles, &allowed)
        {
            push_unique_credit(&mut allowed, credit.to_string());
        }
    }
    for raw_channel in [info.channel.as_deref(), info.uploader.as_deref()]
        .into_iter()
        .flatten()
    {
        let Some(name) = artist_from_uploader(raw_channel) else {
            continue;
        };
        if is_placeholder_credit(&name) {
            continue;
        }
        // Only trust a channel/uploader unconditionally when it is a `- Topic`
        // artist channel or when `raw` has no artist credits at all; otherwise
        // non-Topic channel handles/aliases (like "VybzKartelRadio" or
        // "Donald Glover") are only protected if they already appear in `raw`.
        if is_topic_channel(raw_channel.trim())
            || raw.is_empty()
            || raw.iter().any(|r| r.eq_ignore_ascii_case(&name))
        {
            push_unique_credit(&mut allowed, name);
        }
    }
    for title_source in [Some(title), info.track.as_deref(), info.title.as_deref()]
        .into_iter()
        .flatten()
    {
        for name in featured_from_title(title_source) {
            if !is_placeholder_credit(&name) {
                push_unique_credit(&mut allowed, name);
            }
        }
    }

    if !has_explicit_performers {
        if let Some(primary) = raw.iter().copied().find(|name| {
            allowed.iter().any(|p| p.eq_ignore_ascii_case(name))
                || !is_non_performer_credit(name, &role_names, &allowed)
        }) {
            push_unique_credit(&mut allowed, primary.to_string());
        }
    }

    let mut kept: Vec<String> = Vec::new();
    for name in raw {
        if allowed.iter().any(|p| p.eq_ignore_ascii_case(name)) {
            push_unique_credit(&mut kept, name.to_string());
        }
    }
    for name in allowed {
        push_unique_credit(&mut kept, name);
    }
    kept.join(", ")
}
