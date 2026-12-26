use super::*;

pub(super) fn default_recommended_keys(items: &[CatalogItem], include_dubs: bool) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.recommended && (include_dubs || !item.is_dub_or_reissue))
        .map(|item| item.key.clone())
        .collect()
}

pub fn select_keys_from_spec(items: &[CatalogItem], spec: &str) -> Vec<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    if trimmed.eq_ignore_ascii_case("all") || trimmed == "*" {
        return items.iter().map(|i| i.key.clone()).collect();
    }
    if trimmed.eq_ignore_ascii_case("recommended") || trimmed.eq_ignore_ascii_case("rec") {
        return default_recommended_keys(items, false);
    }

    let mut out = Vec::new();
    for raw_token in trimmed.split(',') {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = token.split_once('-') {
            if let (Ok(start), Ok(end)) = (
                start_s.trim().parse::<usize>(),
                end_s.trim().parse::<usize>(),
            ) {
                let (lo, hi) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                for idx in lo..=hi {
                    if let Some(item) = idx.checked_sub(1).and_then(|i| items.get(i)) {
                        if !out.contains(&item.key) {
                            out.push(item.key.clone());
                        }
                    }
                }
                continue;
            }
        }
        if let Ok(idx) = token.parse::<usize>() {
            if let Some(item) = idx.checked_sub(1).and_then(|i| items.get(i)) {
                if !out.contains(&item.key) {
                    out.push(item.key.clone());
                }
            }
            continue;
        }
        let low = token.to_lowercase();
        for item in items {
            if (item.key == token || item.title.to_lowercase().contains(&low))
                && !out.contains(&item.key)
            {
                out.push(item.key.clone());
            }
        }
    }
    out
}

pub(super) fn interactive_select(
    discover: &CatalogDiscoverResult,
    include_dubs: bool,
) -> AppResult<(Vec<String>, Vec<String>)> {
    let albums: Vec<&CatalogItem> = discover
        .albums
        .iter()
        .filter(|i| include_dubs || !i.is_dub_or_reissue)
        .collect();
    let singles: Vec<&CatalogItem> = discover
        .singles
        .iter()
        .filter(|i| include_dubs || !i.is_dub_or_reissue)
        .collect();

    let is_tty = io::stdin().is_terminal() && io::stderr().is_terminal();
    if is_tty {
        let album_keys = checkbox_select("Albums & EPs", &albums)?;
        let single_keys = checkbox_select("Singles", &singles)?;
        Ok((album_keys, single_keys))
    } else {
        print_items("Albums & EPs", &albums);
        let album_keys = prompt_selection("Albums", &albums)?;
        print_items("Singles", &singles);
        let single_keys = prompt_selection("Singles", &singles)?;
        Ok((album_keys, single_keys))
    }
}

pub(super) struct CursorGuard<'a>(&'a Term);
impl Drop for CursorGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.show_cursor();
    }
}

