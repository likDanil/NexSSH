//! Native terminal state. Session threads parse output; the UI samples dirty frames.
use std::{num::NonZeroU16, sync::LazyLock};

use regex::Regex;
use slint::{Color, Model, ModelExt, ModelRc, SharedString, VecModel};

use crate::TerminalCell;
use crate::services::{MAX_TERMINAL_LINK_BYTES, terminal_web_url};

mod search;

include!(concat!(env!("OUT_DIR"), "/terminal_palettes.rs"));

/// Keep unchanged text items (and their renderer caches) alive across frames.
/// Replacing the entire model makes Slint invalidate every run, even for a cursor move.
pub fn present(ui: &crate::AppWindow, cells: Vec<TerminalCell>) {
    let current = ui.get_cells();
    if cells.is_empty() {
        if current.row_count() != 0 {
            // Drop the backing allocation as well when the last tab/screen is cleared.
            ui.set_cells(ModelRc::default());
        }
        return;
    }
    let Some(model) = current.as_any().downcast_ref::<VecModel<TerminalCell>>() else {
        ui.set_cells(ModelRc::new(VecModel::from(cells)));
        return;
    };
    for index in (cells.len()..model.row_count()).rev() {
        model.remove(index);
    }
    let shared = model.row_count();
    let mut cells = cells.into_iter();
    for (index, cell) in cells.by_ref().take(shared).enumerate() {
        if model.row_data(index).as_ref() != Some(&cell) {
            model.set_row_data(index, cell);
        }
    }
    if cells.len() > 0 {
        model.extend(cells);
    }
}

pub fn link_at(ui: &crate::AppWindow, row: i32, col: i32) -> SharedString {
    // Hit-test the displayed frame, even when a session has already parsed more output.
    let cells = ui.get_cells();
    cells.model_tracker().track_row_count_changes();
    let mut start = 0;
    let mut end = cells.row_count();
    while start < end {
        let middle = start + (end - start) / 2;
        let Some(cell) = cells.row_data_tracked(middle) else {
            break;
        };
        if (row, col) < (cell.row, cell.col) {
            end = middle;
        } else if (row, col) >= (cell.row, cell.col + cell.span) {
            start = middle + 1;
        } else {
            return cell.link;
        }
    }
    SharedString::default()
}

fn web_links(screen: &vt100::Screen) -> Vec<Vec<SharedString>> {
    static WEB_ADDRESS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s\p{Cc}"'<>\\`]+"#).unwrap());

    let (rows, cols) = screen.size();
    let mut links = vec![Vec::new(); usize::from(rows.get())];
    let mut text = String::new();
    let mut row_offsets = Vec::new();
    for (row, line) in (0..rows.get()).zip(screen.rows(0, cols.get())) {
        row_offsets.push((row, text.len()));
        text.push_str(&line);
        if screen.row_wrapped(row) && row + 1 < rows.get() {
            continue;
        }

        for candidate in WEB_ADDRESS.find_iter(&text) {
            if candidate.len() > MAX_TERMINAL_LINK_BYTES
                || screen.row_wrapped(row) && candidate.end() == text.len()
            {
                continue;
            }
            let mut address = candidate
                .as_str()
                .trim_end_matches(['.', ',', ':', ';', '!', '?']);
            for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
                if address.ends_with(close) {
                    let excess = address
                        .matches(close)
                        .count()
                        .saturating_sub(address.matches(open).count());
                    let suffix = address.len() - address.trim_end_matches(close).len();
                    address = &address[..address.len() - excess.min(suffix)];
                }
            }
            if terminal_web_url(address).is_none() {
                continue;
            }
            let end = candidate.start() + address.len();
            let link = SharedString::from(address);
            for (index, &(row, start)) in row_offsets.iter().enumerate() {
                let row_end = row_offsets.get(index + 1).map_or(text.len(), |&(_, at)| at);
                if row_end <= candidate.start() || start >= end {
                    continue;
                }
                let row_links = &mut links[usize::from(row)];
                row_links.resize(usize::from(cols.get()), SharedString::default());
                let mut offset = start;
                for col in 0..cols.get() {
                    let Some(cell) = screen.cell(row, col) else {
                        break;
                    };
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    let next = offset + cell.contents().len().max(1);
                    if offset < end && next > candidate.start() {
                        row_links[usize::from(col)] = link.clone();
                    }
                    offset = next;
                    if offset >= end || offset >= row_end {
                        break;
                    }
                }
            }
        }
        text.clear();
        row_offsets.clear();
    }
    links
}

#[derive(Default)]
pub struct Replies(Vec<u8>, pub u64);

impl vt100::Callbacks for Replies {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.1 = self.1.wrapping_add(1);
    }
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        let [b"8", _, target @ ..] = params else {
            return;
        };
        if target.is_empty() {
            return;
        }
        // vte splits OSC arguments at semicolons and may truncate after its 16th argument.
        // Reject that case and reconstruct the URI for sequences within the parser's limit.
        let length = target.iter().map(|part| part.len()).sum::<usize>() + target.len() - 1;
        let url = if params.len() < 16 && length <= MAX_TERMINAL_LINK_BYTES {
            let bytes = target.join(&b';');
            std::str::from_utf8(&bytes).ok().and_then(terminal_web_url)
        } else {
            None
        };
        screen.set_hyperlink(url.map(Into::into));
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        code: char,
    ) {
        let arg = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let reply = match (prefix, code, arg) {
            (None, 'n', 5) => "\x1b[0n".to_owned(),
            (None | Some(b'?'), 'n', 6) => {
                let (row, col) = screen.cursor_position();
                format!(
                    "\x1b[{}{};{}R",
                    if prefix.is_some() { "?" } else { "" },
                    row + 1,
                    col + 1
                )
            }
            (None, 'c', 0) => "\x1b[?1;2c".to_owned(),
            _ => return,
        };
        if self.0.len() + reply.len() <= 65536 {
            self.0.extend_from_slice(reply.as_bytes());
        }
    }
}

