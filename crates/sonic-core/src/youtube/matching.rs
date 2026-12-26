use super::*;

pub(super) fn fold_letterlike_unicode(c: char) -> char {
    let cp = c as u32;

    // Fullwidth Latin letters/digits (Ａ-Ｚ, ａ-ｚ, ０-９) — fixed offset.
    if (0xFF21..=0xFF3A).contains(&cp) {
        return char::from_u32(cp - 0xFF21 + 'A' as u32).unwrap_or(c);
    }
    if (0xFF41..=0xFF5A).contains(&cp) {
        return char::from_u32(cp - 0xFF41 + 'a' as u32).unwrap_or(c);
    }
    if (0xFF10..=0xFF19).contains(&cp) {
        return char::from_u32(cp - 0xFF10 + '0' as u32).unwrap_or(c);
    }

    // The Mathematical Alphanumeric Symbols block has a few historical
    // "holes" — letters that reuse pre-existing Letterlike Symbols
    // codepoints (e.g. ℎ for italic h, ℂ/ℍ/ℕ/ℙ/ℚ/ℝ/ℤ for double-struck)
    // instead of following the block's regular grid below.
    let hole = match c {
        'ℎ' => Some('h'),
        'ℬ' => Some('B'),
        'ℰ' => Some('E'),
        'ℱ' => Some('F'),
        'ℋ' => Some('H'),
        'ℐ' => Some('I'),
        'ℒ' => Some('L'),
        'ℳ' => Some('M'),
        'ℛ' => Some('R'),
        'ℯ' => Some('e'),
        'ℊ' => Some('g'),
        'ℴ' => Some('o'),
        'ℭ' => Some('C'),
        'ℌ' => Some('H'),
        'ℑ' => Some('I'),
        'ℜ' => Some('R'),
        'ℨ' => Some('Z'),
        'ℂ' => Some('C'),
        'ℍ' => Some('H'),
        'ℕ' => Some('N'),
        'ℙ' => Some('P'),
        'ℚ' => Some('Q'),
        'ℝ' => Some('R'),
        'ℤ' => Some('Z'),
        _ => None,
    };
    if let Some(h) = hole {
        return h;
    }

    // Cyrillic/Greek letters that render pixel-for-pixel identical (or
    // near enough) to a Latin letter in essentially every font
    let homoglyph = match c {
        // Cyrillic lowercase
        'а' => Some('a'),
        'в' => Some('b'),
        'е' => Some('e'),
        'к' => Some('k'),
        'м' => Some('m'),
        'н' => Some('h'),
        'о' => Some('o'),
        'р' => Some('p'),
        'с' => Some('c'),
        'т' => Some('t'),
        'у' => Some('y'),
        'х' => Some('x'),
        'ѕ' => Some('s'),
        'і' => Some('i'),
        'ј' => Some('j'),
        // Cyrillic uppercase
        'А' => Some('A'),
        'В' => Some('B'),
        'Е' => Some('E'),
        'К' => Some('K'),
        'М' => Some('M'),
        'Н' => Some('H'),
        'О' => Some('O'),
        'Р' => Some('P'),
        'С' => Some('C'),
        'Т' => Some('T'),
        'У' => Some('Y'),
        'Х' => Some('X'),
        // Greek
        'ο' => Some('o'),
        'ρ' => Some('p'),
        'υ' => Some('y'),
        'Α' => Some('A'),
        'Β' => Some('B'),
        'Ε' => Some('E'),
        'Ζ' => Some('Z'),
        'Η' => Some('H'),
        'Ι' => Some('I'),
        'Κ' => Some('K'),
        'Μ' => Some('M'),
        'Ν' => Some('N'),
        'Ο' => Some('O'),
        'Ρ' => Some('P'),
        'Τ' => Some('T'),
        'Υ' => Some('Y'),
        'Χ' => Some('X'),
        _ => None,
    };
    if let Some(h) = homoglyph {
        return h;
    }

    // Mathematical Alphanumeric Symbols letters (U+1D400-U+1D6A3): 13
    // style groups of 52 codepoints each — 26 uppercase then 26 lowercase —
    // mapping back to ASCII by position within the group.
    if (0x1D400..=0x1D6A3).contains(&cp) {
        let offset = (cp - 0x1D400) % 52;
        return if offset < 26 {
            char::from_u32('A' as u32 + offset).unwrap_or(c)
        } else {
            char::from_u32('a' as u32 + (offset - 26)).unwrap_or(c)
        };
    }
    // Mathematical digits (bold, double-struck, sans-serif, sans-serif
    // bold, monospace): 5 groups of 10.
    if (0x1D7CE..=0x1D7FF).contains(&cp) {
        let offset = (cp - 0x1D7CE) % 10;
        return char::from_u32('0' as u32 + offset).unwrap_or(c);
    }

    c
}

// Lowercases, strips punctuation, and drops common upload-noise tokens
// ("official video", "lyrics", "ft.", "remaster", ...) so title strings
// from very differently-formatted sources can be compared on their
// actual words rather than incidental formatting.
pub(super) fn normalize_for_match(s: &str) -> Vec<String> {
    // NOTE: deliberately does NOT strip "lyric"/"lyrics"/"clean" — those are
    // handled as altered-version *signals* below (see
    // `ALTERED_VERSION_SIGNAL_WORDS`), not as noise. Stripping them here
    // used to make them invisible to that check entirely (the check
    // inspects the same normalized word list this function produces), which
    // silently let lyric-video and censored "Clean" edits sail through
    // title/artist scoring unflagged. "explicit" stays noise: it marks the
    // uncensored original, i.e. the version we *want*, not an altered one.
    const NOISE: &[&str] = &[
        "official",
        "video",
        "audio",
        "remaster",
        "remastered",
        "hd",
        "hq",
        "ft",
        "feat",
        "featuring",
        "explicit",
        "visualizer",
        "topic",
        "provided",
        "to",
        "by",
    ];
    s.chars()
        .map(fold_letterlike_unicode)
        .collect::<String>()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .filter(|w| !NOISE.contains(&w.as_str()))
        .collect()
}

// Words that show up in a cover, tribute-act, karaoke backing track,
// instrumental, live-performance, reaction, remix, or otherwise-altered-
// edit video's title/channel name but essentially never in an original
// studio release's — checked as its own reject, independent of the
// title/artist scoring below. That scoring alone doesn't catch these: an
// altered version keeps the original song's title words (so `title_score`
// scores high), can be close enough in length to pass the duration check
// (a live cut, remix, or instrumental is often only a matter of seconds
// off, and very often names the original artist right in its own title or channel
// as attribution enough to satisfy the `artist_hit` check too.
//
// `normalize_for_match` already lowercases/strips punctuation into single tokens, so this
// reuses it rather than re-implementing that on top of a fresh haystack.
pub(super) const ALTERED_VERSION_SIGNAL_WORDS: &[&str] = &[
    "cover",
    "covers",
    "tribute",
    "karaoke",
    "acapella",
    "cappella",
    "originally",
    "reaction",
    "parody",
    "instrumental",
    "instrumentals",
    "live",
    "performance",
    "remix",
    "rmx",
    "mix",
    "mashup",
    "megamix",
    "slowed",
    "sped",
    "reverb",
    "nightcore",
    "chopped",
    "screwed",
    "extended",
    "without",
    "lyric",
    "lyrics",
    "radio",
    "edit",
    "club",
    "cut",
    "clean",
    "beat",
    "beats",
    "mp4",
    "mp3",
    "wav",
    "webm",
    "mkv",
    "mov",
    "avi",
    "dubplate",
    "plate",
    "raw",
    "acoustic",
    "unplugged",
    "freestyle",
    "cypher",
    "demo",
    "leak",
    "leaked",
    "unreleased",
    "snippet",
    "bootleg",
    "fanmade",
    "trailer",
    "preview",
    "diss",
    "reversed",
    "chipmunk",
    "8d",
    "boosted",
    "vip",
    "flip",
    "ai",
    "zilizopendwa",
    "challenge",
    "choir",
    "zumba",
    "fast",
    "loop",
    "vs",
    "versus",
    "b2b",
    "back2back",
    "medley",
    "blend",
];

