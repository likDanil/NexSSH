use alloc::{string::String, sync::Arc};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

const CONTENT_BYTES: usize = 22;
// One UTF-8 scalar and most combining sequences fit alongside the flags,
// attributes and a single optional pointer in a 24-byte cell on 64-bit.
const INLINE_BYTES: usize = 6;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellExtra {
    hyperlink: Option<Arc<String>>,
    contents: [u8; CONTENT_BYTES],
}

impl CellExtra {
    pub(crate) fn link(uri: String) -> Arc<Self> {
        Arc::new(Self {
            hyperlink: Some(Arc::new(uri)),
            ..Self::default()
        })
    }
}

const IS_WIDE: u8 = 0b1000_0000;
const IS_WIDE_CONTINUATION: u8 = 0b0100_0000;
const LEN_BITS: u8 = 0b0001_1111;

/// Represents a single terminal cell.
#[derive(Clone, Debug, Eq)]
pub struct Cell {
    contents: [u8; INLINE_BYTES],
    len: u8,
    attrs: crate::attrs::Attrs,
    pub(crate) extra: Option<Arc<CellExtra>>,
}

impl PartialEq<Self> for Cell {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        if self.attrs != other.attrs {
            return false;
        }
        self.bytes() == other.bytes() && self.hyperlink() == other.hyperlink()
    }
}

impl Cell {
    pub(crate) const DEFAULT: Self = Self::new();

    pub(crate) const fn new() -> Self {
        Self {
            contents: [0; INLINE_BYTES],
            len: 0,
            attrs: crate::attrs::Attrs::new(),
            extra: None,
        }
    }

    fn len(&self) -> usize {
        usize::from(self.len & LEN_BITS)
    }

    fn bytes(&self) -> &[u8] {
        let len = self.len();
        if len <= INLINE_BYTES {
            &self.contents[..len]
        } else {
            &self.extra.as_ref().unwrap().contents[..len]
        }
    }

    pub(crate) fn set(&mut self, c: char, a: crate::attrs::Attrs) {
        self.len = 0;
        self.append_char(0, c);
        // if we're setting a single character, we can just look at that one
        // character to determine the cell width
        self.set_wide(c.width().unwrap_or(1) > 1);
        self.attrs = a;
        self.extra = None;
    }

    pub(crate) fn append(&mut self, c: char) {
        let len = self.len();
        if len >= CONTENT_BYTES - 4 {
            return;
        }
        if len == 0 {
            self.contents[0] = b' ';
            self.len += 1;
        }

        // we already checked that we have space for another codepoint
        self.append_char(self.len(), c);
    }

    pub(crate) fn with_attrs(&self, attrs: crate::attrs::Attrs) -> Self {
        Self {
            attrs,
            ..self.clone()
        }
    }

    // Keep the entire sequence contiguous for contents(). Link metadata can
    // be shared by many cells, so detach only when writing a long sequence.
    fn append_char(&mut self, start: usize, c: char) {
        if start + c.len_utf8() <= INLINE_BYTES {
            c.encode_utf8(&mut self.contents[start..]);
        } else {
            let extra = Arc::make_mut(self.extra.get_or_insert_default());
            if start <= INLINE_BYTES {
                extra.contents[..start]
                    .copy_from_slice(&self.contents[..start]);
            }
            c.encode_utf8(&mut extra.contents[start..]);
        }
        self.len += u8::try_from(c.len_utf8()).unwrap();
        // if we're appending characters, we have to account for emoji
        // presentation being requested, which can turn a base character that
        // is otherwise considered to be narrow into a wide character
        if c == '\u{FE0F}' {
            self.set_wide(self.contents().width() > 1);
        }
    }

    pub(crate) fn clear(&mut self, attrs: crate::attrs::Attrs) {
        self.len = 0;
        self.attrs = attrs;
        self.extra = None;
    }

    /// Returns the hyperlink assigned when this cell was drawn.
    #[must_use]
    pub fn hyperlink(&self) -> Option<&str> {
        self.extra
            .as_ref()?
            .hyperlink
            .as_deref()
            .map(String::as_str)
    }

    /// Returns the text contents of the cell.
    ///
    /// Can include multiple unicode characters if combining characters are
    /// used, but will contain at most one character with a non-zero character
    /// width.
    // Since contents has been constructed by appending chars encoded as UTF-8 it will be valid UTF-8
    #[allow(clippy::missing_panics_doc)]
    #[must_use]
    pub fn contents(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap()
    }

    /// Returns whether the cell contains any text data.
    #[must_use]
    pub fn has_contents(&self) -> bool {
        self.len() > 0
    }

    /// Returns whether the text data in the cell represents a wide character.
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.len & IS_WIDE != 0
    }

    /// Returns whether the cell contains the second half of a wide character
    /// (in other words, whether the previous cell in the row contains a wide
    /// character)
    #[must_use]
    pub fn is_wide_continuation(&self) -> bool {
        self.len & IS_WIDE_CONTINUATION != 0
    }

    fn set_wide(&mut self, wide: bool) {
        if wide {
            self.len |= IS_WIDE;
        } else {
            self.len &= !IS_WIDE;
        }
    }

    pub(crate) fn set_wide_continuation(&mut self, wide: bool) {
        if wide {
            self.len |= IS_WIDE_CONTINUATION;
        } else {
            self.len &= !IS_WIDE_CONTINUATION;
        }
    }

    pub(crate) fn attrs(&self) -> &crate::attrs::Attrs {
        &self.attrs
    }

    /// Returns the foreground color of the cell.
    #[must_use]
    pub fn fgcolor(&self) -> crate::Color {
        self.attrs.fgcolor
    }

    /// Returns the background color of the cell.
    #[must_use]
    pub fn bgcolor(&self) -> crate::Color {
        self.attrs.bgcolor
    }

    /// Returns whether the cell should be rendered with the bold text
    /// attribute.
    #[must_use]
    pub fn bold(&self) -> bool {
        self.attrs.bold()
    }

    /// Returns whether the cell should be rendered with the dim text
    /// attribute.
    #[must_use]
    pub fn dim(&self) -> bool {
        self.attrs.dim()
    }

    /// Returns whether the cell should be rendered with the italic text
    /// attribute.
    #[must_use]
    pub fn italic(&self) -> bool {
        self.attrs.italic()
    }

    /// Returns whether the cell should be rendered with the underlined text
    /// attribute.
    #[must_use]
    pub fn underline(&self) -> bool {
        self.attrs.underline()
    }

    /// Returns whether the cell should be rendered with the inverse text
    /// attribute.
    #[must_use]
    pub fn inverse(&self) -> bool {
        self.attrs.inverse()
    }
}
