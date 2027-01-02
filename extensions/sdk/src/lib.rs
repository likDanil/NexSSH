#![cfg_attr(not(feature = "panels"), no_std)]
#[cfg(feature = "panels")]
mod panels;
#[cfg(feature = "panels")]
pub use panels::*;
#[cfg(feature="panels")]
mod ui;
#[cfg(feature="panels")]
pub mod canvas;
#[cfg(feature="panels")]
pub use ui::*;
#[cfg(feature="panels")]
pub use serde_json::{json, Value};
/// Exports a command taking Unix seconds and returning a borrowed UTF-8 string.
/// The host copies the response before destroying this instance.
#[macro_export]
macro_rules! command {
    ($handler:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn nexssh_run(timestamp: i64) -> i64 {
            let text: &'static str = $handler(timestamp);
            ((text.len() as i64) << 32) | (text.as_ptr() as u32 as i64)
        }
    };
}