// True when a candidate's channel name matches YouTube's auto-generated
// "<Artist> - Topic" format used for Content ID-ingested official audio.
// These channels are generated algorithmically from the rights holder's
// own catalog, not uploaded by a random user, so a hit from one of them is
// about as close to a guaranteed original master as a plain-text search
// can get. Used only as a tie-breaking bonus below, never a requirement —
// plenty of legitimately official audio (Vevo, an artist's own channel)
// isn't a Topic channel at all.
// Major record labels that upload official audio/video directly under
// their own branded channel name rather than an artist-Topic or Vevo
// channel — e.g. "Atlantic Records" for Estelle's "Come Over". Checked as
// a substring match, case-insensitive. Missing this let a random-named
// uploader's re-recording ("Estelle-Come Over (feat. Sean Paul)",
// uploader "Abby Dallas" — actually an acoustic cover, not the original,
// despite an exact-matching duration) narrowly outscore the genuine
// Atlantic Records official upload on tie-break alone.
//
// Organized by parent group so a missing label is easy to spot and slot
// in under the right one. Deliberately only full label names, never a
// bare generic word like "records" or a short acronym prone to appearing
// inside an unrelated channel name — a false negative here just means no
// bonus (harmless), but a false positive would hand the tie-break bonus
// to a channel that isn't actually a major label.
pub(super) const MAJOR_LABEL_CHANNEL_MARKERS: &[&str] = &[
    // Universal Music Group
    "universal music",
    "umg",
    "republic records",
    "interscope",
    "geffen",
    "a&m records",
    "def jam",
    "island records",
    "motown records",
    "capitol records",
    "capitol music group",
    "virgin records",
    "emi records",
    "polydor",
    "decca records",
    "verve records",
    "mercury records",
    "casablanca records",
    "deutsche grammophon",
    "universal music latino",
    "universal music latin",
    "fonovisa",
    "disa records",
    "machete music",
    "aftermath entertainment",
    "shady records",
    "top dawg entertainment",
    "quality control music",
    "big machine records",
    "cash money records",
    "young money",
    "ovo sound",
    "astralwerks",
    "ingrooves",
    "big loud records",
    "mercury nashville",
    "mca nashville",
    "verve label group",
    "polydor records",
    "spinnin' records",
    "spinnin records",
    // Sony Music Entertainment
    "sony music",
    "columbia records",
    "rca records",
    "epic records",
    "arista records",
    "sony music latin",
    "sony classical",
    "legacy recordings",
    "the orchard",
    "ultra music",
    "so so def",
    "laface records",
    "jive records",
    "zomba",
    "syco music",
    "rca inspiration",
    "provident label group",
    "sony masterworks",
    "rca records nashville",
    "arista nashville",
    "monument records",
    // Warner Music Group
    "warner records",
    "warner music",
    "atlantic records",
    "elektra records",
    "elektra music group",
    "parlophone",
    "asylum records",
    "reprise records",
    "rhino entertainment",
    "300 entertainment",
    "fueled by ramen",
    "roadrunner records",
    "nonesuch records",
    "east west records",
    "warner chappell",
    "warner records nashville",
    "big beat records",
    "canvasback music",
    "ffrr",
    // Major independents / hip-hop & pop labels
    "roc nation",
    "empire",
    "dreamville",
    "concord records",
    "xl recordings",
    "rough trade records",
    "ninja tune",
    "sub pop",
    "domino recording",
    "mad decent",
    "rostrum records",
    "quality control",
    "epitaph records",
    "fearless records",
    "hopeless records",
    "glassnote records",
    "secretly canadian",
    "matador records",
    "merge records",
    "because music",
    "kobalt music",
    "aware records",
    "maybach music group",
    "grand hustle",
    "1017 records",
    "alamo records",
    "generation now",
    // K-pop / other global majors
    "sm entertainment",
    "yg entertainment",
    "jyp entertainment",
    "hybe labels",
    "big hit music",
    "jype",
    "starship entertainment",
    "pledis entertainment",
    "cube entertainment",
    "avex trax",
    //Reggae / dancehall labels
    "vp records",
    "greensleeves records",
    "mixpak records",
    "chimney records",
    "head concussion records",
    "necessary mayhem",
    "penthouse records",
    "jammys records",
    "shocking vibes",
    "kingston stone entertainment",
    "notnice records",
];

// True when `uploader` is a genuine Vevo channel for one of the credited
// artists — i.e. exactly `<ArtistName>VEVO`, matching Vevo's real
// channel-naming convention, with nothing else before the suffix.
// Deliberately stricter than a bare "vevo" substring check: that also
// matched fan channels like "RihannaForVEVO" or "AlexAraujoVEVO" — neither
// an actual Vevo channel, just a name with the word tacked on to look
// official. Both would've collected the same trust bonus as the real
// "RihannaVEVO" under a substring check.
pub(super) fn is_vevo_channel(uploader: &str, artist: &str) -> bool {
    let u = uploader.trim().to_lowercase();
    let Some(prefix) = u.strip_suffix("vevo") else {
        return false;
    };
    let prefix: String = prefix.chars().filter(|c| c.is_alphanumeric()).collect();
    if prefix.is_empty() {
        return false;
    }
    split_credited_artists(artist).any(|single_artist| {
        let artist_compact: String = single_artist
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();
        !artist_compact.is_empty() && artist_compact == prefix
    })
}

