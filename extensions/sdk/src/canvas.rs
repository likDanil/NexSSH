//! Stable 1 immediate drawing. Only plain C values and call-scoped buffers cross the ABI.
use std::marker::PhantomData;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Run {
    pub row: i32,
    pub column: i32,
    pub span: i32,
    pub shape: i32,
    pub foreground: u32,
    pub background: u32,
    /// Bit 0 bold, bit 1 underline.
    pub flags: u32,
}

#[doc(hidden)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Op {
    pub kind: u32,
    pub x: f32,
    pub y: f32,
    pub a: f32,
    pub b: f32,
    pub size: f32,
    pub color: u32,
    pub aux: u32,
    pub index: u32,
}

#[doc(hidden)]
#[repr(C)]
pub struct RawFrame {
    pub bytes: u32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub time_ms: u64,
    pub cell_width: f32,
    pub cell_height: f32,
    pub cursor_row: i32,
    pub cursor_column: i32,
    pub id: *const u8,
    pub id_len: usize,
    pub data: *const u8,
    pub data_len: usize,
    pub runs: *const Run,
    pub run_count: usize,
    pub ops: *mut Op,
    pub capacity: usize,
    pub strings: *mut u8,
    pub string_capacity: usize,
    pub session: u64,
    pub focused: u32,
}
pub type PaintEntry = unsafe extern "C" fn(*const RawFrame) -> usize;

pub struct Canvas<'a> {
    raw: &'a RawFrame,
    written: usize,
    used: usize,
    failed: bool,
    exclusive: PhantomData<&'a mut [Op]>,
}
impl<'a> Canvas<'a> {
    pub fn width(&self) -> f32 {
        self.raw.width
    }
    pub fn height(&self) -> f32 {
        self.raw.height
    }
    pub fn scale(&self) -> f32 {
        self.raw.scale
    }
    pub fn time_ms(&self) -> u64 {
        self.raw.time_ms
    }
    pub fn focused(&self) -> bool {
        self.raw.focused != 0
    }
    pub fn session(&self) -> u64 {
        self.raw.session
    }
    pub fn cell_size(&self) -> (f32, f32) {
        (self.raw.cell_width, self.raw.cell_height)
    }
    pub fn cursor(&self) -> Option<(i32, i32)> {
        (self.raw.cursor_row >= 0).then_some((self.raw.cursor_row, self.raw.cursor_column))
    }
    pub fn id(&self) -> &'a str {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(self.raw.id, self.raw.id_len) })
            .unwrap_or_default()
    }
    pub fn data(&self) -> &'a str {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(self.raw.data, self.raw.data_len) })
            .unwrap_or_default()
    }
    pub fn runs(&self) -> &'a [Run] {
        unsafe { std::slice::from_raw_parts(self.raw.runs, self.raw.run_count) }
    }
    fn push(&mut self, op: Op) {
        if self.written >= self.raw.capacity {
            self.failed = true;
            return;
        }
        unsafe {
            self.raw.ops.add(self.written).write(op);
        }
        self.written += 1;
    }
    /// Colors use 0xRRGGBBAA, coordinates are local logical pixels.
    pub fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, radius: f32, rgba: u32) {
        self.push(Op {
            kind: 1,
            x,
            y,
            a: width,
            b: height,
            size: radius,
            color: rgba,
            ..Op::default()
        });
    }
    pub fn line(&mut self, x: f32, y: f32, to_x: f32, to_y: f32, width: f32, rgba: u32) {
        self.push(Op {
            kind: 2,
            x,
            y,
            a: to_x,
            b: to_y,
            size: width,
            color: rgba,
            ..Op::default()
        });
    }
    pub fn text(&mut self, x: f32, y: f32, label: &str, size: f32, rgba: u32) {
        if label.len() > self.raw.string_capacity - self.used {
            self.failed = true;
            return;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(
                label.as_ptr(),
                self.raw.strings.add(self.used),
                label.len(),
            );
        }
        self.push(Op {
            kind: 3,
            x,
            y,
            size,
            color: rgba,
            index: self.used as u32,
            aux: label.len() as u32,
            ..Op::default()
        });
        self.used += label.len();
    }
    /// Ask the host to paint one original terminal run at x/y, with RGB colors.
    pub fn run(&mut self, index: usize, x: f32, y: f32, fg: u32, bg: u32) {
        if index >= self.raw.run_count {
            self.failed = true;
            return;
        }
        self.push(Op {
            kind: 4,
            x,
            y,
            index: index as u32,
            color: fg,
            aux: bg,
            ..Op::default()
        });
    }
    pub fn next_frame(&mut self) {
        self.push(Op {
            kind: 5,
            ..Op::default()
        });
    }
}

#[doc(hidden)]
/// # Safety
/// The host must supply a live frame, non-null call-scoped input slices and exclusive
/// non-overlapping writable output buffers sized according to the header.
pub unsafe fn paint_frame(raw: *const RawFrame, draw: fn(&mut Canvas<'_>)) -> usize {
    if raw.is_null() || unsafe { raw.cast::<u32>().read() } < std::mem::size_of::<RawFrame>() as u32
    {
        return 0;
    }
    let mut surface = Canvas {
        raw: unsafe { &*raw },
        written: 0,
        used: 0,
        failed: false,
        exclusive: PhantomData,
    };
    draw(&mut surface);
    if surface.failed { 0 } else { surface.written }
}

#[macro_export]
macro_rules! stable_canvas {
    ($handler:path) => {
        /// # Safety
        /// Only call with a live Stable 1 frame and exclusive output buffers.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn nexssh_paint_v1(raw: *const $crate::canvas::RawFrame) -> usize {
            std::panic::catch_unwind(|| unsafe { $crate::canvas::paint_frame(raw, $handler) })
                .unwrap_or(0)
        }
    };
}