pub(super) fn checkbox_select(label: &str, items: &[&CatalogItem]) -> AppResult<Vec<String>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let term = Term::stderr();
    let _guard = CursorGuard(&term);
    let _ = term.hide_cursor();

    let mut selected: Vec<bool> = items.iter().map(|i| i.recommended).collect();
    let mut filter = String::new();
    let mut searching = false;
    let mut cursor: usize = 0;
    let mut scroll: usize = 0;
    let mut rendered_lines: usize = 0;

    loop {
        let q = filter.to_lowercase();
        let visible: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                q.is_empty()
                    || item.title.to_lowercase().contains(&q)
                    || item.year.contains(&q)
                    || item.status.to_lowercase().contains(&q)
                    || format_explicit_tag(item).to_lowercase().contains(&q)
            })
            .map(|(idx, _)| idx)
            .collect();

        if visible.is_empty() {
            cursor = 0;
            scroll = 0;
        } else {
            if cursor >= visible.len() {
                cursor = visible.len() - 1;
            }
            let (rows, _) = term.size();
            let page_size = (rows as usize).saturating_sub(6).clamp(5, 20);
            if cursor < scroll {
                scroll = cursor;
            } else if cursor >= scroll + page_size {
                scroll = cursor + 1 - page_size;
            }
        }

        let (rows, cols) = term.size();
        let max_line_width = (cols as usize).saturating_sub(1);
        let page_size = (rows as usize).saturating_sub(6).clamp(5, 20);
        let max_title_width = (cols as usize).saturating_sub(28).max(16);

        if rendered_lines > 0 {
            let _ = term.clear_last_lines(rendered_lines);
        }

        let selected_count = selected.iter().filter(|&&s| s).count();
        let mut lines = Vec::with_capacity(page_size + 4);
        lines.push(format!(
            "{label} — {selected_count}/{} selected (showing {})",
            items.len(),
            visible.len()
        ));
        if searching {
            lines.push(format!("Filter: /{filter}_  (Enter/Esc to finish filter)"));
        } else if !filter.is_empty() {
            lines.push(format!(
                "Filter: \"{filter}\"  (/ edit, a all, n none, r rec, Space toggle, Enter confirm, q cancel)"
            ));
        } else {
            lines.push(
                "↑/↓ j/k move  PgUp/PgDn page  Space toggle  a all  n none  r rec  / filter  Enter confirm  q cancel"
                    .to_string(),
            );
        }

        if visible.is_empty() {
            lines.push("  (no matches)".to_string());
        } else {
            let end = (scroll + page_size).min(visible.len());
            for (vi, &item_idx) in visible.iter().enumerate().take(end).skip(scroll) {
                let item = items[item_idx];
                lines.push(format_checkbox_line(
                    item,
                    vi == cursor,
                    selected[item_idx],
                    max_line_width,
                    max_title_width,
                ));
            }
            if visible.len() > page_size {
                lines.push(format!("  ... {}-{} of {}", scroll + 1, end, visible.len()));
            }
        }

        // Prevent line wrapping so `clear_last_lines` always erases the full frame.
        if max_line_width > 0 {
            for line in &mut lines {
                *line = crate::progress::truncate(line, max_line_width);
            }
        }

        rendered_lines = lines.len();
        for line in &lines {
            let _ = term.write_line(line);
        }

        let key = term.read_key().map_err(AppError::from)?;
        if searching {
            match key {
                Key::Enter | Key::Escape => searching = false,
                Key::Backspace => {
                    filter.pop();
                    cursor = 0;
                    scroll = 0;
                }
                Key::Char(c) if !c.is_control() => {
                    filter.push(c);
                    cursor = 0;
                    scroll = 0;
                }
                _ => {}
            }
            continue;
        }

        match key {
            Key::ArrowUp | Key::Char('k') => {
                if !visible.is_empty() {
                    cursor = cursor.saturating_sub(1);
                }
            }
            Key::ArrowDown | Key::Char('j') => {
                if !visible.is_empty() && cursor + 1 < visible.len() {
                    cursor += 1;
                }
            }
            Key::PageUp => {
                cursor = cursor.saturating_sub(page_size);
            }
            Key::PageDown => {
                if !visible.is_empty() {
                    cursor = (cursor + page_size).min(visible.len() - 1);
                }
            }
            Key::Home | Key::Char('g') => cursor = 0,
            Key::End | Key::Char('G') => {
                if !visible.is_empty() {
                    cursor = visible.len() - 1;
                }
            }
            Key::Char(' ') => {
                if let Some(&item_idx) = visible.get(cursor) {
                    selected[item_idx] = !selected[item_idx];
                }
            }
            Key::Char('a') => {
                for &item_idx in &visible {
                    selected[item_idx] = true;
                }
            }
            Key::Char('n') => {
                for &item_idx in &visible {
                    selected[item_idx] = false;
                }
            }
            Key::Char('r') => {
                for &item_idx in &visible {
                    selected[item_idx] = items[item_idx].recommended;
                }
            }
            Key::Char('/') => {
                searching = true;
            }
            Key::Enter => {
                let _ = term.clear_last_lines(rendered_lines);
                let chosen: Vec<String> = items
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| selected[*idx])
                    .map(|(_, item)| item.key.clone())
                    .collect();
                let _ = term.write_line(&format!(
                    "{label}: selected {} of {}",
                    chosen.len(),
                    items.len()
                ));
                return Ok(chosen);
            }
            Key::Escape | Key::Char('q') => {
                let _ = term.clear_last_lines(rendered_lines);
                return Err(AppError::Cancelled);
            }
            _ => {}
        }
    }
}

pub(super) fn format_checkbox_line(
    item: &CatalogItem,
    is_cursor: bool,
    is_selected: bool,
    max_line_width: usize,
    fallback_title_width: usize,
) -> String {
    let pointer = if is_cursor { ">" } else { " " };
    let mark = if is_selected { "x" } else { " " };
    let year = if item.year.is_empty() {
        "----"
    } else {
        item.year.as_str()
    };
    let explicit = format_explicit_tag(item);
    let wiki = if item.wiki_matched { " [w]" } else { "" };
    let prefix = format!("{pointer} [{mark}] {year}  ");
    let suffix = format!(" ({}){explicit}{wiki}", item.status);
    let title_budget = if max_line_width > 0 {
        max_line_width
            .saturating_sub(prefix.chars().count() + suffix.chars().count())
            .max(12)
    } else {
        fallback_title_width
    };
    let title = crate::progress::truncate(&item.title, title_budget);
    format!("{prefix}{title}{suffix}")
}

pub(super) fn prompt_selection(label: &str, items: &[&CatalogItem]) -> AppResult<Vec<String>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    eprint!("{label} [recommended | all | none | e.g. 1,3-5]: ");
    io::stderr().flush().map_err(AppError::from)?;
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(AppError::from)?;
    let owned: Vec<CatalogItem> = items.iter().map(|i| (*i).clone()).collect();
    let spec = line.trim();
    if spec.is_empty() {
        Ok(default_recommended_keys(&owned, true))
    } else {
        Ok(select_keys_from_spec(&owned, spec))
    }
}