// Splits a track's credited-artist string into individual artist names.
// Handles both comma-separated lists ("Popcaan, Drake") and the natural-
// language "X and Y" join some sources use for exactly two artists
// instead of a comma. Splitting only on comma
// left "and" as a literal, un-splittable part of the single "artist"
// string, and every downstream check here requires *all* of that
// string's words to appear in the candidate — including the word "and"
// itself, which of course never appears in a real video's title or
// uploader name. That silently rejected an otherwise perfect match
// (identical title, matching duration, real uploader) purely because the
// credited-artist string happened to use "and" instead of a comma.
pub(super) fn split_credited_artists(artist: &str) -> impl Iterator<Item = &str> {
    artist
        .split(',')
        .flat_map(|part| part.split(" and "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// Flat set of every credited artist's normalized words, pooled across all
// artists on the track (unlike `artist_hit`'s per-artist check, this
// doesn't need to know which *whole* artist a word belongs to — it's only
// used to decide whether a candidate word is "accounted for" at all, e.g.
// treating "dave" as expected for artist string "Central Cee, Dave").
pub(super) fn credited_artist_words(artist: &str) -> HashSet<String> {
    split_credited_artists(artist)
        .flat_map(normalize_for_match)
        .collect()
}

// How many extra floor words trigger the compilation/mashup reject in
// `has_unrelated_padding`, and how much that floor scales with a longer
// expected title — see that function's doc comment for the reasoning and
// the worked examples that picked these numbers.
pub(super) const UNACCOUNTED_WORDS_FLOOR: usize = 4;
pub(super) const UNACCOUNTED_WORDS_MULTIPLIER: usize = 2;

// True when a candidate's title carries a large amount of content that
// belongs to neither the expected title nor any credited artist — the
// signature of a second, unrelated song bolted onto this one, e.g. a
// mashup/combo upload titled "Gangbiz X Aim For The Moon (ft. Pop Smoke)"
// for an expected title of just "Gangbiz" by "Central Cee" (unaccounted:
// "x", "aim", "for", "the", "moon", "pop", "smoke" — 7 words hanging off a
// single-word expected title).
//
// `conciseness_penalty` in `match_score` already nudges scoring away from
// padded titles as a tie-breaker, but it's deliberately tiny (capped at
// 0.05) so it can never outweigh a short title's perfect `title_score`,
// exactly the gap that let the Gangbiz mashup through as the only
// candidate that survived scoring at all. This is a hard reject instead,
// for the case where the padding is too large to be explained by normal
// channel branding.
//
// Deliberately does NOT fire on a bare joiner word alone a real
// "Central Cee x Dave - Sprinter" collab single only adds one unaccounted
// word ("x", since "dave" is credited) and stays well under the floor.
// The floor and multiplier were picked against this file's own real
// candidate pool: legitimate branding tags (e.g. an album name folded
// into the title, "Wild West" alongside a 2-3 word expected title) sit at
// 1-3 unaccounted words and must keep passing; an unrelated second title
// or a wholly different video (an interview, a "type beat" upload) runs
// well past double digits and must not.
pub(super) fn has_unrelated_padding(
    candidate_words: &[String],
    expected_words: &[String],
    artist_words: &HashSet<String>,
) -> bool {
    let unaccounted = candidate_words
        .iter()
        .filter(|w| !expected_words.contains(w) && !artist_words.contains(w.as_str()))
        .count();
    unaccounted >= UNACCOUNTED_WORDS_FLOOR
        && unaccounted > expected_words.len() * UNACCOUNTED_WORDS_MULTIPLIER
}

pub(super) fn is_topic_channel(uploader: &str) -> bool {
    uploader.trim().to_lowercase().ends_with("- topic")
}

// True when the channel looks like an official Topic / major-label
// upload — everything except the Vevo case, which needs the artist name
// to verify (see `is_vevo_channel`) and so is checked separately at the
// call site. Used as a smaller tie-breaking bonus alongside Topic/Vevo.
pub(super) fn is_official_channel(uploader: &str) -> bool {
    let u = uploader.trim().to_lowercase();
    u.ends_with("- topic")
        || MAJOR_LABEL_CHANNEL_MARKERS
            .iter()
            .any(|marker| u.contains(marker))
}

pub(super) const SEQUEL_MARKER_WORDS: &[&str] = &[
    "part", "pt", "vol", "volume", "disc", "cd", "ii", "iii", "iv", "reprise", "reloaded",
];

pub(super) fn has_sequel_marker(candidate_words: &[String], expected_words: &[String]) -> bool {
    candidate_words.iter().any(|w| {
        (SEQUEL_MARKER_WORDS.contains(&w.as_str()) || matches!(w.as_str(), "2" | "3" | "4"))
            && !expected_words.contains(w)
    })
}

pub(super) const PLACEHOLDER_TOPIC_NAMES: &[&str] =
    &["release", "various artists", "unknown artist"];

pub(super) fn is_placeholder_topic_channel(uploader: &str) -> bool {
    is_topic_channel(uploader)
        && PLACEHOLDER_TOPIC_NAMES.contains(&normalize_for_match(uploader).join(" ").as_str())
}

// A channel whose name need not contain the artist's name yet routinely
// hosts the artist's genuine uploads: placeholder Topic channels, label
// channels, and "<Artist-ish> TV" channels (e.g. "StarBoy TV" for Wizkid).
// Such a candidate may pass WITHOUT artist evidence, but only as a weak match
// (see `TitleVerdict::Weak`): it needs an exact title, ranks below any
// candidate that does credit the artist, and a plain-YouTube pick that credits
// the artist beats a weak Music-tier pick.
pub(super) fn is_neutral_channel(uploader: &str) -> bool {
    if is_topic_channel(uploader) {
        return is_placeholder_topic_channel(uploader);
    }
    is_official_channel(uploader)
        || normalize_for_match(uploader)
            .last()
            .is_some_and(|w| w.as_str() == "tv")
}

// True when the words of a channel name cover ALL words of at least one
// credited artist. Whole-name matching (not "any word") for the same reason
// as `artist_hit` in `match_score`: a lone shared fragment like "lil" must
// never stand in for a full artist name.
pub(super) fn words_cover_credited_artist(words: &[String], artist: &str) -> bool {
    split_credited_artists(artist).any(|single_artist| {
        let artist_words = normalize_for_match(single_artist);
        !artist_words.is_empty() && artist_words.iter().all(|w| words.contains(w))
    })
}

// True when a "<Name> - Topic" channel is the Topic channel of a CREDITED
// artist. Topic channels are named after the primary artist of the release
// they host, so a Topic channel for anyone else is that someone else's
// release — a remix, re-edit or cover that name-drops the original artist
// in its title. Without this check any Topic channel earned the full bonus
pub(super) fn topic_channel_credits_artist(uploader: &str, artist: &str) -> bool {
    let mut words = normalize_for_match(uploader);
    if words.last().is_some_and(|w| w.as_str() == "topic") {
        words.pop();
    }
    words_cover_credited_artist(&words, artist)
}

// True when `uploader` is a channel we'd vouch for on its own: a Topic
// channel of a credited artist, the artist's Vevo, a major label, or a
// channel named after a credited artist. A fan/lyric/aggregator channel
// (even with a matching duration) is not trusted.
pub(super) fn is_trusted_uploader(uploader: &str, artist: &str) -> bool {
    if uploader.trim().is_empty() {
        return false;
    }
    if is_topic_channel(uploader) {
        return topic_channel_credits_artist(uploader, artist);
    }
    is_vevo_channel(uploader, artist)
        || is_official_channel(uploader)
        || words_cover_credited_artist(&normalize_for_match(uploader), artist)
}

// Real-world duration can drift a bit between platforms so both the initial flat-data
// filter in `match_score` and the authoritative real-duration recheck in
// `best_scored_match` allow this much slack before a duration mismatch is
// treated as a sign of a genuinely different track.
pub(super) const DURATION_TOLERANCE_SECS: u32 = 30;

// How well a YouTube Music candidate actually matches the track we
// searched for. Word overlap on the title (candidate must contain most
// of the *expected* title's words — not just any words in common, since
// two songs by the same artist often share a stray word) combined with
// duration closeness when both durations are known. Higher is better;
// `None` means "don't trust this candidate at all".
// Multiple hashtags baked directly into a video's TITLE (as opposed to its
// description, where they're normal) is close to a perfect tell for reuploads
// Checked on the raw title (not the normalized word list, which strips
// punctuation and would lose the `#` entirely).
pub(super) const HASHTAG_SPAM_THRESHOLD: usize = 2;

pub(super) fn looks_like_hashtag_spam(title: &str) -> bool {
    title
        .split_whitespace()
        .filter(|w| w.starts_with('#'))
        .count()
        >= HASHTAG_SPAM_THRESHOLD
}

pub(super) fn is_regional_indicator(c: char) -> bool {
    let cp = c as u32;
    (0x1F1E6..=0x1F1FF).contains(&cp)
}

pub(super) fn looks_like_flag_emoji_remake(title: &str) -> bool {
    let chars: Vec<char> = title.chars().collect();
    chars
        .windows(2)
        .any(|w| is_regional_indicator(w[0]) && is_regional_indicator(w[1]))
}

// Featured-artist credit markers that show up baked into a track's own
// title text (as opposed to the separate, dedicated `artist` field) —
// "feat.", "ft.", "featuring", "with". Used by `strip_featured_artist_clause`.
pub(super) const FEATURED_ARTIST_MARKERS: &[&str] = &["feat", "ft", "featuring", "with"];

// Strips a "(feat. X)" / "[ft. X]" / "featuring X" clause out of a track's
// title before it's used for title-*word* matching. Necessary because
// Spotify (and similar sources) bake the featured artist's name directly
// into the title string — e.g. "Gata (feat. Young Miko)" — and without
// this, that featured artist's name silently becomes part of "the song's
// own title words" for overlap scoring.
//
// Confirmed: this is exactly what let a completely unrelated solo "Young
// Miko" video (no relation whatsoever to "Gata") pass the title-overlap
// threshold in both `match_score` and `real_title_confirms` — 2 of the 3
// tokenized "expected words" ("gata", "young", "miko") matched purely by
// virtue of the candidate being *some* Young Miko video, without "gata"
// appearing in it anywhere. For a short/single-word title like this one,
// that's the difference between a 1-of-1 (100%) and a 2-of-3 (67%)
// title score — both clear the same 0.6 gate, so the actual song title
// effectively didn't need to appear at all. The featured artist is still
// correctly checked via the separate `artist` field and `artist_hit` /
// `has_unrelated_padding`'s `artist_words` — this only concerns what
// counts as the song's *own* title.
//
// Two forms are handled:
// - Bracketed: "Title (feat. X)" / "Title [ft. X]" — the whole bracketed
//   clause is dropped when it *opens* with one of the markers (checked
//   against all four markers, since "(with X)" as a bracket-opener is an
//   unambiguous collab credit, not a real title using the word "with").
// - Bare, unbracketed: "Title feat. X" — truncated from the marker
//   onward, checked as a whole word so this never fires mid-word. Only
//   "feat"/"ft"/"featuring" trigger this form (not "with"), since "with"
//   is common enough in genuine, non-collab titles ("Stuck with U") that
//   truncating on it outside of an explicit bracket would be too
//   aggressive.
pub(super) fn strip_featured_artist_clause(title: &str) -> String {
    for (open, close) in [('(', ')'), ('[', ']')] {
        let mut search_from = 0;
        while let Some(rel_start) = title[search_from..].find(open) {
            let start = search_from + rel_start;
            let inner_start = start + open.len_utf8();
            let Some(rel_end) = title[inner_start..].find(close) else {
                break;
            };
            let end = inner_start + rel_end;
            let inner = &title[inner_start..end];
            let first_word = inner
                .split(|c: char| !c.is_alphanumeric())
                .find(|w| !w.is_empty())
                .unwrap_or("")
                .to_lowercase();
            if FEATURED_ARTIST_MARKERS.contains(&first_word.as_str()) {
                let mut out = String::with_capacity(title.len());
                out.push_str(&title[..start]);
                out.push_str(&title[end + close.len_utf8()..]);
                return out;
            }
            search_from = end + close.len_utf8();
        }
    }

    let bytes = title.as_bytes();
    for (pos, ch) in title.char_indices() {
        if !matches!(ch, 'f' | 'F') {
            continue;
        }
        let before_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        if !before_ok {
            continue;
        }
        for marker in ["featuring", "feat", "ft"] {
            let after = pos + marker.len();
            if after <= bytes.len()
                && title
                    .get(pos..after)
                    .is_some_and(|slice| slice.eq_ignore_ascii_case(marker))
            {
                let after_ok = after >= bytes.len() || !bytes[after].is_ascii_alphanumeric();
                if after_ok {
                    return title[..pos].to_string();
                }
            }
        }
    }

    title.to_string()
}

// Counts how many of `expected`'s words are satisfied by `candidate`'s
// words, respecting multiplicity: each candidate word instance can only
// satisfy one expected occurrence of that word, rather than a plain
// "is this word present anywhere in candidate" check.
//
// The bug this fixes: `expected_words.iter().filter(|w|
// candidate_words.contains(w)).count()` treats `.contains()` as a
// presence test, so a repeated word in the expected title is "matched"
// once per occurrence even when the candidate only says it once. A track
// genuinely titled "Na Na Na" (normalizes to `["na","na","na"]`) scored a
// full 3-of-3 (100%) `title_score` against *any* candidate containing the
// single word "na" even once — e.g. an unrelated video whose title is
// just "NA" — because each of the three expected "na" tokens was
// independently satisfied by the same one candidate token. That's
// strictly easier to pass than the two-of-three overlap a real but
// non-repeating title would need, for exactly the short/repetitive
// titles ("Na Na Na", "Hey Hey Hey", "Come On Come On") already flagged
// elsewhere in this file as the riskiest case for word-overlap scoring.
// Consuming each candidate word as it's matched closes that gap without
// changing anything for the (overwhelmingly common) non-repeating case.
pub(super) fn multiset_overlap(expected: &[String], candidate: &[String]) -> usize {
    let mut remaining: HashMap<&str, usize> = HashMap::new();
    for w in candidate {
        *remaining.entry(w.as_str()).or_insert(0) += 1;
    }
    let mut overlap = 0;
    for w in expected {
        if let Some(count) = remaining.get_mut(w.as_str()) {
            if *count > 0 {
                *count -= 1;
                overlap += 1;
            }
        }
    }
    overlap
}

pub(super) struct PreparedMatchQuery<'a> {
    artist: &'a str,
    expected_words: Vec<String>,
    credited_artists: Vec<Vec<String>>,
    artist_words: HashSet<String>,
}

pub(super) fn match_score(
    candidate: &YoutubeMatch,
    query: &PreparedMatchQuery<'_>,
    expected_duration: Option<u32>,
) -> Option<f64> {
    let expected_words = &query.expected_words;
    if expected_words.is_empty() {
        return None;
    }
    let candidate_title = candidate.title.as_deref().unwrap_or("");
    let candidate_uploader = candidate.uploader.as_deref().unwrap_or("");
    let candidate_words = normalize_for_match(candidate_title);

    if looks_like_hashtag_spam(candidate_title) {
        return None;
    }
    if looks_like_flag_emoji_remake(candidate_title) {
        return None;
    }

    let candidate_uploader_words = normalize_for_match(candidate_uploader);
    let is_altered_version_signal = candidate_words
        .iter()
        .chain(candidate_uploader_words.iter())
        .any(|w| ALTERED_VERSION_SIGNAL_WORDS.contains(&w.as_str()) && !expected_words.contains(w));
    if is_altered_version_signal || has_sequel_marker(&candidate_words, expected_words) {
        return None;
    }

    let overlap = multiset_overlap(expected_words, &candidate_words);
    let title_score = overlap as f64 / expected_words.len() as f64;

    // Require most of the expected title's words to actually show up —
    // this is what stops a different, more-popular song by the same
    // artist from being accepted just because the artist name matches.
    if title_score < 0.6 {
        return None;
    }

    // Require the *whole* name of at least one credited artist to appear —
    // not just a single word matched anywhere across the combined artist
    // string. The old check (`any single word` from the whole pool of
    // artist words) let a short, common name fragment stand in for an
    // entire artist: "Lil Baby" normalizes to ["lil", "baby"], and "any"
    // matching meant a completely unrelated "Lil Yachty" upload passed
    // this check purely on sharing the word "lil" — nothing else about the
    // two artists has anything in common. `artist` can credit several
    // artists comma-separated (e.g. "Mustard, Roddy Ricch"), so split on
    // that first and require ALL of at least one individual artist's words
    // to be present — a candidate crediting only one of several featured
    // artists still passes, but a lone generic word fragment can no longer
    // substitute for a full name.
    //
    // Checked against tokenized words (`candidate_words` /
    // `candidate_uploader_words`, both already computed above), not a raw
    // substring search on the lowercased title+uploader string. A prior
    // version used `haystack.contains(w.as_str())` on the raw string — an
    // unanchored substring check, not word-boundary matching — which let a
    // short artist-name fragment match against random letters inside an
    // unrelated word. (This is exactly how an "Intro" by "Digga" was
    // resolved to "01 Rah Digga Intro": "digga" is a genuine standalone
    // word in "Rah Digga" too, so tokenizing alone wouldn't have caught
    // that specific collision — but the same raw-substring bug meant an
    // artist credited as e.g. "Digga D" would have matched as soon as any
    // letter 'd' appeared anywhere in the haystack, which is close to
    // guaranteed, silently defeating this whole check for any artist name
    // containing a short word — a middle initial, "Jr", "Lil", "MC", and
    // so on.) The `channel_bonus` tie-break a few lines below already did
    // this the right way, against `candidate_uploader_words`; this just
    // brings the primary accept/reject gate up to the same standard.
    let artist_hit = query.credited_artists.iter().any(|words| {
        words
            .iter()
            .all(|w| candidate_words.contains(w) || candidate_uploader_words.contains(w))
    });
    // Only treat a miss here as a real signal when there was uploader data
    // to check it against. YouTube Music's `--flat-playlist` search results
    // never populate `uploader` at all (see `best_scored_match`'s doc
    // comment) — so on that tier this check silently degrades from "the
    // artist appears in the title OR the channel name" to just "... in the
    // title", even though a genuine official Topic-channel upload is
    // routinely titled with nothing but the bare song name ("DC10", not
    // "Central Cee - DC10") precisely because the artist lives in the
    // channel name instead. Hard-rejecting those here meant the exact
    // clean official audio this tier exists to surface got screened out
    // before it was ever scored, silently forcing every such track down to
    // the noisier plain-YouTube fallback. This doesn't weaken the actual
    // guarantee: a candidate let through here on title_score/altered-
    // version/padding checks alone still has to clear `real_title_confirms`
    // against the REAL, resolved uploader in `best_scored_match` before it
    // can become a final pick — this only stops blocking it from reaching
    // that authoritative check in the first place.
    // No artist evidence is tolerated only for a neutral channel (placeholder
    // Topic, label, "<name> TV") carrying the exact title; it is then a weak
    // match and is scored down below.
    let weak_artist = !artist_hit
        && !candidate_uploader.trim().is_empty()
        && title_score >= 1.0
        && is_neutral_channel(candidate_uploader);
    if !artist_hit && !candidate_uploader.trim().is_empty() && !weak_artist {
        return None;
    }
    // A Topic channel for a different artist is a different artist's release
    // even when the title name-drops ours (see `topic_channel_credits_artist`).
    // Rejected outright rather than just denied the bonus, because the only
    // reason it reached this point is the artist name inside its title.
    // Placeholder channels ("Release - Topic") belong to no artist, so they
    // are exempt.
    if is_topic_channel(candidate_uploader)
        && !is_placeholder_topic_channel(candidate_uploader)
        && !topic_channel_credits_artist(candidate_uploader, query.artist)
    {
        return None;
    }

    // Reject a candidate whose title is mostly content that belongs to
    // neither the expected title nor the credited artist(s) — a second,
    // unrelated song mashed/combined into this upload. See
    // `has_unrelated_padding` for why this is a hard reject rather than
    // folding into `conciseness_penalty` below.
    if has_unrelated_padding(&candidate_words, expected_words, &query.artist_words) {
        return None;
    }

    let duration_score = match (candidate.duration, expected_duration) {
        (Some(c), Some(e)) => {
            let diff = (c as i64 - e as i64).unsigned_abs();
            // Big enough gap is a strong signal it's the wrong track
            // (different edit, remix, or just a different song entirely).
            // See `DURATION_TOLERANCE_SECS` for why the cutoff sits where
            // it does. This is still only ever checked against flat-search
            // data here — YouTube Music's flat results never populate
            // `duration` at all, so this branch simply never fires for
            // that tier; the authoritative recheck against real duration
            // happens later, in `best_scored_match`.
            if diff > DURATION_TOLERANCE_SECS as u64 {
                return None;
            }
            1.0 - (diff as f64 / DURATION_TOLERANCE_SECS as f64)
        }
        // Duration unknown on one side — don't penalize, but don't reward either.
        _ => 0.5,
    };

    // Small tie-breaking nudge toward Topic / Vevo / official-looking
    // channels when available — see `is_topic_channel` / `is_official_channel`.
    // Doesn't reject anything on its own; only matters when deciding between
    // two candidates that both already cleared every check above.
    let channel_bonus = if is_topic_channel(candidate_uploader)
        || is_vevo_channel(candidate_uploader, query.artist)
    {
        0.15
    } else if is_official_channel(candidate_uploader) {
        0.10
    } else if !candidate_uploader.trim().is_empty()
        && query
            .credited_artists
            .iter()
            .any(|words| words.iter().all(|w| candidate_uploader_words.contains(w)))
    {
        // Not a Topic/Vevo channel, but the uploader's own name IS (all of)
        // one of the credited artists — e.g. uploader "Takeoff" for a
        // Takeoff track. A much weaker signal than a Topic channel (any fan
        // channel could name itself after the artist), but still a
        // reasonable nudge over an unrelated lyric/reaction channel when
        // everything else ties. Confirmed useful: "Casper (Lyrics)"
        // (uploader "Cold World") and "Casper" (uploader "Takeoff") scored
        // identically on title/duration alone, with only search-rank order
        // deciding between them.
        0.05
    } else {
        0.0
    };

    // Small penalty for candidate titles padded with words the expected
    // title doesn't have — "Casper" over "Casper (Lyrics)", "Money Trees
    // (feat. Jay Rock)" over "Money Trees ft. Jay Rock - Kendrick Lamar
    // (good kid m.A.A.d city Deluxe)". `title_score` alone can't see this:
    // it only rewards expected words that show up, and is blind to extra
    // words tacked on. Deliberately tiny and capped so it only ever
    // matters as a tie-breaker among candidates that already scored nearly
    // identically on everything else — never enough to override a real
    // title/duration/album difference.
    let extra_words = candidate_words.len().saturating_sub(expected_words.len());
    let conciseness_penalty = (extra_words as f64 * 0.01).min(0.05);

    // No artist evidence (see `weak_artist`): rank below credited candidates.
    let weak_penalty = if weak_artist { 0.10 } else { 0.0 };

    Some(
        title_score * 0.7 + duration_score * 0.3 + channel_bonus
            - conciseness_penalty
            - weak_penalty,
    )
}

// How many of the top-scoring, already-validated candidates get a real,
// non-flat `fetch_full_video_info` lookup — for the real-title recheck,
// the real-duration re-check, and the album check below. Kept small since
// each is a full extra yt-dlp call per candidate, but wide enough that a
// top-ranked candidate rejected by the real-title/duration recheck still
// leaves a few genuine alternatives to fall through to before giving up on
// this tier entirely.
pub(super) const ALBUM_CHECK_TOP_N: usize = 4;

// How two album names relate (names compared as tokens, so punctuation,
// case, "&" vs "and" and bracket styles never matter: "Rave & Roses (Ultra)"
// is "Rave and Roses Ultra").
//
// - `Same`: identical, or one is the other plus only benign catalog suffixes
//   (Deluxe, Version, Edition, Remastered, ...) or bare numbers.
// - `Sibling`: one is the other plus a part/volume/disc marker — a different
//   piece of a multi-part release ("Gangsteritus" vs "Gangsteritus Part 2"),
//   i.e. two releases that can tie on title and duration. Treated as a hard
//   mismatch by the matcher.
// - `Different`: anything else (another album, a compilation, a single, a
//   remix release). Common and often harmless — Spotify and YouTube file the
//   same recording under different releases — so the matcher only ranks such
//   a candidate lower instead of discarding it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AlbumRelation {
    Same,
    Sibling,
    Different,
}

pub(super) fn album_relation(a: &str, b: &str) -> AlbumRelation {
    // Deliberately NOT benign: part/pt/vol/volume/disc/cd (see `Sibling`) and
    // altered-version words (tribute, remix, karaoke, ...).
    const BENIGN_SUFFIX_WORDS: &[&str] = &[
        "deluxe",
        "expanded",
        "remaster",
        "remastered",
        "anniversary",
        "edition",
        "version",
        "explicit",
        "clean",
        "bonus",
        "tracks",
        "track",
    ];

    let tokens = |name: &str| -> Vec<String> {
        normalize_for_match(name)
            .into_iter()
            .filter(|w| w != "and")
            .collect()
    };
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.is_empty() || tb.is_empty() {
        return AlbumRelation::Different;
    }
    if ta == tb {
        return AlbumRelation::Same;
    }

    let (short, long) = if ta.len() <= tb.len() {
        (&ta, &tb)
    } else {
        (&tb, &ta)
    };
    // The shorter name must appear as a contiguous run inside the longer one.
    let Some(start) = long
        .windows(short.len())
        .position(|window| window == short.as_slice())
    else {
        return AlbumRelation::Different;
    };
    let extras: Vec<&String> = long
        .iter()
        .enumerate()
        .filter(|(i, _)| *i < start || *i >= start + short.len())
        .map(|(_, w)| w)
        .collect();

    if extras
        .iter()
        .all(|w| BENIGN_SUFFIX_WORDS.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()))
    {
        AlbumRelation::Same
    } else if extras
        .iter()
        .any(|w| SEQUEL_MARKER_WORDS.contains(&w.as_str()))
    {
        AlbumRelation::Sibling
    } else {
        AlbumRelation::Different
    }
}

