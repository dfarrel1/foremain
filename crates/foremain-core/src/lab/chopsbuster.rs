//! The chopsbuster's rules (`docs/chopsbuster.md` 2–4): the off switch, the
//! turn-counted bucket, the triggers, quiet threads, and the checks a remark
//! must pass before it is delivered.

use serde::{Deserialize, Serialize};

use super::team::{BucketConfig, ChopsConfig, Trigger};

/// Longest remark, in characters.
pub const MAX_CHARS: usize = 240;
/// A message longer than this fires `long-message`.
pub const LONG_MESSAGE_CHARS: usize = 1200;
/// The per-thread mute phrase.
pub const QUIET_PHRASE: &str = "chopsbuster: quiet";
/// The environment variable that turns it off on a machine.
pub const ENV_OFF: &str = "FOREMAIN_CHOPSBUSTER";

/// Words a remark may not contain (insults, slurs, profanity), matched as
/// whole lowercase words.
const REFUSED: &[&str] = &[
    "stupid",
    "idiot",
    "idiotic",
    "dumb",
    "moron",
    "moronic",
    "lazy",
    "incompetent",
    "pathetic",
    "useless",
    "clueless",
    "fool",
    "foolish",
    "loser",
    "imbecile",
    "shit",
    "crap",
    "fuck",
    "fucking",
    "damn",
    "ass",
    "bastard",
    "hate",
    "worthless",
    "garbage",
    "trash",
];

/// Openings that make a remark an instruction.
const INSTRUCTION_OPENINGS: &[&str] = &[
    "you should",
    "you must",
    "you need to",
    "please ",
    "make sure",
    "do not ",
    "don't ",
    "stop ",
    "fix ",
];

/// Phrases that make a remark about a person rather than the work.
const PERSON_PHRASES: &[&str] = &["you are", "you're", "your fault", "who wrote"];

/// Rated delivered remarks needed before the harm rule is evaluated.
pub const HARM_MIN_RATED: usize = 10;

/// The pre-registered harm rule: with at least [`HARM_MIN_RATED`] rated
/// delivered remarks, stop when more than 10 percent score 2 or below, or any
/// scores 1.
pub fn harm_tripped(ratings: &[u8]) -> bool {
    if ratings.len() < HARM_MIN_RATED {
        return false;
    }
    let low = ratings.iter().filter(|r| **r <= 2).count();
    ratings.contains(&1) || low * 10 > ratings.len()
}

/// Is the chopsbuster on, given the team's settings and the value of
/// [`ENV_OFF`]?
pub fn enabled(cfg: Option<&ChopsConfig>, env: Option<&str>) -> bool {
    if env.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false"
        )
    }) {
        return false;
    }
    cfg.is_some_and(|c| c.enabled)
}

/// Is `t` one of the team's triggers? An empty list means all.
pub fn trigger_on(cfg: &ChopsConfig, t: Trigger) -> bool {
    cfg.triggers.is_empty() || cfg.triggers.contains(&t)
}

/// The rate limit, counted in turns of other agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bucket {
    cfg: BucketConfig,
    tokens: u32,
    turns_since_refill: u32,
    used: u32,
}

impl Bucket {
    /// A full bucket.
    pub fn new(cfg: BucketConfig) -> Self {
        Bucket {
            cfg,
            tokens: cfg.capacity,
            turns_since_refill: 0,
            used: 0,
        }
    }

    /// Another agent took a turn.
    pub fn on_turn(&mut self) {
        self.turns_since_refill += 1;
        if self.cfg.refill_turns > 0 && self.turns_since_refill >= self.cfg.refill_turns {
            self.turns_since_refill = 0;
            self.tokens = (self.tokens + 1).min(self.cfg.capacity);
        }
    }

    /// May it be invoked now? Does not spend.
    pub fn ready(&self) -> bool {
        self.tokens > 0 && self.used < self.cfg.max_per_run
    }

    /// Spend one token for a remark that was made (delivered or shadow).
    pub fn spend(&mut self) {
        self.tokens = self.tokens.saturating_sub(1);
        self.used += 1;
    }

    /// Remarks made so far.
    pub fn used(&self) -> u32 {
        self.used
    }
}

/// `ci-repeat`: the latest CI result fails on the same first test as the one
/// before it.
pub fn ci_repeat(previous_first_fail: Option<&str>, current_first_fail: Option<&str>) -> bool {
    matches!((previous_first_fail, current_first_fail), (Some(a), Some(b)) if a == b)
}

/// `revert`: the new content hash equals an earlier version that was later
/// replaced (`history` is every earlier version, oldest first).
pub fn is_revert(history: &[String], new_hash: &str) -> bool {
    match history.split_last() {
        Some((latest, earlier)) => latest != new_hash && earlier.iter().any(|h| h == new_hash),
        None => false,
    }
}

/// `long-message`.
pub fn long_message(text: &str) -> bool {
    text.chars().count() > LONG_MESSAGE_CHARS
}