type SelectionPoint = (usize, u16);

pub struct Terminal {
    pub parser: vt100::Parser<Replies>,
    pub dirty: bool,
    pub output_revision: u64,
    theme: usize,
    selection: Option<(SelectionPoint, SelectionPoint)>,
    pub highlighting: bool,
    pub highlight_colors: [Color; 6],
    search: search::Search,
    glyphs: std::collections::HashMap<char, SharedString>,
}

impl Terminal {
    #[cfg(test)]
    pub fn new(rows: u16, cols: u16) -> Self {
        Self::with_scrollback(rows, cols, 10000)
    }

    pub fn with_scrollback(rows: u16, cols: u16, scrollback: usize) -> Self {
        Self {
            parser: vt100::Parser::new_with_callbacks(
                nonzero(rows),
                nonzero(cols),
                scrollback.clamp(1000, 100000),
                Replies::default(),
            ),
            dirty: true,
            output_revision: 0,
            theme: 0,
            selection: None,
            highlighting: false,
            highlight_colors: [Color::default(); 6],
            search: search::Search::default(),
            glyphs: Default::default(),
        }
    }

    pub fn set_theme(&mut self, theme: i32) {
        let theme = theme.clamp(0, 3) as usize;
        if self.theme != theme {
            self.theme = theme;
            self.dirty = true;
        }
    }

