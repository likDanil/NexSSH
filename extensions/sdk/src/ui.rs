//! Portable layout tree. No GPUI or host types cross the DLL boundary.
use serde::{Deserialize, Serialize};

fn empty<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

// Omit defaults to keep the wire representation compact even for large layouts.
macro_rules! properties {
    ($($name:ident:$ty:ty),* $(,)?) => {
        #[derive(Default, Debug, PartialEq, Serialize,Deserialize)]
        #[serde(default,deny_unknown_fields)]
        pub struct Ui {
            $(#[serde(skip_serializing_if="empty")] pub $name:$ty,)*
        }
    }
}

properties! {
    dialog:String, position:String, field:String, initial:String, required:bool,
    children:Vec<Ui>, row:bool, grow:bool, center:bool, between:bool,
    scroll:bool, clip:bool, shadow:bool, absolute:bool,
    x:i16, y:i16, width:u16, height:u16, width_pct:u8, height_pct:u8,
    gap:u16, pad:u16, px:u16, py:u16, radius:u16, size:u16, bold:bool,
    background:String, gradient:String, angle:u16, border:String, color:String,
    keys: Vec<String>, canvas_id:String, canvas_data:String, interactive:bool, paint_terminal:bool,
    palette:Vec<u32>, cursor:String, on_hover:String,
    frames:Vec<[i16;3]>, duration_ms:u16, looping:bool,
    hover:String, opacity:Option<u8>, fade_ms:u16,
    text:String, icon:String, widget:String, click:String, target:String,
    repeat:String, columns:u8, cell_width:u16, when:String, min_width:u16, max_width:u16,
    page:Option<usize>, terminal_only:bool, pulse_ms:u16, slide_px:i16,
    home_only:bool, no_tabs:bool, full_bleed:bool,
    paths:Vec<Vec<u8>>, stroke:u8, vector:String,
}

impl Ui {
    pub fn from_json(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value(value)
    }
    pub fn block(self) -> crate::Block {
        crate::Block::Ui(Box::new(self))
    }
    pub fn mount(self, slot: crate::Slot) -> crate::Block {
        crate::Block::Mount(slot, crate::Placement::Replace, vec![self.block()])
    }
    pub fn contains_widget(&self, name: &str) -> bool {
        self.widget == name || self.children.iter().any(|c| c.contains_widget(name))
    }
    pub fn has_click(&self, action: &str) -> bool {
        self.click == action || self.children.iter().any(|c| c.has_click(action))
    }
}
