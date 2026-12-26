use super::*;

pub fn normalize_catalog_argv(argv: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut i = 0;
    let mut passthrough = false;
    while i < argv.len() {
        let arg = &argv[i];
        if passthrough || arg == "--" {
            if arg == "--" {
                passthrough = true;
            }
            out.push(arg.clone());
            i += 1;
            continue;
        }
        let matched = ["--artists", "--albums", "--singles", "--songs"]
            .into_iter()
            .find_map(|flag| {
                arg.strip_prefix(flag)
                    .filter(|rest| rest.starts_with('['))
                    .map(|rest| (flag, rest))
            });

        let Some((flag, rest)) = matched else {
            out.push(arg.clone());
            i += 1;
            continue;
        };

        let mut value = rest.to_string();
        let mut depth = bracket_depth(&value);
        while depth > 0 {
            i += 1;
            if i >= argv.len() {
                return Err(format!("{flag}: missing closing ']'"));
            }
            value.push(' ');
            value.push_str(&argv[i]);
            depth = bracket_depth(&value);
        }
        out.push(flag.to_string());
        out.push(value);
        i += 1;
    }
    Ok(out)
}

pub(super) fn bracket_depth(s: &str) -> isize {
    let mut depth: isize = 0;
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in s.chars() {
        if escape {
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
    }
    depth
}

pub(super) fn strip_matching_quotes(s: &str) -> &str {
    let trimmed = s.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'\'' && last == b'\'') || (first == b'"' && last == b'"') {
            return trimmed[1..trimmed.len() - 1].trim();
        }
    }
    trimmed
}

pub(super) fn split_top_level(s: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut buf = String::new();
    let mut depth: usize = 0;
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in s.chars() {
        if escape {
            buf.push(ch);
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            buf.push(ch);
            if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                buf.push(ch);
            }
            '[' => {
                depth += 1;
                buf.push(ch);
            }
            ']' => {
                depth = depth.saturating_sub(1);
                buf.push(ch);
            }
            c if c == sep && depth == 0 => {
                parts.push(std::mem::take(&mut buf));
            }
            _ => buf.push(ch),
        }
    }
    parts.push(buf);
    parts
}

pub fn parse_loose_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(serde_json::Value::Array(arr)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
        {
            return arr
                .into_iter()
                .filter_map(|v| match v {
                    serde_json::Value::String(s) => {
                        let s = s.trim().to_string();
                        (!s.is_empty()).then_some(s)
                    }
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    serde_json::Value::Null => None,
                    other => Some(other.to_string()),
                })
                .collect();
        }
    }
    let inner = if trimmed.starts_with('[') && trimmed.ends_with(']') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    split_top_level(inner, ',')
        .into_iter()
        .map(|p| strip_matching_quotes(&p).to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn parse_artist_list(args: &CatalogArgs) -> AppResult<Vec<String>> {
    let mut out = Vec::new();
    if let Some(a) = args.artist.as_deref() {
        let trimmed = a.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
    for raw in &args.artists {
        for item in parse_loose_list(raw) {
            if !item.is_empty() {
                out.push(item);
            }
        }
    }
    if out.is_empty() {
        return Err(AppError::Other(
            "Provide an artist name or --artists['a', 'b']".to_string(),
        ));
    }
    Ok(out)
}

pub(super) fn parse_raw_matrix(
    flag: &str,
    values: &[String],
    artist_count: usize,
) -> AppResult<Vec<Option<Vec<String>>>> {
    if values.is_empty() {
        return Ok(vec![None; artist_count]);
    }
    let mut parsed: Vec<Option<Vec<String>>> = Vec::new();
    let mut saw_nested = false;

    for raw in values {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            if inner.is_empty() {
                parsed.push(None);
                continue;
            }
            let top = split_top_level(inner, ',');
            let is_nested = top.iter().any(|p| {
                let pt = p.trim();
                pt.starts_with('[') && pt.ends_with(']')
            });
            if is_nested {
                saw_nested = true;
                for part in top {
                    let pt = part.trim();
                    if pt.is_empty() || pt.eq_ignore_ascii_case("null") {
                        parsed.push(None);
                    } else {
                        let items = parse_loose_list(pt);
                        parsed.push(if items.is_empty() { None } else { Some(items) });
                    }
                }
            } else {
                let items = parse_loose_list(trimmed);
                parsed.push(if items.is_empty() { None } else { Some(items) });
            }
        } else {
            let items = parse_loose_list(trimmed);
            parsed.push(if items.is_empty() { None } else { Some(items) });
        }
    }

    if artist_count == 1 {
        if parsed.len() == 1 {
            return Ok(parsed);
        }
        let combined: Vec<String> = parsed.into_iter().flatten().flatten().collect();
        return Ok(vec![if combined.is_empty() {
            None
        } else {
            Some(combined)
        }]);
    }

    if parsed.len() == artist_count {
        return Ok(parsed);
    }
    if !saw_nested && parsed.len() == 1 {
        return Ok(vec![parsed[0].clone(); artist_count]);
    }
    Err(AppError::Other(format!(
        "{flag} has {} selection(s) for {} artist(s); use {flag}[[...],[...]] to match --artists",
        parsed.len(),
        artist_count
    )))
}

pub(super) fn normalize_single_album_spec(items: Vec<String>) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    if items.len() == 1 {
        let low = items[0].trim().to_ascii_lowercase();
        if low.is_empty() || low == "null" {
            return None;
        }
        if low == "all" || low == "*" {
            return Some("all".to_string());
        }
    }
    Some(items.join(","))
}

pub fn parse_album_matrix(
    values: &[String],
    artist_count: usize,
) -> AppResult<Vec<Option<String>>> {
    Ok(parse_raw_matrix("--albums", values, artist_count)?
        .into_iter()
        .map(|entry| entry.and_then(normalize_single_album_spec))
        .collect())
}

pub fn parse_song_matrix(values: &[String], artist_count: usize) -> AppResult<Vec<Vec<String>>> {
    Ok(parse_raw_matrix("--songs", values, artist_count)?
        .into_iter()
        .map(|entry| entry.unwrap_or_default())
        .collect())
}