// Outcome of `real_title_confirms`. `Weak` = title, padding and altered-version
// checks all passed but nothing ties the upload to the credited artist except
// a neutral channel (see `is_neutral_channel`): it can still be chosen, but
// never over a `Confirmed` candidate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TitleVerdict {
    Reject,
    Confirmed,
    Weak,
}

// Re-validates title/artist against a candidate's REAL, non-flat title and
// uploader — i.e. against what `candidate.video_id` actually resolves to,
// not what the flat search entry claimed it was. Mirrors `match_score`'s
// title/artist/altered-version gates, without the duration/channel-bonus
// scoring, since this runs as a pass/fail check on a candidate that
// already cleared `match_score` on (possibly mismatched) flat data.
//
// `Reject` when the real data actively disagrees with what the flat entry
// claimed (wrong song, a sequel/altered-version signal that wasn't visible
// in the flat title, a different artist's Topic channel) — this is what
// catches a flat-playlist id/metadata mismatch that would otherwise sail
// through on a coincidentally-in-tolerance duration. `Confirmed` when there's
// nothing to check against (real title missing) or the real data agrees;
// `Weak` as described on `TitleVerdict`. The duration/album checks remain the
// other gates either way.
pub(super) fn real_title_confirms(
    real_title: Option<&str>,
    real_uploader: Option<&str>,
    expected_title: &str,
    artist: &str,
) -> TitleVerdict {
    let Some(real_title) = real_title else {
        return TitleVerdict::Confirmed;
    };
    if looks_like_hashtag_spam(real_title) || looks_like_flag_emoji_remake(real_title) {
        return TitleVerdict::Reject;
    }
    let expected_words = normalize_for_match(&strip_featured_artist_clause(expected_title));
    if expected_words.is_empty() {
        return TitleVerdict::Confirmed;
    }
    let real_words = normalize_for_match(real_title);
    let real_uploader = real_uploader.unwrap_or_default();
    let real_uploader_words = normalize_for_match(real_uploader);

    let is_altered_version_signal = real_words
        .iter()
        .chain(real_uploader_words.iter())
        .any(|w| ALTERED_VERSION_SIGNAL_WORDS.contains(&w.as_str()) && !expected_words.contains(w));
    if is_altered_version_signal || has_sequel_marker(&real_words, &expected_words) {
        return TitleVerdict::Reject;
    }

    let overlap = multiset_overlap(&expected_words, &real_words);
    let title_score = overlap as f64 / expected_words.len() as f64;
    if title_score < 0.6 {
        return TitleVerdict::Reject;
    }

    // Same whole-name, tokenized artist gate as `match_score` (see the
    // comment there), run against the real resolved title/uploader.
    let artist_hit = split_credited_artists(artist).any(|single_artist| {
        let words = normalize_for_match(single_artist);
        !words.is_empty()
            && words
                .iter()
                .all(|w| real_words.contains(w) || real_uploader_words.contains(w))
    });
    let verdict = if artist_hit {
        TitleVerdict::Confirmed
    } else if !real_uploader.trim().is_empty()
        && title_score >= 1.0
        && is_neutral_channel(real_uploader)
    {
        TitleVerdict::Weak
    } else {
        return TitleVerdict::Reject;
    };
    // Same foreign-Topic-channel reject as `match_score`, against the real
    // resolved uploader (the flat entry can lack one, e.g. YouTube Music).
    if is_topic_channel(real_uploader)
        && !is_placeholder_topic_channel(real_uploader)
        && !topic_channel_credits_artist(real_uploader, artist)
    {
        return TitleVerdict::Reject;
    }

    // Same mashup/compilation reject as `match_score` (see
    // `has_unrelated_padding`), run here against the real, resolved title —
    // catches a flat entry that looked clean but actually resolves to a
    // padded/combined video, not just the reverse.
    let artist_words = credited_artist_words(artist);
    if has_unrelated_padding(&real_words, &expected_words, &artist_words) {
        TitleVerdict::Reject
    } else {
        verdict
    }
}

