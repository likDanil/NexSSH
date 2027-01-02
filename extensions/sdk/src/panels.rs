use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Dialog,
    Notice,
    MenuItem,
    Popup,
    Title,
    Sidebar,
    Home,
    Pane,
    Status,
    Body,
    Terminal,
    Files,
    Storage,
    Commands,
    Settings,
    SettingsNav,
    SettingsPage,
    Setting,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Before,
    After,
    Replace,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Ssh(String),
    HttpsGet(String),
    HttpsPost(String, String),
    ReadFile,
    SaveFile(String),
}
impl Request {
    pub fn permission(&self) -> &'static str {
        match self {
            Self::Ssh(_) => "ssh",
            Self::HttpsGet(_) | Self::HttpsPost(..) => "https",
            Self::ReadFile => "read_file",
            Self::SaveFile(_) => "save_file",
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct AppContext {
    pub active_tab: Option<usize>,
    pub session: Option<String>,
    pub sidebar: bool,
    pub compact: bool,
    pub status_bar: bool,
    pub font_size: f32,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub light: bool,
    #[serde(default)]
    pub settings_page: Option<usize>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub dialog: Option<String>,
    /// Current SSH profile, only for the opted-in owner with data permission.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub server_profile: Option<serde_json::Value>,
    #[serde(default)]
    pub files_open: bool,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Event {
    #[serde(default)]
    pub app: AppContext,
    pub action: String,
    pub input: String,
    pub state: String,
    pub timestamp: i64,
    pub english: bool,
    pub tabs: usize,
    pub remote: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Left,
    Right,
    Bottom,
    Workspace,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Native {
    Sidebar,
    Compact,
    Status,
    Settings,
    Quick,
    Shell,
    Activity,
    Tabs,
    NextTab,
    PreviousTab,
    ZoomIn,
    ZoomOut,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Block {
    Ui(Box<crate::Ui>),
    Invoke(String),
    OpenDialog(String),
    Mount(Slot, Placement, Vec<Block>),
    Request(Request),
    Heading(String),
    Text(String),
    Metric(String, String),
    Progress(u8),
    Button(String, String),
    Input(String),
    Action(Native),
    Divider,
    Row(Vec<Block>),
    Column(Vec<Block>),
}
#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub blocks: Vec<Block>,
    pub state: String,
}

#[doc(hidden)]
pub fn respond(bytes: &[u8], handler: fn(Event) -> View) -> i64 {
    let event = serde_json::from_slice(bytes).unwrap();
    let output = serde_json::to_vec(&handler(event)).unwrap().leak();
    ((output.len() as i64) << 32) | output.as_ptr() as u32 as i64
}

#[doc(hidden)]
pub fn stable_response(input: &[u8], output: &mut [u8], handler: fn(Event) -> View) -> usize {
    let Ok(event) = serde_json::from_slice(input) else {
        return 0;
    };
    let Ok(bytes) = serde_json::to_vec(&handler(event)) else {
        return 0;
    };
    if bytes.len() > output.len() {
        return 0;
    }
    output[..bytes.len()].copy_from_slice(&bytes);
    bytes.len()
}

/// Stable 1: a synchronous C entry point using caller-owned UTF-8 JSON buffers.
#[macro_export]
macro_rules! stable_extension {
    ($handler:path) => {
        /// # Safety
        /// The host must supply live, non-overlapping input and output buffers.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn nexssh_stable_v1(
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
        ) -> usize {
            if input.is_null() || output.is_null() || len > 65536 || capacity > 32768 {
                return 0;
            }
            std::panic::catch_unwind(|| {
                let request = unsafe { std::slice::from_raw_parts(input, len) };
                let response = unsafe { std::slice::from_raw_parts_mut(output, capacity) };
                $crate::stable_response(request, response, $handler)
            })
            .unwrap_or(0)
        }
    };
}

/// One invocation per instance. The host writes the event into guest-owned memory.
#[macro_export]
macro_rules! panel {
    ($handler:path) => {
        static REQUEST: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
        #[unsafe(no_mangle)]
        pub extern "C" fn nexssh_buffer(size: i32) -> i32 {
            let mut bytes = REQUEST.lock().unwrap();
            bytes.resize(size as usize, 0);
            bytes.as_mut_ptr() as i32
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn nexssh_view() -> i64 {
            $crate::respond(&REQUEST.lock().unwrap(), $handler)
        }
    };
}