    pub fn process(&mut self, bytes: &[u8]) {
        self.selection = None;
        self.parser.process(bytes);
        self.output_revision = self.output_revision.wrapping_add(1);
        self.search.invalidate();
        self.dirty = true;
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> bool {
        if self.parser.screen().size() == (nonzero(rows), nonzero(cols)) {
            return false;
        }
        self.parser.set_size(nonzero(rows), nonzero(cols));
        self.search.invalidate();
        self.selection = None;
        self.dirty = true;
        true
    }

    pub fn scroll(&mut self, lines: i32) {
        if self.parser.screen().alternate_screen() {
            return;
        }
        self.scroll_viewport(lines);
        self.selection = None;
        self.dirty = true;
    }

    fn scroll_viewport(&mut self, lines: i32) {
        if self.parser.screen().alternate_screen() {
            return;
        }
        let offset = self
            .parser
            .screen()
            .scrollback()
            .saturating_add_signed(lines as isize);
        self.parser.screen_mut().set_scrollback(offset);
    }

    pub fn follow_output(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
        self.dirty = true;
    }

    pub fn replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.parser.callbacks_mut().0)
    }

    pub fn paste(&self, text: &str) -> Vec<u8> {
        // Control sequences in clipboard text must not escape bracketed-paste mode.
        let clean: String = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .collect();
        if self.parser.screen().bracketed_paste() {
            format!("\x1b[200~{clean}\x1b[201~").into_bytes()
        } else {
            clean.replace('\n', "\r").into_bytes()
        }
    }

    pub fn select(&mut self, row: i32, col: i32, start: bool) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let first = screen.scrollback_len() - screen.scrollback();
        let point = (
            first + row.clamp(0, i32::from(rows.get()) - 1) as usize,
            col.clamp(0, i32::from(cols.get())) as u16,
        );
        if start {
            self.selection = Some((point, point));
        } else if let Some((_, end)) = &mut self.selection {
            *end = point;
        }
        self.dirty = true;
    }

    pub fn scroll_selection(&mut self, lines: i32, row: i32, col: i32) {
        if self.selection.is_some() {
            self.scroll_viewport(lines);
            self.select(row, col, false);
        }
    }

    pub fn selected(&self) -> String {
        let screen = self.parser.screen();
        if let Some((a, b)) = self.selection {
            let (a, b) = if a <= b { (a, b) } else { (b, a) };
            return screen.buffer_contents_between(a, b);
        }
        let Some(hit) = self.search.visible_active() else {
            return String::new();
        };
        let first = screen.scrollback_len() - screen.scrollback();
        let end = first + usize::from(screen.size().0.get());
        if hit.start.0 < first || hit.end.0 >= end {
            return String::new();
        }
        screen.contents_between(
            (hit.start.0 - first) as u16,
            hit.start.1,
            (hit.end.0 - first) as u16,
            hit.end.1,
        )
    }
    pub fn history(&self, limit: usize) -> String {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let total = screen.scrollback_len() + usize::from(rows.get());
        // Moving the viewport would permanently pad every visited history row
        // to the full terminal width, even for a read from a background tab.
        let mut text = screen
            .buffer_contents_between((total.saturating_sub(limit), 0), (total - 1, cols.get()));
        text.truncate(text.trim_end_matches('\n').len());
        text
    }
    pub fn find(
        &mut self,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        regex: bool,
        direction: i32,
    ) {
        if direction == 0 {
            self.search
                .set_query(query, case_sensitive, whole_word, regex);
        }
        let screen = self.parser.screen_mut();
        self.search.scan(screen, direction);
        if let Some(hit) = self.search.active {
            let history = screen.scrollback_len();
            let first = history - screen.scrollback();
            let rows = usize::from(screen.size().0.get());
            if hit.start.0 < first || hit.end.0 >= first + rows {
                let margin = rows.saturating_sub(hit.end.0 - hit.start.0 + 1) / 2;
                screen.set_scrollback(history.saturating_sub(hit.start.0.saturating_sub(margin)));
            }
        }
        self.selection = None;
        self.dirty = true;
    }

    pub fn find_status(&mut self) -> crate::FindStatus {
        self.dirty |= self.search.refresh(self.parser.screen());
        self.search.status.clone()
    }

    pub fn end_find(&mut self) {
        self.search = search::Search::default();
        self.dirty = true;
    }

    pub fn frame(&mut self) -> Vec<TerminalCell> {
        self.dirty = false;
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let first = screen.scrollback_len() - screen.scrollback();
        let links = web_links(screen);
        let mut cells: Vec<TerminalCell> = Vec::new();
        let palette = PALETTES[self.theme];
        let background = rgb(palette[0]);
        let selection = self.selection.map(|(a, b)| (a.min(b), a.max(b)));
        // Scratch storage is shared by all rows of this frame instead of allocating
        // three buffers for every line. It is not retained by inactive tabs.
        let mut highlights = vec![None; cols.get() as usize];
        let mut text = String::new();
        let mut mapping = Vec::new();
        for row in 0..rows.get() {
            highlights.fill(None);
            if self.highlighting && !screen.alternate_screen() {
                text.clear();
                mapping.clear();
                for col in 0..cols.get() {
                    let Some(cell) = screen.cell(row, col) else {
                        continue;
                    };
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    let chars = if cell.contents().is_empty() {
                        " "
                    } else {
                        cell.contents()
                    };
                    let own = cell.fgcolor() != vt100::Color::Default
                        || cell.bgcolor() != vt100::Color::Default
                        || cell.inverse();
                    mapping.extend(std::iter::repeat_n(
                        (col, if cell.is_wide() { 2 } else { 1 }, own),
                        chars.len(),
                    ));
                    text.push_str(chars);
                }
                for (start, end, kind) in crate::highlight::find(&text) {
                    if mapping[start..end].iter().any(|(_, _, own)| *own) {
                        continue;
                    }
                    let (from, _, _) = mapping[start];
                    let (to, width, _) = mapping[end - 1];
                    for col in from..to + width {
                        highlights[col as usize] = Some(kind);
                    }
                }
            }
            for col in 0..cols.get() {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let foreground = match cell.fgcolor() {
                    vt100::Color::Idx(index) if index < 8 && cell.bold() => {
                        vt100::Color::Idx(index + 8)
                    }
                    other => other,
                };
                let mut fg = color(foreground, rgb(palette[1]), &palette);
                let mut bg = color(cell.bgcolor(), background, &palette);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg = Color::from_rgb_u8(fg.red() / 2, fg.green() / 2, fg.blue() / 2);
                }
                if let Some(kind) = highlights[col as usize] {
                    fg = self.highlight_colors[kind];
                }
                if let Some(active) = self.search.highlight((first + usize::from(row), col)) {
                    bg = rgb(match (self.theme == 0, active) {
                        (true, false) => 0xf6e2a6,
                        (true, true) => 0xf0b43c,
                        (false, false) => 0x665322,
                        (false, true) => 0xab720e,
                    });
                    fg = rgb(if self.theme == 0 { 0x1b1b1b } else { 0xffffff });
                }
                if let Some((a, b)) = selection {
                    let point = (first + usize::from(row), col);
                    if point >= a && point < b {
                        let (r, g, b, alpha) = if self.theme == 0 {
                            (58, 111, 192, 0.2)
                        } else if self.theme == 3 {
                            (147, 186, 245, 0.24)
                        } else {
                            (136, 179, 238, if self.theme == 2 { 0.22 } else { 0.24 })
                        };
                        let mix = |a: u8, b: u8| {
                            ((f64::from(a) * (1.0 - alpha)) + (f64::from(b) * alpha)) as u8
                        };
                        bg = Color::from_rgb_u8(
                            mix(bg.red(), r),
                            mix(bg.green(), g),
                            mix(bg.blue(), b),
                        );
                    }
                }
                let text = if cell.contents().is_empty() {
                    " "
                } else {
                    cell.contents()
                };
                let link = cell.hyperlink().unwrap_or_else(|| {
                    links[usize::from(row)]
                        .get(usize::from(col))
                        .map_or("", SharedString::as_str)
                });
                let underline = cell.underline() || !link.is_empty();
                if text == " " && bg == background && !underline {
                    continue;
                }
                let span = if cell.is_wide() { 2 } else { 1 };
                // Keep short gaps inside an ASCII run so Skia doesn't need a
                // separate text layout per word. Never extend a link, painted
                // background or underline across an implicit blank.
                if text.is_ascii()
                    && let Some(last) = cells.last_mut()
                    && last.row == i32::from(row)
                    && last.ascii
                    && last.foreground == fg
                    && last.background == bg
                    && last.bold == cell.bold()
                    && last.underline == underline
                    && last.link.as_str() == link
                {
                    let gap = i32::from(col) - last.col - last.span;
                    if gap == 0 || ((1..=4).contains(&gap) && !underline && bg == background) {
                        if gap > 0 {
                            last.text.push_str(&"    "[..gap as usize]);
                        }
                        last.text.push_str(text);
                        last.span += gap + span;
                        continue;
                    }
                }
                // Intern single non-ASCII scalars only. Multi-codepoint clusters
                // keep their original shaping and never enter the cache.
                let mut chars = text.chars();
                let single = chars.next().filter(|_| chars.next().is_none());
                let glyph = if let Some(ch) = single.filter(|ch| !ch.is_ascii()) {
                    if self.glyphs.len() >= 1024 && !self.glyphs.contains_key(&ch) {
                        self.glyphs.clear();
                    }
                    self.glyphs.entry(ch).or_insert_with(|| text.into()).clone()
                } else {
                    text.into()
                };
                cells.push(TerminalCell {
                    row: row.into(),
                    col: col.into(),
                    span,
                    text: glyph,
                    shape: single.map_or(0, cell_shape),
                    foreground: fg,
                    background: bg,
                    bold: cell.bold(),
                    underline,
                    link: link.into(),
                    ascii: text.is_ascii(),
                });
            }
        }
        cells
    }
}

