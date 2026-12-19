//! Passive, bounded stream matching for device-associated plugin declarations.
//! Input is already-captured RX data; this module never performs serial I/O.
use crate::ansi::Decoder;
use regex::RegexSetBuilder;

pub const MAX_WINDOW: usize = 16 * 1024;
const REGEX_SIZE: usize = 128 * 1024;
const DFA_SIZE: usize = 512 * 1024;

/// Compile case-insensitive patterns over a bounded rolling text window.
pub struct TextMatcher {
    set: regex::RegexSet,
    matched: bool,
}
impl TextMatcher {
    pub fn compile(patterns: &[String]) -> Result<Self, String> {
        let mut builder = RegexSetBuilder::new(patterns);
        builder
            .case_insensitive(true)
            .multi_line(true)
            .size_limit(REGEX_SIZE)
            .dfa_size_limit(DFA_SIZE);
        Ok(Self {
            set: builder
                .build()
                .map_err(|error| format!("设备匹配表达式无效：{error}"))?,
            matched: false,
        })
    }
    /// Returns true only on the transition to matched.
    pub fn feed(&mut self, window: &str) -> bool {
        if self.matched {
            return false;
        }
        if self.set.is_match(window) {
            self.matched = true;
            true
        } else {
            false
        }
    }
    pub fn matched(&self) -> bool {
        self.matched
    }
    pub fn reset(&mut self) {
        self.matched = false;
    }
}

/// Incrementally decode ANSI/UTF-8 fragments into a rolling match window.
#[derive(Default)]
pub struct Watcher {
    decoder: Decoder,
    window: String,
}
impl Watcher {
    pub fn reset(&mut self) {
        self.decoder = Decoder::default();
        self.window.clear();
    }
    pub fn feed(&mut self, bytes: &[u8], ansi: bool) -> &str {
        let (text, _) = self.decoder.feed(bytes, ansi);
        self.window.push_str(&text);
        if self.window.len() > MAX_WINDOW {
            let mut cut = self.window.len() - MAX_WINDOW;
            while !self.window.is_char_boundary(cut) {
                cut += 1;
            }
            self.window.drain(..cut);
        }
        &self.window
    }
    pub fn text(&self) -> &str {
        &self.window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_across_reads_ansi_and_utf8_fragments() {
        let mut watcher = Watcher::default();
        let mut matcher = TextMatcher::compile(&[r"ESP-ROM:esp32s3".into()]).unwrap();
        for bytes in [
            b"\x1b[32mboo".as_slice(),
            b"t: ".as_slice(),
            b"\xe4\xb9".as_slice(),
            b"\xa6ESP-".as_slice(),
        ] {
            assert!(!matcher.feed(watcher.feed(bytes, true)));
        }
        assert!(!matcher.feed(watcher.feed(b"ROM:ESP32".as_slice(), true)));
        assert!(!matcher.matched());
        assert!(matcher.feed(watcher.feed(b"S3 ready\xe6\x96\x87".as_slice(), true)));
        assert!(!matcher.feed(watcher.feed(b"ESP-ROM:esp32s3", true)));
        assert!(watcher.text().contains("书ESP-ROM:ESP32S3 ready文"));
    }

    #[test]
    fn multiline_anchor_and_reset_are_predictable() {
        let mut watcher = Watcher::default();
        let mut matcher = TextMatcher::compile(&[r"^rst:0x1".into()]).unwrap();
        assert!(!matcher.feed(watcher.feed(b"old line\nboot", true)));
        assert!(matcher.feed(watcher.feed(b"\nrSt:0x1 reason", true)));
        matcher.reset();
        assert!(!matcher.matched());
        assert!(matcher.feed(watcher.feed(b"\nRST:0X1", true)));
        watcher.reset();
        let mut next = TextMatcher::compile(&[r"^rst:0x1".into()]).unwrap();
        assert!(!next.feed(watcher.feed(b"still", true)));
    }

    #[test]
    fn window_is_bounded_and_rejects_bad_patterns() {
        let mut watcher = Watcher::default();
        watcher.feed(b"ESP-ROM:esp32", true);
        let padding = vec![b'a'; MAX_WINDOW + 32];
        watcher.feed(&padding, true);
        assert_eq!(watcher.text().len(), MAX_WINDOW);
        let mut fresh = TextMatcher::compile(&[r"ESP-ROM:esp32".into()]).unwrap();
        assert!(!fresh.feed(watcher.text()));
        assert!(fresh.feed(watcher.feed(b" ESP-ROM:esp32", true)));
        assert!(TextMatcher::compile(&["[unterminated".into()]).is_err());
    }
}