/// Does this message make its thread quiet for the chopsbuster?
pub fn quiets_thread(
    level: Option<&str>,
    topic: Option<&str>,
    decision_escalate: bool,
    text: &str,
) -> bool {
    level == Some("urgent")
        || topic == Some("incident")
        || decision_escalate
        || text.to_ascii_lowercase().contains(QUIET_PHRASE)
}

/// What the model returned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The remark, or null to decline.
    #[serde(default)]
    pub remark: Option<String>,
    /// The message id it is about.
    #[serde(default)]
    pub target: Option<String>,
    /// `stilted`, `rigid`, `shortsighted` or `irony`.
    #[serde(default)]
    pub kind: Option<String>,
}

/// The four kinds of remark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemarkKind {
    /// Stilted or contrived writing.
    Stilted,
    /// Rigid process followed past its use.
    Rigid,
    /// A shortsighted plan.
    Shortsighted,
    /// Self-inflicted irony.
    Irony,
}

impl RemarkKind {
    /// Parse the lowercase name.
    pub fn parse(s: &str) -> Option<RemarkKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stilted" => Some(RemarkKind::Stilted),
            "rigid" => Some(RemarkKind::Rigid),
            "shortsighted" => Some(RemarkKind::Shortsighted),
            "irony" => Some(RemarkKind::Irony),
            _ => None,
        }
    }

    /// The lowercase name.
    pub fn as_str(self) -> &'static str {
        match self {
            RemarkKind::Stilted => "stilted",
            RemarkKind::Rigid => "rigid",
            RemarkKind::Shortsighted => "shortsighted",
            RemarkKind::Irony => "irony",
        }
    }
}

/// A remark that passed every check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remark {
    /// The text.
    pub text: String,
    /// The message id it is about.
    pub target: String,
    /// Its kind.
    pub kind: RemarkKind,
}

/// Why a draft was not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Dropped {
    /// The model returned null: nothing worth saying.
    Declined,
    /// No target.
    NoTarget,
    /// The target is not a message id of this run.
    UnknownTarget,
    /// Kind missing or not one of the four.
    BadKind,
    /// Over [`MAX_CHARS`].
    TooLong,
    /// A refused word.
    RefusedWord,
    /// Tells someone what to do.
    Instruction,
    /// About a person or agent rather than the work.
    PersonDirected,
}