// Scores every candidate against the expected title/artist/duration (see
// `match_score`) and returns the best survivor, or `None` if nothing clears
// the bar. Every lookup tier shares this, so each applies identical
// validation instead of trusting raw search order.
//
// The top `ALBUM_CHECK_TOP_N` candidates then get a real (non-flat)
// `fetch_full_video_info` lookup, since flat search data can't support:
//
// - Real title/uploader (`real_title_confirms`): a flat entry can describe a
//   different video than the id actually resolves to.
// - Real duration: `match_score`'s duration cutoff only sees the flat
//   duration, which YouTube Music never populates, so on that tier it never
//   fires. A miss against the real duration drops the candidate.
// - Album, when `expected_album` is known (see `album_relation`): a match
//   short-circuits with `album_confirmed`; a `Sibling` release ("... Part 2")
//   is discarded; any other mismatch only RANKS the candidate lower, because
//   Spotify and YouTube routinely file the same recording under different
//   releases (single vs album, compilation, deluxe). Treating that as fatal
//   threw away correct tracks and pushed them to noisier uploads.
//
// The lookups run concurrently (bounded globally inside
// `fetch_full_video_info`) and are then judged in score order, so a track
// costs about one lookup of wall time instead of up to `ALBUM_CHECK_TOP_N`.
//
// Surviving candidates are ranked by (artist evidence, album agreement,
// score order): a candidate that credits the artist beats a `Weak` one, and
// one whose album is merely unknown beats one with a different album.
//
// If every verified candidate is rejected the result is `None` (the caller
// moves on to the next tier) rather than a guess from flat-rank order.
//
// The result of `best_scored_match`. `album_confirmed` is true only when the
// candidate's real album positively matched `expected_album` — the one
// independent corroboration strong enough to trust a pick on its own. Every
// other path (best verified candidate, flat-rank fallback, nothing to
// check) is only title+duration agreement, which can't tell a different
// recording under a copied title from the original; see
// `find_validated_audio_match`'s cross-check. `weak` marks a pick with no
// artist evidence (`TitleVerdict::Weak`).
pub(super) struct ScoredMatch {
    result: YoutubeMatch,
    album_confirmed: bool,
    weak: bool,
}

