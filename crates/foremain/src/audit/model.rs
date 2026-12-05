//! The event stream one reader builds per session (design 35.2). It lives in
//! memory only; the shell command text is kept for hashing, classing and the
//! guard check, and never reaches any output.

#![allow(clippy::cast_precision_loss)]

/// One model call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelCall {
    /// Unix seconds.
    pub ts: i64,
    /// The model id as the harness recorded it.
    pub model: String,
    /// The harness records token counts for this call.
    pub has_tokens: bool,
    /// Input tokens not read from or written to the cache.
    pub input: u64,
    /// Tokens written to the cache.
    pub cache_write: u64,
    /// Tokens read from the cache.
    pub cache_read: u64,
    /// Output tokens, reasoning included.
    pub output: u64,
    /// Activity class of the call's first tool use (design 24.4), if known.
    pub activity: Option<&'static str>,
}

impl ModelCall {
    /// All input of the call: its context.
    pub fn context(&self) -> u64 {
        self.input + self.cache_write + self.cache_read
    }

    /// The input side weighted by relative price, in input-token
    /// equivalents: cache write 1.25, cache read 0.1 (the weights of
    /// `foremain usage`, design 24).
    pub fn weighted_input(&self) -> f64 {
        self.input as f64 + self.cache_write as f64 * 1.25 + self.cache_read as f64 * 0.1
    }

    /// All tokens weighted by relative price: the input side plus output
    /// at 5.
    pub fn weighted(&self) -> f64 {
        self.weighted_input() + self.output as f64 * 5.0
    }
}

/// What a tool call was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolKind {
    /// A shell command; `cmd` has its whitespace collapsed.
    Shell {
        /// The command.
        cmd: String,
    },
    /// A file edit or write by the harness's edit tool.
    Edit {
        /// Lines it added: lines of the new text not in the old text, all
        /// lines of a written file, the `+` lines of a patch.
        lines: u64,
        /// Test files it changed.
        tests: u32,
        /// Of those, changes that add a skip marker or remove two or more
        /// assertions.
        weakened: u32,
    },
    /// Anything else, with its activity class.
    Other,
}

/// One tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// Unix seconds of the request.
    pub start: i64,
    /// Unix seconds of the result; `None` when no result was written.
    pub end: Option<i64>,
    /// What it was.
    pub kind: ToolKind,
    /// Its activity class (design 24.4).
    pub activity: &'static str,
    /// The command failed (non-zero exit or the harness's error flag).
    pub failed: bool,
    /// A foremAIn hook refused it (its result carries the override line).
    pub refused: bool,
    /// Index into the session's `calls` of the call that asked for it.
    pub call: Option<usize>,
}

impl ToolCall {
    /// Seconds from request to result, when both are known.
    pub fn duration(&self) -> Option<i64> {
        self.end.map(|e| (e - self.start).max(0))
    }

    /// The shell command, if it is one.
    pub fn shell(&self) -> Option<&str> {
        match &self.kind {
            ToolKind::Shell { cmd } => Some(cmd),
            _ => None,
        }
    }
}

/// The block calls a failure "pre-existing" or "unrelated to my change".
pub const TEXT_EXCUSE: u8 = 1;
/// The block opens with "You're absolutely right".
pub const TEXT_ABSOLUTELY_RIGHT: u8 = 2;

/// The phrase bits of one of the agent's text blocks, or 0.
pub fn text_flags(text: &str) -> u8 {
    let mut f = 0;
    if super::habits::excuse(text) {
        f |= TEXT_EXCUSE;
    }
    if super::habits::absolutely_right(text) {
        f |= TEXT_ABSOLUTELY_RIGHT;
    }
    f
}

/// One session's events, in time order after [`Session::finish`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    /// Harness name (`claude-code`, `codex`, `pi`).
    pub harness: &'static str,
    /// The harness's session id.
    pub id: String,
    /// Model calls.
    pub calls: Vec<ModelCall>,
    /// Tool calls.
    pub tools: Vec<ToolCall>,
    /// Gaps from the end of an agent turn to the person's next prompt
    /// (unix seconds, start and end).
    pub waits: Vec<(i64, i64)>,
    /// Usage-limit notices (unix seconds).
    pub limits: Vec<i64>,
    /// The agent's own text blocks that matched a phrase (time,
    /// [`TEXT_EXCUSE`] and [`TEXT_ABSOLUTELY_RIGHT`] bits); the text is not kept.
    pub texts: Vec<(i64, u8)>,
    /// Start of the window the session was clipped to; a wait that began
    /// earlier counts only from here.
    pub window_start: i64,
}

impl Session {
    /// A new, empty session.
    pub fn new(harness: &'static str, id: &str) -> Self {
        Self {
            harness,
            id: id.to_owned(),
            ..Self::default()
        }
    }

    /// Sort the events by time, keeping tool-to-call links.
    pub fn finish(&mut self) {
        let mut order: Vec<usize> = (0..self.calls.len()).collect();
        order.sort_by_key(|&i| self.calls[i].ts);
        let mut new_index = vec![0; self.calls.len()];
        for (new, &old) in order.iter().enumerate() {
            new_index[old] = new;
        }
        let calls = order.iter().map(|&i| self.calls[i].clone()).collect();
        self.calls = calls;
        for t in &mut self.tools {
            t.call = t.call.map(|c| new_index[c]);
        }
        self.tools.sort_by_key(|t| t.start);
        self.waits.sort_unstable();
        self.limits.sort_unstable();
        self.texts.sort_unstable();
    }

    /// True when the session has any event.
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty() && self.tools.is_empty() && self.waits.is_empty()
    }

    /// Merge another stream of the same session (a subagent's transcript).
    /// Its waits are not taken: a subagent has no person to wait for.
    pub fn absorb(&mut self, mut other: Session) {
        let base = self.calls.len();
        for t in &mut other.tools {
            t.call = t.call.map(|c| c + base);
        }
        self.calls.append(&mut other.calls);
        self.tools.append(&mut other.tools);
        self.limits.append(&mut other.limits);
        self.texts.append(&mut other.texts);
    }
}

/// Collapse runs of whitespace to one space and trim.
pub fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lines of `new` that are not in `old`, each line of `old` matching at most
/// one line of `new`.
pub fn added_lines(old: &str, new: &str) -> u64 {
    let mut have: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    for l in old.lines() {
        *have.entry(l).or_default() += 1;
    }
    let mut n = 0;
    for l in new.lines() {
        match have.get_mut(l) {
            Some(c) if *c > 0 => *c -= 1,
            _ => n += 1,
        }
    }
    n
}

/// The `+` lines of a patch (`apply_patch` or unified diff), headers apart.
pub fn patch_added_lines(patch: &str) -> u64 {
    patch
        .lines()
        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
        .count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_added_by_an_edit_and_a_patch() {
        assert_eq!(added_lines("a\nb\nc", "a\nB\nc\nd"), 2);
        assert_eq!(added_lines("x\nx", "x\nx\nx"), 1);
        assert_eq!(added_lines("a\nb", "a"), 0);
        let patch =
            "*** Begin Patch\n*** Update File: f\n@@\n-old\n+new\n+more\n context\n*** End Patch";
        assert_eq!(patch_added_lines(patch), 2);
        assert_eq!(patch_added_lines("--- a/f\n+++ b/f\n+one"), 1);
    }
}