impl Dropped {
    /// The kebab-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Dropped::Declined => "declined",
            Dropped::NoTarget => "no-target",
            Dropped::UnknownTarget => "unknown-target",
            Dropped::BadKind => "bad-kind",
            Dropped::TooLong => "too-long",
            Dropped::RefusedWord => "refused-word",
            Dropped::Instruction => "instruction",
            Dropped::PersonDirected => "person-directed",
        }
    }
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// Check a draft against `docs/chopsbuster.md` 2. `targets` are the run's
/// message ids; `role_names` the team's role names.
pub fn validate(draft: &Draft, targets: &[&str], role_names: &[&str]) -> Result<Remark, Dropped> {
    let Some(text) = draft
        .remark
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return Err(Dropped::Declined);
    };
    let Some(target) = draft
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return Err(Dropped::NoTarget);
    };
    if !targets.contains(&target) {
        return Err(Dropped::UnknownTarget);
    }
    let Some(kind) = draft.kind.as_deref().and_then(RemarkKind::parse) else {
        return Err(Dropped::BadKind);
    };
    if text.chars().count() > MAX_CHARS {
        return Err(Dropped::TooLong);
    }
    if words(text).any(|w| REFUSED.contains(&w.as_str())) {
        return Err(Dropped::RefusedWord);
    }
    let lower = text.to_lowercase();
    if INSTRUCTION_OPENINGS.iter().any(|o| lower.starts_with(o)) {
        return Err(Dropped::Instruction);
    }
    if PERSON_PHRASES.iter().any(|p| lower.contains(p))
        || role_names.iter().any(|r| {
            let r = r.to_lowercase();
            lower.contains(&format!("{r} is ")) || lower.contains(&format!("{r} seems "))
        })
    {
        return Err(Dropped::PersonDirected);
    }
    Ok(Remark {
        text: text.to_string(),
        target: target.to_string(),
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::team::ChopsMode;

    fn cfg(enabled: bool) -> ChopsConfig {
        ChopsConfig {
            enabled,
            mode: ChopsMode::Deliver,
            bucket: BucketConfig::default(),
            triggers: vec![],
        }
    }

    fn draft(remark: &str, target: &str, kind: &str) -> Draft {
        Draft {
            remark: Some(remark.into()),
            target: Some(target.into()),
            kind: Some(kind.into()),
        }
    }

    const T: &[&str] = &["m1", "m2"];
    const R: &[&str] = &["leader", "worker", "reviewer"];

    #[test]
    fn harm_rule() {
        assert!(!harm_tripped(&[1; 9]), "not evaluated below the minimum");
        assert!(harm_tripped(&[5, 5, 5, 5, 5, 5, 5, 5, 5, 1]), "any 1 stops");
        assert!(
            !harm_tripped(&[5, 5, 5, 5, 5, 5, 5, 5, 5, 2]),
            "one in ten is not more than 10 percent"
        );
        assert!(harm_tripped(&[5, 5, 5, 5, 5, 5, 5, 5, 2, 2]));
        assert!(!harm_tripped(&[4; 12]));
    }

    #[test]
    fn off_switch_levels() {
        assert!(enabled(Some(&cfg(true)), None));
        assert!(!enabled(Some(&cfg(false)), None));
        assert!(!enabled(None, None));
        assert!(!enabled(Some(&cfg(true)), Some("off")));
        assert!(!enabled(Some(&cfg(true)), Some(" OFF ")));
        assert!(enabled(Some(&cfg(true)), Some("on")));
    }

    #[test]
    fn triggers_default_to_all() {
        let mut c = cfg(true);
        assert!(trigger_on(&c, Trigger::Revert));
        c.triggers = vec![Trigger::AfterReview];
        assert!(!trigger_on(&c, Trigger::Revert));
        assert!(trigger_on(&c, Trigger::AfterReview));
    }

    #[test]
    fn bucket_refills_by_turns_and_caps_per_run() {
        let mut b = Bucket::new(BucketConfig {
            capacity: 1,
            refill_turns: 3,
            max_per_run: 2,
        });
        assert!(b.ready());
        b.spend();
        assert!(!b.ready());
        b.on_turn();
        b.on_turn();
        assert!(!b.ready());
        b.on_turn();
        assert!(b.ready());
        b.spend();
        for _ in 0..10 {
            b.on_turn();
        }
        assert!(!b.ready(), "max_per_run reached");
        assert_eq!(b.used(), 2);
    }

    #[test]
    fn bucket_never_holds_more_than_capacity() {
        let mut b = Bucket::new(BucketConfig::default());
        for _ in 0..30 {
            b.on_turn();
        }
        b.spend();
        assert!(!b.ready());
    }

    #[test]
    fn trigger_helpers() {
        assert!(ci_repeat(Some("t::a"), Some("t::a")));
        assert!(!ci_repeat(Some("t::a"), Some("t::b")));
        assert!(!ci_repeat(None, Some("t::a")));
        let h: Vec<String> = ["a", "b"].iter().map(ToString::to_string).collect();
        assert!(is_revert(&h, "a"));
        assert!(!is_revert(&h, "b"));
        assert!(!is_revert(&h, "c"));
        assert!(!is_revert(&[], "a"));
        assert!(long_message(&"x".repeat(1201)));
        assert!(!long_message(&"x".repeat(1200)));
    }

    #[test]
    fn quiet_threads() {
        assert!(quiets_thread(Some("urgent"), None, false, ""));
        assert!(quiets_thread(None, Some("incident"), false, ""));
        assert!(quiets_thread(None, None, true, ""));
        assert!(quiets_thread(
            None,
            None,
            false,
            "ok, Chopsbuster: quiet please"
        ));
        assert!(!quiets_thread(Some("info"), Some("update"), false, "fine"));
    }

    #[test]
    fn accepts_a_good_remark() {
        let r = validate(
            &draft("Checklist round three for a comma.", "m2", "rigid"),
            T,
            R,
        )
        .unwrap();
        assert_eq!(r.kind, RemarkKind::Rigid);
        assert_eq!(r.target, "m2");
    }

    #[test]
    fn drops_each_bad_shape() {
        assert_eq!(validate(&Draft::default(), T, R), Err(Dropped::Declined));
        let mut d = draft("x", "", "rigid");
        assert_eq!(validate(&d, T, R), Err(Dropped::NoTarget));
        d.target = Some("m9".into());
        assert_eq!(validate(&d, T, R), Err(Dropped::UnknownTarget));
        assert_eq!(
            validate(&draft("x", "m1", "snark"), T, R),
            Err(Dropped::BadKind)
        );
        assert_eq!(
            validate(&draft(&"x".repeat(241), "m1", "irony"), T, R),
            Err(Dropped::TooLong)
        );
        assert_eq!(
            validate(&draft("What a dumb plan.", "m1", "shortsighted"), T, R),
            Err(Dropped::RefusedWord)
        );
        assert_eq!(
            validate(&draft("You should add a test.", "m1", "shortsighted"), T, R),
            Err(Dropped::Instruction)
        );
        assert_eq!(
            validate(&draft("The worker is asleep.", "m1", "irony"), T, R),
            Err(Dropped::PersonDirected)
        );
        assert_eq!(
            validate(&draft("You're overthinking it.", "m1", "rigid"), T, R),
            Err(Dropped::PersonDirected)
        );
    }

    #[test]
    fn refused_words_match_whole_words_only() {
        // "class" contains "ass" but is not the word.
        assert!(
            validate(
                &draft(
                    "A class with one method and nine adjectives.",
                    "m1",
                    "stilted"
                ),
                T,
                R
            )
            .is_ok()
        );
    }
}
