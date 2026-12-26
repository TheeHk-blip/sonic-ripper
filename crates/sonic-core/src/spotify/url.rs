use super::*;

pub(super) fn is_short_spotify_url(input: &str) -> bool {
    reqwest::Url::parse(input.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| h == "spotify.link" || h == "spoti.fi")
}

pub fn looks_like_spotify_link(input: &str) -> bool {
    URI_RE.is_match(input) || URL_RE.is_match(input) || is_short_spotify_url(input)
}

pub(crate) fn decode_html(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        let matched = [
            ("&amp;", "&"),
            ("&quot;", "\""),
            ("&#x27;", "'"),
            ("&#39;", "'"),
            ("&#x2F;", "/"),
            ("&apos;", "'"),
            ("&lt;", "<"),
            ("&gt;", ">"),
        ]
        .iter()
        .find(|(pat, _)| after.starts_with(pat));
        if let Some((pat, rep)) = matched {
            out.push_str(rep);
            rest = &after[pat.len()..];
        } else {
            out.push('&');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}
