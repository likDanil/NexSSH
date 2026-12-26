//! Bounded, ephemeral command output. No path, token or password is stored on disk.
use base64::Engine as _;
use nexssh_core::{SessionId, exec::ExecStream};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const PER_COMMAND: usize = 4 * 1024 * 1024;
const TOTAL: usize = 16 * 1024 * 1024;
const LIFETIME: Duration = Duration::from_secs(15 * 60);
const PAGE: usize = 32768;

#[derive(Default)]
pub(super) struct Cache(VecDeque<Item>);
pub(super) struct Item {
    id: u64,
    ticket: String,
    owner: String,
    pub tab: SessionId,
    pub server: String,
    pub local: Option<u64>,
    touched: Instant,
    bytes: [Zeroizing<Vec<u8>>; 2],
    totals: [usize; 2],
    lines: [usize; 2],
    ends_newline: [bool; 2],
    ready: bool,
}
impl Item {
    fn size(&self) -> usize {
        self.bytes[0].len() + self.bytes[1].len()
    }
    fn clipped(&self) -> bool {
        (0..2).any(|i| self.bytes[i].len() < self.totals[i])
    }
    pub fn page(&self, args: &Value) -> Result<String, String> {
        let i = match args
            .get("stream")
            .and_then(Value::as_str)
            .unwrap_or("stdout")
        {
            "stdout" => 0,
            "stderr" => 1,
            _ => return Err("Expected stdout or stderr.".into()),
        };
        let data = &self.bytes[i];
        let offset = match args.get("offset") {
            None => 0,
            Some(n) => n
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("Invalid offset.")?,
        };
        if offset > data.len() {
            return Err("Offset exceeds saved output.".into());
        }
        let limit = args["limit"]
            .as_u64()
            .unwrap_or(PAGE as u64)
            .clamp(4, PAGE as u64) as usize;
        let mut end = (offset + limit).min(data.len());
        let binary = args["encoding"] == "base64";
        if !binary && end < data.len() {
            // Don't split a UTF-8 scalar across pages. For arbitrary bytes request base64.
            for _ in 0..3 {
                if end <= offset + 1 || data[end] & 0xc0 != 0x80 {
                    break;
                }
                end -= 1;
            }
        }
        let bytes = &data[offset..end];
        let text = if binary {
            base64::engine::general_purpose::STANDARD.encode(bytes)
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        };
        Ok(json!({"stream":if i==0{"stdout"}else{"stderr"},"offset":offset,"next_offset":(end<data.len()).then_some(end),
            "stored_bytes":data.len(),"total_bytes":self.totals[i],"truncated":data.len()<self.totals[i],
            "encoding":if binary{"base64"}else{"utf8"},"data":text}).to_string())
    }
}
impl Cache {
    pub fn expire(&mut self) {
        self.0.retain(|v| v.touched.elapsed() < LIFETIME);
    }
    pub fn close(&mut self, id: u64) {
        self.0.retain(|v| v.tab != id)
    }
    pub fn forget(&mut self, server: &str) {
        self.0.retain(|v| v.server != server)
    }
    pub fn clear(&mut self) {
        self.0.clear()
    }
    pub fn open(&mut self, id: u64, owner: &str, tab: u64, server: &str, local: Option<u64>) {
        self.expire();
        if self.0.len() >= 64 {
            self.0.pop_front();
        }
        self.0.push_back(Item {
            id,
            owner: owner.into(),
            server: server.into(),
            tab,
            local,
            touched: Instant::now(),
            ticket: super::new_token()[..32].to_owned(),
            bytes: Default::default(),
            totals: [0; 2],
            lines: [0; 2],
            ends_newline: [false; 2],
            ready: false,
        });
    }
    pub fn push(&mut self, id: u64, stream: ExecStream, bytes: &[u8]) {
        let Some(v) = self.0.iter_mut().rev().find(|v| v.id == id && !v.ready) else {
            return;
        };
        let count = bytes.len().min(PER_COMMAND - v.size());
        let i = match stream {
            ExecStream::Stdout => 0,
            ExecStream::Stderr => 1,
        };
        v.touched = Instant::now();
        v.totals[i] = v.totals[i].saturating_add(bytes.len());
        v.lines[i] += bytes.iter().filter(|&&b| b == b'\n').count();
        if let Some(b) = bytes.last() {
            v.ends_newline[i] = *b == b'\n'
        }
        if count == 0 {
            return;
        }
        v.bytes[i].extend_from_slice(&bytes[..count]);
        while self.0.iter().map(Item::size).sum::<usize>() > TOTAL {
            let Some(i) = self.0.iter().position(|v| v.id != id) else {
                break;
            };
            self.0.remove(i);
        }
    }
    pub fn finish(&mut self, id: u64, text: &mut String) {
        if let Some(v) = self.0.iter_mut().find(|v| v.id == id) {
            v.ready = true;
            v.touched = Instant::now();
            if v.totals.iter().any(|&n| n > PAGE) {
                use std::fmt::Write as _;
                let _ = write!(
                    text,
                    "\n\nRead with read_command_output, output_id={}, stream=stdout or stderr, offset=0 then next_offset until null. Stored stdout {}/{} bytes, stderr {}/{} bytes. Expires in 15 min or on tab close.{}",
                    v.ticket,
                    v.bytes[0].len(),
                    v.totals[0],
                    v.bytes[1].len(),
                    v.totals[1],
                    if v.clipped() {
                        " Storage limit reached."
                    } else {
                        ""
                    }
                );
            }
        }
    }
    pub fn get(&self, owner: &str, ticket: &str) -> Option<&Item> {
        self.0.iter().find(|v| {
            v.ready && v.ticket == ticket && v.owner == owner && v.touched.elapsed() < LIFETIME
        })
    }
    pub fn summary(&self, id: u64) -> Option<(usize, usize, bool)> {
        let v = self.0.iter().rev().find(|v| v.id == id)?;
        Some((
            v.totals.iter().sum(),
            (0..2)
                .map(|i| v.lines[i] + usize::from(v.totals[i] > 0 && !v.ends_newline[i]))
                .sum(),
            v.clipped(),
        ))
    }
    pub fn for_panel(&self, id: u64, search: bool) -> Option<[Vec<u8>; 2]> {
        let v = self
            .0
            .iter()
            .find(|v| v.id == id && v.ready && v.totals.iter().any(|&n| n > PAGE))?;
        // Render only a bounded tail. A search takes a single snapshot of all saved data.
        let tail = |i: usize| {
            let b = &v.bytes[i];
            let mut start = if search {
                0
            } else {
                b.len()
                    .saturating_sub(96 * 1024 - v.bytes[1 - i].len().min(48 * 1024))
            };
            if start != 0 {
                while start < b.len() && b[start] & 0xc0 == 0x80 {
                    start += 1;
                }
            }
            b[start..].to_vec()
        };
        Some([tail(0), tail(1)])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_all_parts_and_expire() {
        let mut cache = Cache::default();
        let data = (1..=2000)
            .map(|i| format!("Строка {i:04} ✓ привет\n"))
            .collect::<String>();
        cache.open(1, "a", 7, "test", None);
        for b in data.as_bytes().chunks(53) {
            cache.push(1, ExecStream::Stdout, b)
        }
        cache.push(1, ExecStream::Stderr, b"err");
        cache.finish(1, &mut String::new());
        let key = cache.0[0].ticket.clone();
        assert!(cache.get("b", &key).is_none());
        let item = cache.get("a", &key).unwrap();
        let mut result = String::new();
        let mut offset = 0;
        loop {
            let page: Value =
                serde_json::from_str(&item.page(&json!({"offset":offset,"limit":127})).unwrap())
                    .unwrap();
            result += page["data"].as_str().unwrap();
            if let Some(n) = page["next_offset"].as_u64() {
                offset = n
            } else {
                break;
            }
        }
        assert_eq!(data, result);
        assert!(
            item.page(&json!({"stream":"stderr"}))
                .unwrap()
                .contains("err")
        );
        assert!(item.page(&json!({"offset":9999999})).is_err());
        assert_eq!(cache.summary(1), Some((data.len() + 3, 2001, false)));
        cache.0[0].touched -= LIFETIME;
        cache.expire();
        assert!(cache.0.is_empty());
    }
    #[test]
    fn total_budget_and_tab_cleanup() {
        let mut cache = Cache::default();
        let bytes = vec![b'x'; PER_COMMAND + 1];
        for i in 1..=5 {
            cache.open(i, "a", i, "demo", None);
            cache.push(i, ExecStream::Stdout, &bytes);
            cache.finish(i, &mut String::new());
        }
        assert_eq!(cache.0.len(), 4);
        assert_eq!(cache.0.front().unwrap().id, 2);
        assert!(cache.summary(5).unwrap().2);
        cache.close(5);
        assert!(cache.summary(5).is_none());
        cache.forget("demo");
        assert!(cache.0.is_empty());
    }
}
