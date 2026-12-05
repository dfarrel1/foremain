//! The core event model (design 4.1): what a harness's hook means, and what
//! foremAIn decides back. Adapters translate to and from these.

use crate::guard::Refusal;

/// A core event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// A session began or resumed.
    SessionStart,
    /// A person or another session is about to give the agent a turn.
    PromptSubmit,
    /// The agent is about to run a shell command or write a file.
    ToolBefore,
    /// The agent wants to end its turn.
    TurnEnd,
    /// The harness is about to compact context.
    ContextCompact,
    /// The session ended.
    SessionEnd,
}

impl EventKind {
    /// Every event.
    pub const ALL: [EventKind; 6] = [
        EventKind::SessionStart,
        EventKind::PromptSubmit,
        EventKind::ToolBefore,
        EventKind::TurnEnd,
        EventKind::ContextCompact,
        EventKind::SessionEnd,
    ];

    /// The event's name on the command line (`foremain hook ... <event>`).
    pub fn name(self) -> &'static str {
        match self {
            EventKind::SessionStart => "session.start",
            EventKind::PromptSubmit => "prompt.submit",
            EventKind::ToolBefore => "tool.before",
            EventKind::TurnEnd => "turn.end",
            EventKind::ContextCompact => "context.compact",
            EventKind::SessionEnd => "session.end",
        }
    }

    /// Parse an event name.
    pub fn parse(s: &str) -> Option<Self> {
        EventKind::ALL.into_iter().find(|e| e.name() == s)
    }
}

/// The tool call a `tool.before` event is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tool {
    /// A shell command.
    Shell {
        /// The command line.
        command: String,
    },
    /// A file write by an edit tool.
    Write {
        /// The harness's tool name, for messages.
        tool: String,
        /// The file, absolute or relative to the session's directory.
        path: String,
    },
    /// One tool call that writes several files (a patch).
    Writes {
        /// The harness's tool name, for messages.
        tool: String,
        /// Every file the call adds, changes, deletes or moves to.
        paths: Vec<String>,
    },
    /// Any other tool: foremAIn has nothing to say about it.
    Other {
        /// The harness's tool name.
        name: String,
    },
}

/// How a shell tool call will run, for harnesses whose shell tool can run a
/// call in the background and give the session a new turn when it exits
/// (Claude Code's `run_in_background`). An adapter for any other harness
/// leaves [`Event::shell_call`] unset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShellCall {
    /// The call's own time limit in milliseconds, when it gave one.
    pub timeout_ms: Option<u64>,
    /// The call runs in the background.
    pub background: bool,
}

/// A harness-neutral event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Which event.
    pub kind: EventKind,
    /// The harness's session id, when it gave one.
    pub session_id: Option<String>,
    /// The session's working directory, when the harness gave one.
    pub cwd: Option<String>,
    /// The harness's transcript file for this session, when it gave one.
    pub transcript: Option<String>,
    /// The tool call (`tool.before` only).
    pub tool: Option<Tool>,
    /// How a shell tool call will run, when the harness can run it in the
    /// background (see [`ShellCall`]).
    pub shell_call: Option<ShellCall>,
    /// Why a session started (`startup`, `resume`, `clear`, `compact`), or
    /// what triggered compaction (`auto`, `manual`), when the harness says.
    pub source: Option<String>,
    /// The harness is already continuing because a `turn.end` handler sent
    /// the agent back.
    pub continuing: bool,
}

impl Event {
    /// An event of `kind` with nothing else known.
    pub fn new(kind: EventKind) -> Self {
        Self {
            kind,
            session_id: None,
            cwd: None,
            transcript: None,
            tool: None,
            shell_call: None,
            source: None,
            continuing: false,
        }
    }
}

/// What foremAIn decided for one event, gathered from every handler.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// A guard refused the tool call (`tool.before`).
    pub refusal: Option<Refusal>,
    /// Text added to the agent's context.
    pub context: Vec<String>,
    /// Text shown to the person, not the agent.
    pub notices: Vec<String>,
    /// The agent is sent back to keep working, with this text (`turn.end`).
    pub send_back: Option<String>,
}

impl Outcome {
    /// True when there is nothing to print.
    pub fn is_empty(&self) -> bool {
        self.refusal.is_none()
            && self.context.is_empty()
            && self.notices.is_empty()
            && self.send_back.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for e in EventKind::ALL {
            assert_eq!(EventKind::parse(e.name()), Some(e));
        }
        assert_eq!(EventKind::parse("tool.after"), None);
    }
}