pub(super) async fn best_scored_match(
    app: &HostRef,
    candidates: Vec<YoutubeMatch>,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: Option<&str>,
) -> Option<ScoredMatch> {
    let expected_words = normalize_for_match(&strip_featured_artist_clause(title));
    if expected_words.is_empty() {
        return None;
    }
    let query = PreparedMatchQuery {
        artist,
        expected_words,
        credited_artists: split_credited_artists(artist)
            .map(normalize_for_match)
            .filter(|words| !words.is_empty())
            .collect(),
        artist_words: credited_artist_words(artist),
    };
    let mut scored: Vec<(f64, YoutubeMatch)> = candidates
        .into_iter()
        .filter_map(|m| {
            let score = match_score(&m, &query, expected_duration)?;
            Some((score, m))
        })
        .collect();
    scored.sort_by(|(a, _), (b, _)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));

    logger::info(format!(
        "[Match] \"{title}\" by \"{artist}\" — expected duration {:?}s, expected album {:?}",
        expected_duration, expected_album
    ));
    if scored.is_empty() {
        logger::info("[Match]   No candidates cleared title/artist/duration scoring".to_string());
    }
    for (score, m) in &scored {
        logger::info(format!(
            "[Match]   Score {:.3} | title=\"{}\" uploader=\"{}\" duration={:?}s | {}",
            score,
            m.title.as_deref().unwrap_or("?"),
            m.uploader.as_deref().unwrap_or("?"),
            m.duration,
            m.url
        ));
    }

    let expected_album = expected_album.map(str::trim).filter(|a| !a.is_empty());

    if expected_duration.is_none() && expected_album.is_none() {
        return scored.into_iter().next().map(|(_, m)| ScoredMatch {
            result: m,
            album_confirmed: false,
            weak: false,
        });
    }

    // Start every real lookup now; they overlap instead of queueing.
    let lookups: Vec<_> = scored
        .iter()
        .take(ALBUM_CHECK_TOP_N)
        .map(|(_, candidate)| {
            let app = app.clone();
            let id = candidate.video_id.clone();
            let label = candidate.title.clone().unwrap_or_else(|| id.clone());
            tokio::spawn(async move { fetch_full_video_info(&app, &id, &label).await })
        })
        .collect();

    // (weak, untrusted uploader, album differs, score rank) — smaller is better.
    // A trusted uploader (Topic / artist channel) beats an unverified re-upload
    // with no album tag, because official uploads frequently carry a compilation
    // or reissue album name that differs from Spotify's edition while random
    // re-uploads simply leave `album` blank.
    let mut best: Option<((bool, bool, bool, usize), YoutubeMatch)> = None;
    let mut any_lookup_succeeded = false;

    let mut lookups = lookups.into_iter().enumerate();
    while let Some((rank, lookup)) = lookups.next() {
        let (score, candidate) = &scored[rank];
        let flat_title = candidate.title.as_deref().unwrap_or("?");
        let info = lookup.await.ok().flatten();
        any_lookup_succeeded |= info.is_some();
        let real_title = info.as_ref().and_then(|i| i.title.as_deref());
        let real_uploader = info.as_ref().and_then(|i| i.uploader.as_deref());

        // Wrong video regardless of how close its duration happens to be.
        let verdict = real_title_confirms(real_title, real_uploader, title, artist);
        if verdict == TitleVerdict::Reject {
            logger::info(format!(
                "[Match]   Real-title check (score {score:.3}) \"{flat_title}\": resolved video is actually \"{}\" ({}) — rejecting, flat listing didn't match the id",
                real_title.unwrap_or("?"),
                real_uploader.unwrap_or("?"),
            ));
            continue;
        }
        let weak = verdict == TitleVerdict::Weak;

        if let Some(expected) = expected_duration {
            let real_duration = info
                .as_ref()
                .and_then(|i| i.duration)
                .map(|d| d.round() as u32);
            match real_duration {
                Some(real) if real.abs_diff(expected) <= DURATION_TOLERANCE_SECS => {}
                Some(real) => {
                    logger::info(format!(
                        "[Match]   Duration check (score {score:.3}) \"{flat_title}\": real duration {real}s vs expected {expected}s (diff {}s) — rejecting",
                        real.abs_diff(expected)
                    ));
                    continue;
                }
                None => {
                    logger::info(format!(
                        "[Match]   Duration check (score {score:.3}) \"{flat_title}\": real duration unavailable (lookup failed) — cannot confirm, rejecting"
                    ));
                    continue;
                }
            }
        }

        let mut album_differs = false;
        if let Some(expected_album) = expected_album {
            match info.as_ref().and_then(|i| i.album.as_deref()) {
                Some(album) => match album_relation(album, expected_album) {
                    AlbumRelation::Same => {
                        logger::info(format!(
                            "[Match]   Album check (score {score:.3}) \"{flat_title}\": album {album:?} matches {expected_album:?}, selecting this candidate"
                        ));
                        for (_, remaining) in lookups {
                            remaining.abort();
                        }
                        return Some(ScoredMatch {
                            result: candidate.clone(),
                            album_confirmed: true,
                            weak,
                        });
                    }
                    AlbumRelation::Sibling => {
                        logger::info(format!(
                            "[Match]   Album check (score {score:.3}) \"{flat_title}\": album {album:?} is a different part/volume of {expected_album:?} — disqualifying"
                        ));
                        continue;
                    }
                    AlbumRelation::Different => {
                        album_differs = true;
                        logger::info(format!(
                            "[Match]   Album check (score {score:.3}) \"{flat_title}\": album {album:?} != expected {expected_album:?} — ranking lower"
                        ));
                    }
                },
                None => logger::info(format!(
                    "[Match]   Album check (score {score:.3}) \"{flat_title}\": no album info (lookup failed or field empty)"
                )),
            }
        }

        let untrusted = !real_uploader
            .or(candidate.uploader.as_deref())
            .is_some_and(|u| is_trusted_uploader(u, artist));
        let key = (weak, untrusted, album_differs, rank);
        if best.as_ref().is_none_or(|(best_key, _)| key < *best_key) {
            best = Some((key, candidate.clone()));
        }
    }

    if let Some(((weak, _, _, _), m)) = best {
        logger::info(
            "[Match]   No album match among top candidates, falling back to best verified candidate"
                .to_string(),
        );
        return Some(ScoredMatch {
            result: m,
            album_confirmed: false,
            weak,
        });
    }
    if any_lookup_succeeded {
        logger::info(
            "[Match]   Every verified top-N candidate failed real-data checks — rejecting"
                .to_string(),
        );
        return None;
    }
    // No real data for any top-N candidate, so nothing disproved the
    // flat-data rank. Trusting it beats returning nothing outright.
    scored.into_iter().next().map(|(_, m)| ScoredMatch {
        result: m,
        album_confirmed: false,
        weak: false,
    })
}

