use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};

use crate::FindStatus;

const HIGHLIGHT_LIMIT: usize = 1000;
const REFRESH_INTERVAL: Duration = Duration::from_millis(150);

pub(super) type Point = (usize, u16);

#[derive(Clone, Copy)]
pub(super) struct Hit {
    pub start: Point,
    pub end: Point,
}

impl Hit {
    fn contains(self, point: Point) -> bool {
        self.start <= point && point < self.end
    }
}

#[derive(Default)]
pub(super) struct Search {
    pattern: Option<Regex>,
    whole_word: bool,
    pub status: FindStatus,
    pub active: Option<Hit>,
    highlights: Vec<Hit>,
    stale: bool,
    updated: Option<Instant>,
}

impl Search {
    pub fn set_query(&mut self, text: &str, case_sensitive: bool, whole_word: bool, regex: bool) {
        *self = Self::default();
        if text.is_empty() {
            return;
        }
        let expression = if regex {
            text.into()
        } else {
            regex::escape(text)
        };
        self.pattern = RegexBuilder::new(&expression)
            .case_insensitive(!case_sensitive)
            .build()
            .ok();
        self.status.invalid = self.pattern.is_none();
        self.whole_word = whole_word;
    }

    pub fn invalidate(&mut self) {
        self.stale = self.pattern.is_some();
    }

    pub fn refresh(&mut self, screen: &vt100::Screen) -> bool {
        if self.stale
            && self
                .updated
                .is_none_or(|last| last.elapsed() >= REFRESH_INTERVAL)
        {
            self.scan(screen, 0);
            return true;
        }
        false
    }

    pub fn scan(&mut self, screen: &vt100::Screen, direction: i32) {
        let Some(pattern) = &self.pattern else {
            return;
        };
        let origin = self.active.map(|hit| hit.start);
        let mut first = None;
        let mut last = None;
        let mut older = None;
        let mut newer = None;
        let mut current = None;
        let mut count = 0;
        self.highlights.clear();
        matching_cells(screen, pattern, self.whole_word, |hit| {
            count += 1;
            let entry = (count, hit);
            first.get_or_insert(entry);
            last = Some(entry);
            if self.highlights.len() < HIGHLIGHT_LIMIT {
                self.highlights.push(hit);
            }
            if let Some(origin) = origin {
                match hit.start.cmp(&origin) {
                    std::cmp::Ordering::Less => older = Some(entry),
                    std::cmp::Ordering::Equal => current = Some(entry),
                    std::cmp::Ordering::Greater => {
                        newer.get_or_insert(entry);
                    }
                }
            }
        });
        let chosen = match direction {
            -1 => older.or(last),
            1 if origin.is_some() => newer.or(first),
            _ => current.or(older).or(last),
        };
        self.active = chosen.map(|(_, hit)| hit);
        self.status.index = chosen.map_or(0, |(index, _)| index);
        self.status.count = count;
        self.stale = false;
        self.updated = Some(Instant::now());
    }

    pub fn highlight(&self, point: Point) -> Option<bool> {
        if self.stale {
            return None;
        }
        if self.active.is_some_and(|hit| hit.contains(point)) {
            return Some(true);
        }
        let index = self.highlights.partition_point(|hit| hit.end <= point);
        self.highlights
            .get(index)
            .filter(|hit| hit.contains(point))
            .map(|_| false)
    }

    pub fn visible_active(&self) -> Option<Hit> {
        self.active.filter(|_| !self.stale)
    }
}

fn matching_cells(
    screen: &vt100::Screen,
    pattern: &Regex,
    whole_word: bool,
    mut found: impl FnMut(Hit),
) {
    let mut text = String::new();
    let mut positions = Vec::new();
    let mut rows = screen.buffer_rows().enumerate().peekable();
    while let Some((row, (wrapped, cells))) = rows.next() {
        for (col, cell) in (0u16..).zip(cells) {
            if cell.is_wide_continuation() {
                continue;
            }
            let contents = cell.contents();
            let width = if cell.is_wide() { 2 } else { 1 };
            positions.push((text.len(), (row, col), width));
            if contents.is_empty() {
                text.push(' ');
            } else {
                text.push_str(contents);
            }
        }
        if wrapped && rows.peek().is_some() {
            continue;
        }

        for hit in pattern.find_iter(&text) {
            if hit.is_empty() || whole_word && !word_boundaries(&text, hit.start(), hit.end()) {
                continue;
            }
            let first = positions.partition_point(|&(byte, _, _)| byte <= hit.start()) - 1;
            let last = positions.partition_point(|&(byte, _, _)| byte < hit.end()) - 1;
            let (_, (end_row, end_col), width) = positions[last];
            found(Hit {
                start: positions[first].1,
                end: (end_row, end_col + width),
            });
        }
        text.clear();
        positions.clear();
    }
}

fn word_boundaries(text: &str, start: usize, end: usize) -> bool {
    let word = |character: char| character.is_alphanumeric() || character == '_';
    !text[..start].chars().next_back().is_some_and(word)
        && !text[end..].chars().next().is_some_and(word)
}