// Bits L/R/U/D describe orthogonal strokes. Filled blocks and
// Powerline separators use their own cell-sized primitives.
fn cell_shape(ch: char) -> i32 {
    match ch {
        '─' => 3,
        '│' => 12,
        '┌' => 10,
        '┐' => 9,
        '└' => 6,
        '┘' => 5,
        '├' => 14,
        '┤' => 13,
        '┬' => 11,
        '┴' => 7,
        '┼' => 15,
        '█' => 16,
        '▀' => 17,
        '▄' => 18,
        '▌' => 19,
        '▐' => 20,
        '\u{e0b0}' => 21,
        '\u{e0b2}' => 22,
        _ => 0,
    }
}

fn nonzero(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value.max(1)).unwrap()
}

fn rgb(value: u32) -> Color {
    Color::from_rgb_u8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

fn color(value: vt100::Color, default: Color, palette: &[u32; 18]) -> Color {
    match value {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color::from_rgb_u8(r, g, b),
        vt100::Color::Idx(index) if index < 16 => rgb(palette[index as usize + 2]),
        vt100::Color::Idx(index) if index >= 232 => {
            let value = 8 + (index - 232) * 10;
            Color::from_rgb_u8(value, value, value)
        }
        vt100::Color::Idx(index) => {
            let n = index - 16;
            let level = |v| if v == 0 { 0 } else { 55 + v * 40 };
            Color::from_rgb_u8(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
    }
}

/// Encode Slint keys in the terminal's current cursor mode (including xterm modifiers).
pub fn encode_key(text: &str, control: bool, alt: bool, shift: bool, application: bool) -> Vec<u8> {
    use slint::platform::Key;
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return Vec::new();
    };
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let arrows = [
        Key::UpArrow,
        Key::DownArrow,
        Key::RightArrow,
        Key::LeftArrow,
        Key::Home,
        Key::End,
    ];
    if let Some(i) = arrows.iter().position(|k| char::from(*k) == ch) {
        let suffix = ['A', 'B', 'C', 'D', 'H', 'F'][i];
        return if modifier > 1 {
            format!("\x1b[1;{modifier}{suffix}")
        } else {
            format!("\x1b{}{suffix}", if application { 'O' } else { '[' })
        }
        .into_bytes();
    }
    let numbered = [
        Key::Insert,
        Key::Delete,
        Key::PageUp,
        Key::PageDown,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
    ];
    if let Some(i) = numbered.iter().position(|k| char::from(*k) == ch) {
        let number = [2, 3, 5, 6, 15, 17, 18, 19, 20, 21, 23, 24][i];
        return if modifier > 1 {
            format!("\x1b[{number};{modifier}~")
        } else {
            format!("\x1b[{number}~")
        }
        .into_bytes();
    }
    if let Some(i) = [Key::F1, Key::F2, Key::F3, Key::F4]
        .iter()
        .position(|k| char::from(*k) == ch)
    {
        let suffix = ['P', 'Q', 'R', 'S'][i];
        return if modifier > 1 {
            format!("\x1b[1;{modifier}{suffix}")
        } else {
            format!("\x1bO{suffix}")
        }
        .into_bytes();
    }
    if matches!(ch, '\u{10}'..='\u{18}' | '\u{f700}'..='\u{f8ff}') {
        return Vec::new();
    }
    let result = match ch {
        '\n' | '\r' => vec![b'\r'],
        '\x08' => vec![0x7f],
        '\x19' => b"\x1b[Z".to_vec(),
        '\t' if shift => b"\x1b[Z".to_vec(),
        ' ' | '@' if control => vec![0],
        '?' if control => vec![0x7f],
        _ if control && ch.is_ascii() && ('@'..='_').contains(&ch.to_ascii_uppercase()) => {
            vec![ch.to_ascii_uppercase() as u8 & 0x1f]
        }
        _ => text.as_bytes().to_vec(),
    };
    if alt {
        [b"\x1b".as_slice(), &result].concat()
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_words_share_layouts_without_extending_links_or_backgrounds() {
        let mut term = Terminal::new(4, 60);
        term.process(b"one two    three     far\r\n\x1b[44mA\x1b[0m \x1b[44mB\x1b[0m\r\n");
        term.process(b"\x1b]8;;https://example.test/\x07x\x1b]8;;\x07 ");
        term.process(b"\x1b]8;;https://example.test/\x07y\x1b]8;;\x07\r\n");
        term.process("left 界 right".as_bytes());
        let cells = term.frame();
        let runs = cells
            .iter()
            .map(|c| (c.row, c.col, c.span, c.text.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            runs,
            [
                (0, 0, 16, "one two    three"),
                (0, 21, 3, "far"),
                (1, 0, 1, "A"),
                (1, 2, 1, "B"),
                (2, 0, 1, "x"),
                (2, 2, 1, "y"),
                (3, 0, 4, "left"),
                (3, 5, 2, "界"),
                (3, 8, 5, "right"),
            ]
        );
        assert_eq!(cells[4].link, "https://example.test/");
        assert_eq!(cells[4].link, cells[5].link);
    }

    #[test]
    fn long_combining_sequences_preserve_shared_links_and_screen_snapshots() {
        assert!(std::mem::size_of::<vt100::Cell>() <= 24);
        let mut term = Terminal::new(2, 16);
        let cluster = "я\u{301}\u{302}\u{303}";
        term.process(b"\x1b]8;;https://example.test/\x07A");
        term.process(cluster.as_bytes());
        let snapshot = term.parser.screen().clone();
        term.process("\u{304}B\x1b]8;;\x07\r\nnext\r\nlast".as_bytes());
        term.scroll(1);
        let screen = term.parser.screen();
        assert_eq!(snapshot.cell(0, 1).unwrap().contents(), cluster);
        assert_eq!(
            screen.cell(0, 1).unwrap().contents(),
            format!("{cluster}\u{304}")
        );
        assert_eq!(screen.cell(0, 0).unwrap().contents(), "A");
        assert_eq!(screen.cell(0, 2).unwrap().contents(), "B");
        for col in 0..3 {
            assert_eq!(
                screen.cell(0, col).unwrap().hyperlink(),
                Some("https://example.test/")
            );
        }
        term.resize(3, 20);
        assert_eq!(
            term.parser.screen().cell(0, 1).unwrap().contents(),
            format!("{cluster}\u{304}")
        );
        term.process(b"\x1b[1;2HZ");
        let overwritten = term.parser.screen().cell(0, 1).unwrap();
        assert_eq!(overwritten.contents(), "Z");
        assert_eq!(overwritten.hyperlink(), None);
    }

    #[test]
    fn history_reads_physical_row_limits_without_moving_the_viewport() {
        let mut term = Terminal::new(2, 6);
        term.process(b"first\r\nabcdefgh\r\n\r\nlast\r\n");
        term.scroll(3);
        let offset = term.parser.screen().scrollback();
        let visible = term.parser.screen().contents();
        assert_eq!(term.history(0), "");
        assert_eq!(term.history(2), "last");
        assert_eq!(term.history(4), "gh\n\nlast");
        assert_eq!(term.history(5), "abcdefgh\n\nlast");
        assert_eq!(term.history(100), "first\nabcdefgh\n\nlast");
        assert_eq!(term.parser.screen().scrollback(), offset);
        assert_eq!(term.parser.screen().contents(), visible);
    }

    #[test]
    fn grid_shapes_preserve_unicode_text_and_cell_offsets() {
        let mut term = Terminal::new(2, 30);
        term.process("Я┌─┐█\u{e0b0}界".as_bytes());
        let cells = term.frame();
        assert_eq!(
            cells.iter().map(|c| c.shape).collect::<Vec<_>>(),
            [0, 10, 3, 9, 16, 21, 0]
        );
        assert_eq!(cells[6].col, 6);
        assert_eq!(cells[6].span, 2);
        assert_eq!(cells[1].text.as_str(), "┌");
        assert_eq!(term.frame(), cells);
    }

    #[test]
    fn presentation_reuses_model_and_handles_edits_growth_shrink_and_clear() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = crate::AppWindow::new().unwrap();
        let mut terminal = Terminal::new(4, 40);
        terminal.process(b"first\r\nsecond");
        present(&ui, terminal.frame());
        let model = ui.get_cells();
        assert_eq!(model.row_count(), 2);
        terminal.process(b"\x1b[1;1HFirst");
        let changed = terminal.frame();
        present(&ui, changed.clone());
        assert!(model == ui.get_cells());
        assert_eq!(model.iter().collect::<Vec<_>>(), changed);
        present(&ui, changed.clone());
        assert!(model == ui.get_cells());
        terminal.process(b"\x1b[3;1Hthird");
        let grown = terminal.frame();
        present(&ui, grown.clone());
        assert!(model == ui.get_cells());
        assert_eq!(model.iter().collect::<Vec<_>>(), grown);
        present(&ui, changed[..1].to_vec());
        assert_eq!(model.row_count(), 1);
        assert_eq!(model.row_data(0), Some(changed[0].clone()));
        present(&ui, vec![]);
        assert_eq!(ui.get_cells().row_count(), 0);
        assert!(model != ui.get_cells());
        present(&ui, changed.clone());
        assert_eq!(ui.get_cells().iter().collect::<Vec<_>>(), changed);
    }

    #[test]
    fn terminal_links_follow_wrapped_cells_and_exclude_surrounding_punctuation() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = crate::AppWindow::new().unwrap();
        let mut terminal = Terminal::new(6, 16);
        terminal.process("界 (https://example.test/путь).\r\nhttps://\r\n".as_bytes());
        present(&ui, terminal.frame());

        assert!(link_at(&ui, 0, 3).is_empty());
        assert_eq!(link_at(&ui, 0, 4), "https://example.test/путь");
        assert_eq!(link_at(&ui, 1, 0), "https://example.test/путь");
        assert!(link_at(&ui, 1, 13).is_empty());
        assert!(link_at(&ui, 2, 0).is_empty());
    }

    #[test]
    fn osc8_targets_follow_cells_into_scrollback() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = crate::AppWindow::new().unwrap();
        let mut terminal = Terminal::new(3, 10);
        terminal.process(b"\x1b]8;id=guide;https://example.test/a;b\x1b");
        terminal.process("\\界 documentation\x1b]8;;\x07\r\nplain\r\nlive".as_bytes());
        terminal.resize(3, 12);
        terminal.scroll(1);
        present(&ui, terminal.frame());

        assert_eq!(link_at(&ui, 0, 0), "https://example.test/a;b");
        assert_eq!(link_at(&ui, 0, 1), "https://example.test/a;b");
        assert_eq!(link_at(&ui, 1, 0), "https://example.test/a;b");
        assert!(link_at(&ui, 2, 0).is_empty());
    }

    #[test]
    fn osc8_targets_clear_on_overwrite_erase_and_unsupported_links() {
        let mut terminal = Terminal::new(3, 40);
        terminal.process(b"\x1b]8;;https://example.test\x07AB\x1b[0mC\x1b]8;;\x07");
        terminal.process(b"\rX\x1b[2G\x1b[X");
        let screen = terminal.parser.screen();
        assert_eq!(screen.cell(0, 0).unwrap().hyperlink(), None);
        assert_eq!(screen.cell(0, 1).unwrap().hyperlink(), None);
        assert_eq!(
            screen.cell(0, 2).unwrap().hyperlink(),
            Some("https://example.test/")
        );

        for invalid in ["file:///tmp/test", "javascript:alert(1)", "https://"] {
            let bytes = format!("\r\x1b]8;;https://example.test\x07A\x1b]8;;{invalid}\x07B");
            terminal.process(bytes.as_bytes());
            let screen = terminal.parser.screen();
            assert_eq!(
                screen.cell(0, 0).unwrap().hyperlink(),
                Some("https://example.test/")
            );
            assert_eq!(screen.cell(0, 1).unwrap().hyperlink(), None);
        }

        terminal.process(b"\x1bcD");
        assert_eq!(
            terminal.parser.screen().cell(0, 0).unwrap().hyperlink(),
            None
        );
    }

    #[test]
    fn terminal_links_open_only_on_a_modified_click() {
        use slint::platform::{Key, PointerEventButton, WindowEvent};
        use slint::{ComponentHandle, LogicalPosition, LogicalSize};
        use std::{cell::RefCell, rc::Rc};

        i_slint_backend_testing::init_no_event_loop();
        let ui = crate::AppWindow::new().unwrap();
        ui.set_sidebar_hidden(true);
        ui.set_active_tab(0);
        ui.set_active_state(2);
        ui.window().set_size(LogicalSize::new(800.0, 600.0));
        ui.show().unwrap();
        let mut terminal = Terminal::new(6, 40);
        terminal.process(b"https://example.test/");
        present(&ui, terminal.frame());

        let weak = ui.as_weak();
        ui.on_terminal_link_at(move |row, col| link_at(&weak.unwrap(), row, col));
        let opened = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&opened);
        ui.on_terminal_open_link(move |link| recorded.borrow_mut().push(link));

        let window = ui.window();
        let position = LogicalPosition::new(24.0, 54.0);
        let button = PointerEventButton::Left;
        let press = || window.dispatch_event(WindowEvent::PointerPressed { position, button });
        let release = || window.dispatch_event(WindowEvent::PointerReleased { position, button });

        press();
        release();
        assert!(opened.borrow().is_empty());

        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
        press();
        window.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(35.0, 54.0),
        });
        release();
        assert!(opened.borrow().is_empty());

        press();
        release();
        assert_eq!(opened.borrow().as_slice(), &["https://example.test/"]);

        terminal.process(
            b"\r\x1b]8;;https://target.test/guide\x1b\\https://label.test/\x1b]8;;\x1b\\\x1b[K",
        );
        present(&ui, terminal.frame());
        press();
        release();
        assert_eq!(
            opened.borrow().as_slice(),
            &["https://example.test/", "https://target.test/guide"],
        );
    }

    #[test]
    fn drag_selection_keeps_its_anchor_and_copies_history_and_live_rows() {
        let mut terminal = Terminal::new(2, 8);
        terminal.process("ab界cdefgh\r\nthird\r\nlast".as_bytes());
        terminal.scroll(2);
        terminal.select(0, 0, true);
        terminal.scroll_selection(-1, 1, 5);
        terminal.scroll_selection(-1, 1, 4);
        terminal.select(1, 4, false);
        assert_eq!(terminal.selected(), "ab界cdefgh\nthird\nlast");

        terminal.select(1, 4, true);
        terminal.scroll_selection(2, 0, 0);
        assert_eq!(terminal.selected(), "ab界cdefgh\nthird\nlast");
    }

    #[test]
    fn inverse_sgr_only_affects_the_cells_written_with_it() {
        let mut terminal = Terminal::new(3, 10);
        terminal.set_theme(3);
        terminal.process(b"body\r\n\x1b[7mitem");
        let palette = PALETTES[3];
        let frame = terminal.frame();
        assert_eq!(frame.len(), 2);
        assert_eq!(frame[0].text, "body");
        assert_eq!(frame[0].background, rgb(palette[0]));
        assert_eq!(frame[1].text, "item");
        assert_eq!(frame[1].background, rgb(palette[1]));
        assert_eq!(frame[1].foreground, rgb(palette[0]));

        terminal.process(b"\x1b[27m");
        assert_eq!(terminal.frame(), frame);
    }

    #[test]
    fn selection_handles_wide_characters_and_search_reaches_history() {
        let mut terminal = Terminal::with_scrollback(2, 20, 1000);
        terminal.process("Я界 abc\r\nsecond\r\nthird\r\nfourth".as_bytes());
        let live = terminal.parser.screen().contents();
        terminal.find("Я界", false, false, false, 0);
        assert_eq!(terminal.find_status().count, 1);
        assert_eq!(terminal.selected(), "Я界");
        assert!(terminal.parser.screen().scrollback() > 0);
        terminal.find("third", false, false, false, 0);
        assert_eq!(terminal.find_status().count, 1);
        assert_eq!(terminal.selected(), "third");
        let offset = terminal.parser.screen().scrollback();
        assert_eq!(terminal.history(4), "Я界 abc\nsecond\nthird\nfourth");
        assert_eq!(terminal.parser.screen().scrollback(), offset);
        terminal.follow_output();
        assert_eq!(terminal.parser.screen().contents(), live);
        terminal.find("missing", false, false, false, 0);
        assert_eq!(terminal.find_status().count, 0);
        assert_eq!(terminal.parser.screen().scrollback(), 0);
    }

    #[test]
    fn terminal_reflows_text_attributes_and_links_when_width_returns() {
        let mut terminal = Terminal::new(4, 36);
        terminal.process(
            "BusyBox multi-call shell (ash)\r\n\x1b[31m\x1b]8;;https://example.test/\x07界 ссылка\x1b]8;;\x07\x1b[0m\r\n~ # "
                .as_bytes(),
        );
        let original = terminal.history(30);
        terminal.resize(4, 8);
        assert_eq!(terminal.history(30), original);
        assert!(terminal.parser.screen().scrollback_len() > 0);
        terminal.resize(4, 36);
        assert_eq!(terminal.history(30), original);
        let screen = terminal.parser.screen();
        let cell = screen.cell(1, 0).unwrap();
        assert_eq!(cell.contents(), "界");
        assert_eq!(cell.fgcolor(), vt100::Color::Idx(1));
        assert_eq!(cell.hyperlink(), Some("https://example.test/"));
        assert_eq!(screen.cursor_position(), (2, 4));
        terminal.process(b"ok");
        assert!(terminal.history(30).ends_with("~ # ok"));
    }

    #[test]
    fn terminal_reflows_existing_wraps_and_keeps_saved_cursor_and_history_anchor() {
        let mut terminal = Terminal::new(3, 10);
        terminal.process(b"earlier\r\nother\r\nabcdefghijklXY\r\nlast\x1b[2;3H\x1b7\x1b[3;5H");
        let original = terminal.history(30);
        terminal.scroll(2);
        assert!(terminal.parser.screen().contents().starts_with("earlier"));
        terminal.resize(4, 20);
        assert_eq!(terminal.history(30), original);
        assert!(terminal.parser.screen().contents().starts_with("earlier"));

        terminal.follow_output();
        terminal.process(b"\x1b8Z");
        assert!(terminal.history(30).contains("abcdefghijklZY\nlast"));
    }

    #[test]
    fn terminal_search_handles_modes_and_wraps_navigation() {
        let mut terminal = Terminal::new(4, 36);
        terminal.process("Кот котик КОТ\r\nкот [a] a".as_bytes());
        terminal.find("кот", false, true, false, 0);
        assert_eq!(terminal.find_status().count, 3);
        assert_eq!(terminal.find_status().index, 3);
        terminal.find("кот", false, true, false, -1);
        assert_eq!(terminal.selected(), "КОТ");
        terminal.find("кот", false, true, false, -1);
        assert_eq!(terminal.selected(), "Кот");
        terminal.find("кот", false, true, false, -1);
        assert_eq!(terminal.selected(), "кот");
        terminal.find("кот", false, true, false, 1);
        assert_eq!(terminal.selected(), "Кот");

        terminal.find("кот", true, false, false, 0);
        assert_eq!(terminal.find_status().count, 2);
        terminal.find("[a]", true, false, false, 0);
        assert_eq!(terminal.selected(), "[a]");
        terminal.find("[a]", true, false, true, 0);
        assert_eq!(terminal.find_status().count, 2);
        terminal.find("(", false, false, true, 0);
        assert!(terminal.find_status().invalid);
        assert!(terminal.selected().is_empty());
        terminal.find("", false, false, false, 0);
        assert!(!terminal.find_status().invalid);
        assert_eq!(terminal.find_status().count, 0);
    }

    #[test]
    fn terminal_search_spans_soft_wraps_and_refreshes_new_output() {
        let mut terminal = Terminal::new(4, 8);
        terminal.process("界 https://one\r\nhttps:\r\n//two".as_bytes());
        terminal.find("https://", false, false, false, 0);
        assert_eq!(terminal.find_status().count, 1);
        assert_eq!(terminal.selected(), "https://");
        let cells = terminal.frame();
        let accent = rgb(0xf0b43c);
        assert!(
            cells
                .iter()
                .any(|cell| cell.row == 0 && cell.background == accent)
        );
        assert!(
            cells
                .iter()
                .any(|cell| cell.row == 1 && cell.background == accent)
        );

        terminal.process(b"\r\nhttps://three");
        std::thread::sleep(std::time::Duration::from_millis(160));
        assert_eq!(terminal.find_status().count, 2);
        terminal.find("https://", false, false, false, 1);
        assert_eq!(terminal.find_status().index, 2);
        terminal.end_find();
        assert!(terminal.selected().is_empty());
        assert!(
            !terminal
                .frame()
                .iter()
                .any(|cell| cell.background == accent)
        );
    }

    #[test]
    fn terminal_search_counts_and_navigates_beyond_the_highlight_limit() {
        let mut terminal = Terminal::with_scrollback(4, 12, 1500);
        terminal.process("x\r\n".repeat(1100).as_bytes());
        terminal.find("x", false, false, false, 0);
        assert_eq!(terminal.find_status().count, 1100);
        assert_eq!(terminal.find_status().index, 1100);
        terminal.find("x", false, false, false, 1);
        assert_eq!(terminal.find_status().index, 1);
        assert_eq!(terminal.selected(), "x");
    }

    #[test]
    fn highlighting_preserves_program_colours_and_fullscreen_apps() {
        let mut terminal = Terminal::new(3, 60);
        terminal.highlighting = true;
        terminal.highlight_colors = [Color::from_rgb_u8(1, 2, 3); 6];
        terminal.process(b"ERROR \x1b[31mERROR\x1b[0m errorCount");
        let cells = terminal.frame();
        assert_eq!(cells[0].foreground, Color::from_rgb_u8(1, 2, 3));
        assert!(cells.iter().any(|c| c.text == "ERROR"
            && c.col == 6
            && c.foreground != Color::from_rgb_u8(1, 2, 3)));
        terminal.process(b"\x1b[?1049hERROR");
        assert!(
            terminal
                .frame()
                .iter()
                .all(|c| c.foreground != Color::from_rgb_u8(1, 2, 3))
        );
    }

    #[test]
    fn changing_theme_recolors_existing_ansi_output_and_preserves_truecolor() {
        let mut terminal = Terminal::new(4, 40);
        terminal.process(b"\x1b[31mred\x1b[38;2;17;34;51mfixed");
        let light = terminal.frame();
        terminal.set_theme(1);
        assert!(terminal.dirty);
        let dark = terminal.frame();
        assert_ne!(light[0].foreground, dark[0].foreground);
        assert_ne!(light[0].background, dark[0].background);
        assert_eq!(light[1].foreground, Color::from_rgb_u8(17, 34, 51));
        assert_eq!(light[1].foreground, dark[1].foreground);
        assert_eq!(terminal.parser.screen().contents(), "redfixed");
    }

    #[test]
    fn screen_tracks_escape_sequences_utf8_and_wide_cells() {
        let mut term = Terminal::new(4, 20);
        term.process(b"old\r\x1b[2K\x1b[38;2;20;40;60mnew");
        // Split UTF-8 over chunks, as a network connection can.
        let unicode = "Я界".as_bytes();
        term.process(&unicode[..1]);
        term.process(&unicode[1..]);
        let frame = term.frame();
        assert_eq!(term.parser.screen().contents(), "newЯ界");
        assert_eq!(frame[0].foreground, Color::from_rgb_u8(20, 40, 60));
        assert!(
            frame
                .iter()
                .any(|cell| cell.text == "界" && cell.col == 4 && cell.span == 2)
        );
        term.process(b"\x1b[?1049hother\x1b[?1049l");
        assert_eq!(term.parser.screen().contents(), "newЯ界");
    }

    #[test]
    fn answers_terminal_queries_even_when_split_between_chunks() {
        let mut term = Terminal::new(24, 80);
        term.process(b"\x1b[3;9H\x1b[");
        term.process(b"6n\x1b[5n\x1b[c");
        assert_eq!(term.replies(), b"\x1b[3;9R\x1b[0n\x1b[?1;2c");
        assert!(term.replies().is_empty());
    }

    #[test]
    fn paste_cannot_inject_an_escape_to_end_bracketing() {
        let mut term = Terminal::new(24, 80);
        assert_eq!(term.paste("a\r\nb\x03\x1b[201~"), b"a\rb[201~");
        term.process(b"\x1b[?2004h");
        assert_eq!(term.paste("a\nb"), b"\x1b[200~a\nb\x1b[201~");
    }

    #[test]
    fn navigation_respects_modes_and_modifiers() {
        use slint::platform::Key;
        let up = char::from(Key::UpArrow).to_string();
        assert_eq!(encode_key(&up, false, false, false, true), b"\x1bOA");
        assert_eq!(encode_key(&up, true, false, false, true), b"\x1b[1;5A");
        assert_eq!(encode_key("c", true, false, false, false), [3]);
        assert_eq!(encode_key("\n", false, false, false, false), b"\r");
        assert_eq!(encode_key("\x08", false, false, false, false), [127]);
    }

    #[test]
    fn scrollback_and_resize_keep_a_bounded_screen() {
        let mut term = Terminal::new(2, 10);
        term.process(b"one\r\ntwo\r\nthree");
        term.scroll(1);
        assert!(term.parser.screen().contents().contains("one"));
        term.follow_output();
        assert_eq!(term.parser.screen().scrollback(), 0);
        assert!(term.resize(3, 12));
        assert!(!term.resize(3, 12));
    }
}