// Looks up a track via a YouTube Music search (see `run_yt_dlp_music_search`)
// instead of plain YouTube search. Not used during analyze/enrich —
// `search_youtube` above still picks the general-purpose match every
// track gets shown with. This is the first of the two lookups tried by
// `find_validated_audio_match` right before an *audio* download starts
// (see `download.rs::run_audio_pipeline`), because plain YouTube search
// can land on a live version, a reaction video, or a video-only re-upload
// with intro chatter or extra processing baked into the audio — whereas
// YouTube Music's index skews heavily toward the official "Provided to
// YouTube by ..." / Topic-channel upload for a track, generally the
// cleanest audio source available.
//
// Pulls several candidates rather than trusting Music's #1 result
// outright — for an artist with one much more popular song, that song
// can outrank the actual query match. Each candidate is scored against
// the expected title/artist/duration (see `match_score`) and only a
// good match is used. Returns `None` — rather than a possibly-wrong
// guess — when nothing scores well enough, so the caller falls back to
// scoring plain YouTube search results the same way (see
// `find_validated_audio_match`) instead of trusting an unvalidated pick.
//
// Returns a `ScoredMatch`, not just a `YoutubeMatch` — the caller needs
// `album_confirmed` to decide whether this pick is trustworthy on its own
// or needs cross-checking (see `find_validated_audio_match`), and also
// uses the matched video's id to backfill cover art / release year (see
// `fetch_music_metadata`) when Spotify's per-track resolution failed and
// left the track with generic playlist-level data.
//
// Deliberately doesn't try the "official audio"/"official video" query
// bias that the plain-search fallback below does: Topic-channel uploads
// are auto-ingested from Content ID association, not branded "Official
// Video" content, so they essentially never carry that phrase — biasing
// this query toward it would work against the very upload this search is
// meant to find.
// The flat listing call itself is cheap; only the top `ALBUM_CHECK_TOP_N` survivors
// ever pay for a real per-candidate lookup, so a wider pool here is nearly
// free and meaningfully raises the odds of a genuine official upload
// surviving to be scored at all.
pub(super) const MUSIC_SEARCH_CANDIDATES: u32 = 50;

pub(super) async fn find_youtube_music_match(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: Option<&str>,
) -> Option<ScoredMatch> {
    let query = format!("{title} {artist}");
    let candidates = run_yt_dlp_music_search(app, &query, MUSIC_SEARCH_CANDIDATES)
        .await
        .into_iter()
        .filter_map(entry_to_match)
        .collect();
    if let Some(m) = best_scored_match(
        app,
        candidates,
        title,
        artist,
        expected_duration,
        expected_album,
    )
    .await
    {
        return Some(m);
    }

    // Second chance, only paid for when the bare query above didn't already
    // validate: quoting the title makes YouTube Music weight that exact
    // phrase much more heavily, which can surface the actual official/Topic
    // upload in cases where an artist's more popular, unrelated song (or a
    // remix/deluxe re-issue) crowded it out of the first MUSIC_SEARCH_CANDIDATES
    // results under the bare query. This keeps the pool YT-Music-sourced
    // rather than dropping straight to the noisier plain-YouTube tier.
    let quoted_query = format!("\"{title}\" {artist}");
    let candidates = run_yt_dlp_music_search(app, &quoted_query, MUSIC_SEARCH_CANDIDATES)
        .await
        .into_iter()
        .filter_map(entry_to_match)
        .collect();
    best_scored_match(
        app,
        candidates,
        title,
        artist,
        expected_duration,
        expected_album,
    )
    .await
}

// How many plain-YouTube candidates to score per query tried. Same
// reasoning as `MUSIC_SEARCH_CANDIDATES` (including the widened count):
// pull a wide pool and score them rather than trusting whichever one
// ranks first.
pub(super) const SEARCH_FALLBACK_CANDIDATES: u32 = 50;

pub(super) const OFFICIAL_QUERY_SUFFIXES: &[&str] = &["official audio", "official video"];

// Runs a scored plain-YouTube search once per suffix in
// `OFFICIAL_QUERY_SUFFIXES`, in order, returning the first one that
// produces a validated match — before finally trying a bare, unsuffixed
// query. Each of these is a full extra yt-dlp search in the worst case
// (nothing validates until the last, unsuffixed query), which is the
// deliberate trade: more latency on the hard-to-place tracks in exchange
// for a real shot at landing on the actual official upload instead of
// whatever a single bare query happened to rank first.
pub(super) async fn search_youtube_official_first(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: Option<&str>,
) -> Option<ScoredMatch> {
    for suffix in OFFICIAL_QUERY_SUFFIXES {
        let query = format!("{title} {artist} {suffix}");
        let candidates = search_youtube_many(app, &query, SEARCH_FALLBACK_CANDIDATES).await;
        if let Some(m) = best_scored_match(
            app,
            candidates,
            title,
            artist,
            expected_duration,
            expected_album,
        )
        .await
        {
            return Some(m);
        }
    }

    let query = format!("{title} {artist}");
    let candidates = search_youtube_many(app, &query, SEARCH_FALLBACK_CANDIDATES).await;
    best_scored_match(
        app,
        candidates,
        title,
        artist,
        expected_duration,
        expected_album,
    )
    .await
}

// Whether the plain-YouTube pick independently vouches for itself, so it may
// override the Music-tier pick when neither is album-confirmed. It does if:
//
// - both tiers landed on the same video (genuine agreement), or
// - its flat search data — duration within `DURATION_TOLERANCE_SECS` of the
//   expected one, plus a trusted uploader (`is_trusted_uploader`) — stands
//   on its own.
//
// This used to be "has a duration and a non-empty uploader", which every
// plain-tier result satisfies, so the plain pick always won no matter who
// uploaded it. That is how a remix from an unrelated Topic channel replaced
// a Music-tier pick that had already passed real title and duration checks.
pub(super) fn plain_corroborates(
    plain: &YoutubeMatch,
    music: Option<&YoutubeMatch>,
    artist: &str,
    expected_duration: Option<u32>,
) -> bool {
    if music.is_some_and(|m| m.video_id == plain.video_id) {
        return true;
    }
    let trusted = plain
        .uploader
        .as_deref()
        .is_some_and(|u| is_trusted_uploader(u, artist));
    let duration_ok = match (plain.duration, expected_duration) {
        (Some(c), Some(e)) => c.abs_diff(e) <= DURATION_TOLERANCE_SECS,
        (Some(_), None) => true,
        (None, _) => false,
    };
    trusted && duration_ok
}

// The single source of truth for "what audio does this download use" —
// called from `download.rs::run_audio_pipeline` instead of the track's
// analyze-time `preview_url`.
//
// Tries YouTube Music first (`find_youtube_music_match`), whose index leans
// toward clean official uploads; an album-confirmed match there is returned
// immediately. Otherwise plain YouTube search also runs (official-audio/
// video biased first, then bare; `search_youtube_official_first`) and the two
// picks are reconciled via `plain_corroborates`. Both tiers score candidates
// the same way (`match_score`) instead of trusting search rank, unlike
// `search_youtube`/`search_youtube_raw` (the analyze-time `preview_url`),
// which can be a live cut, a reaction video or an unrelated song.
//
// Returns `None` when neither tier clears the bar: "track not found" beats a
// track that plays the wrong song.
//
// `expected_album` is the real album/single from source metadata (Spotify);
// pass "" when unknown (always the case for tracks sourced from a YouTube
// playlist). When known, `best_scored_match` confirms a candidate on a match,
// discards a different part/volume of the release, and merely ranks any other
// mismatch lower.
pub async fn find_validated_audio_match(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: &str,
    token: &tokio_util::sync::CancellationToken,
) -> crate::AppResult<Option<YoutubeMatch>> {
    if token.is_cancelled() {
        return Err(crate::AppError::Cancelled);
    }
    tokio::select! {
        _ = token.cancelled() => Err(crate::AppError::Cancelled),
        res = find_validated_audio_match_inner(
            app,
            title,
            artist,
            expected_duration,
            expected_album,
        ) => Ok(res),
    }
}

pub(super) async fn find_validated_audio_match_inner(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: &str,
) -> Option<YoutubeMatch> {
    let expected_album = Some(expected_album).filter(|a| !a.trim().is_empty());
    let music_match =
        find_youtube_music_match(app, title, artist, expected_duration, expected_album).await;

    if let Some(m) = music_match.as_ref().filter(|m| m.album_confirmed) {
        logger::info(format!(
            "[Match] [FINAL PICK] (YouTube Music tier, album confirmed): \"{}\" — {}",
            m.result.title.as_deref().unwrap_or("?"),
            m.result.url
        ));
        return Some(m.result.clone());
    }

    // No album confirmation. A Music-tier pick is then vouched for by a single
    // `fetch_full_video_info` call (its flat entries never carry duration or
    // uploader), and title/artist/duration can all pass on a different
    // recording under a copied title. So cross-check against plain YouTube,
    // whose results carry flat duration+uploader.
    if music_match.is_none() {
        logger::info(
            "[Match] YouTube Music tier produced nothing, trying plain YouTube search".to_string(),
        );
    } else {
        logger::info("[Match] No confirmed album match — cross-checking plain YouTube search before committing to the Music-tier pick".to_string());
    }
    let plain_match =
        search_youtube_official_first(app, title, artist, expected_duration, expected_album).await;

    // `youtube.com` (unlike `music.youtube.com`) exposes `album`, so this is
    // where a genuine album confirmation can still fire.
    if let Some(m) = plain_match.as_ref().filter(|m| m.album_confirmed) {
        logger::info(format!(
            "[Match] [FINAL PICK] (plain YouTube tier, album confirmed): \"{}\" — {}",
            m.result.title.as_deref().unwrap_or("?"),
            m.result.url
        ));
        return Some(m.result.clone());
    }

    // Plain overrides Music only when it actually corroborates (see
    // `plain_corroborates`). Otherwise the Music pick stands — it already
    // passed real title/duration/album checks. Plain is still the last resort
    // when Music found nothing, labelled so the log shows it's unvouched.
    // A Music pick with no artist evidence (`weak`) also yields to any plain
    // pick that does credit the artist.
    let music_weak = music_match.as_ref().is_some_and(|m| m.weak);
    let plain_wins = plain_match.as_ref().is_some_and(|p| {
        plain_corroborates(
            &p.result,
            music_match.as_ref().map(|m| &m.result),
            artist,
            expected_duration,
        ) || (music_weak && !p.weak)
    });
    let (chosen, tier) = if plain_wins {
        (plain_match.map(|m| m.result), "plain YouTube, preferred")
    } else if let Some(m) = music_match {
        (Some(m.result), "YouTube Music")
    } else {
        (
            plain_match.map(|m| m.result),
            "plain YouTube, uncorroborated",
        )
    };

    match &chosen {
        Some(m) => logger::info(format!(
            "[Match] [FINAL PICK] ({tier} tier, no confirmed album): \"{}\" — {}",
            m.title.as_deref().unwrap_or("?"),
            m.url
        )),
        None => logger::info("[Match] Nothing validated on either tier".to_string()),
    }
    chosen
}
