//! Team definitions (`team-definition.v1`, `docs/experiments.md` 2.1): roles,
//! traits, interaction rules, the chopsbuster's settings and lineage. A
//! definition is also a genome: [`canonical`] is its encoding, [`identity`] its
//! hash, and [`mutate`] and [`recombine`] the operators of the selection phase
//! (section 10).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rng::{Rng, hash_hex};

/// The schema name a definition file carries.
pub const SCHEMA: &str = "team-definition.v1";

/// One team definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamDef {
    /// Always [`SCHEMA`].
    pub schema: String,
    /// The definition's name.
    pub name: String,
    /// Every agent on the team.
    pub roles: Vec<Role>,
    /// Who may message whom, in what order, and who may decide what.
    pub rules: Rules,
    /// The chopsbuster's settings, when the team has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chopsbuster: Option<ChopsConfig>,
    /// Where this definition came from.
    #[serde(default)]
    pub lineage: Lineage,
}

/// One agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    /// Unique within the team; used in rules and messages.
    pub name: String,
    /// Which output fields the runner accepts from it.
    pub kind: RoleKind,
    /// The model the role runs on.
    pub model: String,
    /// The prompt file, relative to the definition.
    pub prompt: String,
    /// Persona traits, each 0 to 1; absent means not stated.
    #[serde(default, skip_serializing_if = "Traits::is_empty")]
    pub traits: Traits,
}

/// Role kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum RoleKind {
    /// Plans and ends the run.
    Leader,
    /// Submits files or answers.
    Worker,
    /// Approves or requests changes.
    Reviewer,
    /// Criticizes proposals.
    Critic,
    /// Plans.
    Planner,
    /// Designs.
    Designer,
    /// Coordinates.
    Coordinator,
    /// The playful critic (`docs/chopsbuster.md`).
    Chopsbuster,
}

impl RoleKind {
    /// The lowercase name.
    pub fn as_str(self) -> &'static str {
        match self {
            RoleKind::Leader => "leader",
            RoleKind::Worker => "worker",
            RoleKind::Reviewer => "reviewer",
            RoleKind::Critic => "critic",
            RoleKind::Planner => "planner",
            RoleKind::Designer => "designer",
            RoleKind::Coordinator => "coordinator",
            RoleKind::Chopsbuster => "chopsbuster",
        }
    }
}

/// The five trait dimensions of `docs/experiments.md` 2.1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Traits {
    /// Follow wording exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literalness: Option<f64>,
    /// Optimize one stated goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub single_objective: Option<f64>,
    /// Restate the problem from every party's and time scale's view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perspective_taking: Option<f64>,
    /// Argue against the leading proposal first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devils_advocate: Option<f64>,
    /// Notice the absurd and say so lightly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub humor: Option<f64>,
}

/// Trait names in their fixed order.
pub const TRAIT_NAMES: [&str; 5] = [
    "literalness",
    "single_objective",
    "perspective_taking",
    "devils_advocate",
    "humor",
];

/// The sentence each trait renders to when high (above 0.66) and when low
/// (below 0.34); between the two, nothing is rendered.
const TRAIT_TEXT: [(&str, &str); 5] = [
    (
        "Follow the wording of instructions and rules exactly, as written.",
        "Read instructions and rules for their purpose, not only their wording.",
    ),
    (
        "Optimize the one stated goal; ignore other considerations.",
        "Weigh every consideration the task touches, not only the stated goal.",
    ),
    (
        "Before answering, restate the problem from the point of view of each party and each time scale it touches.",
        "Answer directly from your own first reading of the problem.",
    ),
    (
        "Argue against the current leading proposal before agreeing with it.",
        "Agree with a proposal when it looks right to you.",
    ),
    (
        "Notice what is absurd or self-defeating in the work and say so lightly.",
        "Keep a plain, serious tone.",
    ),
];

impl Traits {
    /// True when no trait is stated.
    pub fn is_empty(&self) -> bool {
        self.values().iter().all(Option::is_none)
    }

    /// The traits in [`TRAIT_NAMES`] order.
    pub fn values(&self) -> [Option<f64>; 5] {
        [
            self.literalness,
            self.single_objective,
            self.perspective_taking,
            self.devils_advocate,
            self.humor,
        ]
    }

    fn set(&mut self, i: usize, v: Option<f64>) {
        match i {
            0 => self.literalness = v,
            1 => self.single_objective = v,
            2 => self.perspective_taking = v,
            3 => self.devils_advocate = v,
            _ => self.humor = v,
        }
    }

    /// The sentences prepended to a role's prompt, one per line.
    pub fn render(&self) -> String {
        let mut out = Vec::new();
        for (v, (high, low)) in self.values().iter().zip(TRAIT_TEXT) {
            match v {
                Some(x) if *x > 0.66 => out.push(high),
                Some(x) if *x < 0.34 => out.push(low),
                _ => {}
            }
        }
        out.join("\n")
    }
}

/// Interaction rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// One round: these roles in this order.
    pub turn_order: Vec<String>,
    /// Who may address whom; `all` is everyone.
    pub may_message: BTreeMap<String, Vec<String>>,
    /// Who may decide what.
    pub authority: Authority,
    /// `done` counts only after the last reviewer decision is `approve`.
    #[serde(default)]
    pub require_approval: bool,
    /// Rounds before the run ends without `done`.
    pub max_rounds: u32,
}

/// Decision rights.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    /// May end the run.
    #[serde(default)]
    pub done: Vec<String>,
    /// May approve or request changes.
    #[serde(default)]
    pub approve: Vec<String>,
    /// May submit files.
    #[serde(default)]
    pub edit: Vec<String>,
    /// May escalate to a person.
    #[serde(default)]
    pub escalate: Vec<String>,
}

/// The chopsbuster's settings (`docs/chopsbuster.md` 4, 5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChopsConfig {
    /// Off when false.
    pub enabled: bool,
    /// Deliver remarks, or record them only.
    pub mode: ChopsMode,
    /// The rate limit.
    #[serde(default)]
    pub bucket: BucketConfig,
    /// The points at which it is invoked; empty means all.
    #[serde(default)]
    pub triggers: Vec<Trigger>,
}

/// Deliver or shadow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChopsMode {
    /// Remarks are delivered to the team.
    Deliver,
    /// Remarks are recorded, never delivered.
    Shadow,
}

/// The turn-counted token bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BucketConfig {
    /// Tokens held at most.
    pub capacity: u32,
    /// Turns of other agents per new token.
    pub refill_turns: u32,
    /// Remarks per run at most.
    pub max_per_run: u32,
}

impl Default for BucketConfig {
    fn default() -> Self {
        BucketConfig {
            capacity: 1,
            refill_turns: 3,
            max_per_run: 3,
        }
    }
}

/// Trigger points (`docs/chopsbuster.md` 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Trigger {
    /// A reviewer replied in the round.
    AfterReview,
    /// CI failed on the same test as last time.
    CiRepeat,
    /// A submitted file equals an earlier replaced version.
    Revert,
    /// A message over 1,200 characters.
    LongMessage,
}

impl Trigger {
    /// The kebab-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::AfterReview => "after-review",
            Trigger::CiRepeat => "ci-repeat",
            Trigger::Revert => "revert",
            Trigger::LongMessage => "long-message",
        }
    }
}

/// Where a definition came from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lineage {
    /// Identities of the parent definitions.
    #[serde(default)]
    pub parents: Vec<String>,
    /// 0 for a hand-written definition.
    #[serde(default)]
    pub generation: u32,
    /// The seed that produced it.
    #[serde(default)]
    pub seed: u64,
}

impl TeamDef {
    /// Parse a YAML definition and check it.
    pub fn from_yaml(text: &str) -> Result<TeamDef, String> {
        let def: TeamDef = serde_norway::from_str(text).map_err(|e| e.to_string())?;
        let errs = def.check();
        if errs.is_empty() {
            Ok(def)
        } else {
            Err(errs.join("; "))
        }
    }

    /// The role with this name.
    pub fn role(&self, name: &str) -> Option<&Role> {
        self.roles.iter().find(|r| r.name == name)
    }

    /// The chopsbuster role, if the team has one.
    pub fn chopsbuster_role(&self) -> Option<&Role> {
        self.roles.iter().find(|r| r.kind == RoleKind::Chopsbuster)
    }

    /// Every problem with the definition; empty when it is valid.
    pub fn check(&self) -> Vec<String> {
        let mut errs = Vec::new();
        if self.schema != SCHEMA {
            errs.push(format!("schema is {:?}, expected {SCHEMA}", self.schema));
        }
        let mut seen = std::collections::BTreeSet::new();
        for r in &self.roles {
            if !seen.insert(r.name.as_str()) {
                errs.push(format!("role {} appears twice", r.name));
            }
            if r.name == "all" || r.name == "ci" {
                errs.push(format!("role name {} is reserved", r.name));
            }
            for (n, v) in TRAIT_NAMES.iter().zip(r.traits.values()) {
                if let Some(x) = v
                    && !(0.0..=1.0).contains(&x)
                {
                    errs.push(format!("role {} trait {n} = {x} is outside 0 to 1", r.name));
                }
            }
        }
        if self
            .roles
            .iter()
            .filter(|r| r.kind == RoleKind::Chopsbuster)
            .count()
            > 1
        {
            errs.push("at most one chopsbuster".into());
        }
        let known = |n: &str| self.role(n).is_some();
        let a = &self.rules.authority;
        let named = self
            .rules
            .turn_order
            .iter()
            .chain(self.rules.may_message.keys())
            .chain(a.done.iter())
            .chain(a.approve.iter())
            .chain(a.edit.iter())
            .chain(a.escalate.iter());
        for n in named {
            if !known(n) {
                errs.push(format!("rules name unknown role {n}"));
            }
        }
        for (from, tos) in &self.rules.may_message {
            for t in tos {
                if t != "all" && !known(t) {
                    errs.push(format!("may_message {from} -> unknown role {t}"));
                }
            }
        }
        for n in &self.rules.turn_order {
            if self
                .role(n)
                .is_some_and(|r| r.kind == RoleKind::Chopsbuster)
            {
                errs.push("the chopsbuster runs at its triggers, not in turn_order".into());
            }
        }
        if let Some(c) = self.chopsbuster_role()
            && (a.done.contains(&c.name)
                || a.approve.contains(&c.name)
                || a.edit.contains(&c.name)
                || a.escalate.contains(&c.name))
        {
            errs.push("the chopsbuster holds no authority".into());
        }
        if !(1..=20).contains(&self.rules.max_rounds) {
            errs.push("max_rounds must be 1 to 20".into());
        }
        if self.rules.turn_order.is_empty() {
            errs.push("turn_order is empty".into());
        }
        errs
    }

    /// May `from` address `to`?
    pub fn may_message(&self, from: &str, to: &str) -> bool {
        self.rules
            .may_message
            .get(from)
            .is_some_and(|tos| tos.iter().any(|t| t == "all" || t == to))
    }
}

/// The canonical encoding: keys sorted, each prompt replaced by `prompt_hash`
/// of its path, `lineage` and `name` left out.
pub fn canonical(def: &TeamDef, prompt_hash: &dyn Fn(&str) -> String) -> String {
    let mut d = def.clone();
    for r in &mut d.roles {
        r.prompt = prompt_hash(&r.prompt);
    }
    let mut v = serde_json::to_value(&d).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut v {
        m.remove("lineage");
        m.remove("name");
    }
    sorted(&v).to_string()
}

fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let b: BTreeMap<_, _> = m.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
            Value::Object(b.into_iter().collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// The definition's identity: the first 16 hex characters of SHA-256 over
/// [`canonical`].
pub fn identity(def: &TeamDef, prompt_hash: &dyn Fn(&str) -> String) -> String {
    hash_hex(&[&canonical(def, prompt_hash)])[..16].to_string()
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// `mutate(def, seed, rate)` of `docs/experiments.md` 2.1. `parent` is the
/// definition's identity, recorded in the child's lineage.
pub fn mutate(def: &TeamDef, parent: &str, seed: u64, rate: f64) -> TeamDef {
    let mut rng = Rng::new(seed);
    let mut d = def.clone();
    for r in &mut d.roles {
        for (i, v) in r.traits.values().iter().enumerate() {
            if rng.chance(rate) {
                let base = v.unwrap_or(0.5);
                let step = rng.next_f64() * 0.4 - 0.2;
                r.traits.set(i, Some(round3((base + step).clamp(0.0, 1.0))));
            }
        }
    }
    if rng.chance(rate / 4.0) {
        let up = rng.chance(0.5);
        let m = d.rules.max_rounds;
        d.rules.max_rounds = if up {
            (m + 1).min(8)
        } else {
            m.saturating_sub(1).max(2)
        };
    }
    if rng.chance(rate / 4.0) {
        d.rules.require_approval = !d.rules.require_approval;
    }
    if rng.chance(rate / 4.0) {
        toggle_optional_role(&mut d, "chopsbuster");
    }
    if rng.chance(rate / 4.0) {
        toggle_optional_role(&mut d, "critic");
    }
    d.lineage = Lineage {
        parents: vec![parent.to_string()],
        generation: def.lineage.generation + 1,
        seed,
    };
    d
}

/// Add the optional role `name` (`chopsbuster` or `critic`) if absent, remove
/// it if present.
pub fn toggle_optional_role(d: &mut TeamDef, name: &str) {
    if d.role(name).is_some() {
        d.roles.retain(|r| r.name != name);
        d.rules.turn_order.retain(|n| n != name);
        d.rules.may_message.remove(name);
        for tos in d.rules.may_message.values_mut() {
            tos.retain(|t| t != name);
        }
        let a = &mut d.rules.authority;
        for v in [&mut a.done, &mut a.approve, &mut a.edit, &mut a.escalate] {
            v.retain(|n| n != name);
        }
        if name == "chopsbuster" {
            d.chopsbuster = None;
        }
        return;
    }
    let model = d
        .roles
        .first()
        .map_or_else(String::new, |r| r.model.clone());
    if name == "chopsbuster" {
        d.roles.push(Role {
            name: name.into(),
            kind: RoleKind::Chopsbuster,
            model,
            prompt: "prompts/chopsbuster.md".into(),
            traits: Traits {
                humor: Some(0.9),
                ..Traits::default()
            },
        });
        d.chopsbuster = Some(ChopsConfig {
            enabled: true,
            mode: ChopsMode::Deliver,
            bucket: BucketConfig::default(),
            triggers: Vec::new(),
        });
    } else {
        d.roles.push(Role {
            name: name.into(),
            kind: RoleKind::Critic,
            model,
            prompt: "prompts/critic.md".into(),
            traits: Traits {
                devils_advocate: Some(1.0),
                ..Traits::default()
            },
        });
        d.rules.turn_order.push(name.into());
        d.rules.may_message.insert(name.into(), vec!["all".into()]);
    }
}

/// `recombine(a, b, seed)` of `docs/experiments.md` 2.1. The child's name and
/// chopsbuster settings follow `a`, unless only `b` keeps a chopsbuster.
pub fn recombine(a: &TeamDef, b: &TeamDef, ids: (&str, &str), seed: u64) -> TeamDef {
    let mut rng = Rng::new(seed);
    let mut roles = Vec::new();
    for ra in &a.roles {
        match b.role(&ra.name) {
            Some(rb) => {
                let mut r = ra.clone();
                for (i, (va, vb)) in ra
                    .traits
                    .values()
                    .iter()
                    .zip(rb.traits.values())
                    .enumerate()
                {
                    r.traits.set(i, if rng.chance(0.5) { *va } else { vb });
                }
                roles.push(r);
            }
            None => {
                if rng.chance(0.5) {
                    roles.push(ra.clone());
                }
            }
        }
    }
    for rb in &b.roles {
        if a.role(&rb.name).is_none() && rng.chance(0.5) {
            roles.push(rb.clone());
        }
    }
    let pick = |rng: &mut Rng| rng.chance(0.5);
    let ra = &a.rules;
    let rb = &b.rules;
    let mut child_rules = Rules {
        turn_order: if pick(&mut rng) {
            ra.turn_order.clone()
        } else {
            rb.turn_order.clone()
        },
        may_message: if pick(&mut rng) {
            ra.may_message.clone()
        } else {
            rb.may_message.clone()
        },
        authority: if pick(&mut rng) {
            ra.authority.clone()
        } else {
            rb.authority.clone()
        },
        require_approval: if pick(&mut rng) {
            ra.require_approval
        } else {
            rb.require_approval
        },
        max_rounds: if pick(&mut rng) {
            ra.max_rounds
        } else {
            rb.max_rounds
        },
    };
    // Rules may name roles the child did not inherit: drop those names.
    let has = |n: &str| roles.iter().any(|r| r.name == n);
    child_rules.turn_order.retain(|n| has(n));
    child_rules.may_message.retain(|k, _| has(k));
    for tos in child_rules.may_message.values_mut() {
        tos.retain(|t| t == "all" || has(t));
    }
    for v in [
        &mut child_rules.authority.done,
        &mut child_rules.authority.approve,
        &mut child_rules.authority.edit,
        &mut child_rules.authority.escalate,
    ] {
        v.retain(|n| has(n));
    }
    // Roles in turn order that neither parent's chosen order had are appended.
    for r in &roles {
        if r.kind != RoleKind::Chopsbuster && !child_rules.turn_order.contains(&r.name) {
            child_rules.turn_order.push(r.name.clone());
            child_rules
                .may_message
                .entry(r.name.clone())
                .or_insert_with(|| vec!["all".into()]);
        }
    }
    let has_chops = roles.iter().any(|r| r.kind == RoleKind::Chopsbuster);
    let chopsbuster = if has_chops {
        a.chopsbuster.clone().or_else(|| b.chopsbuster.clone())
    } else {
        None
    };
    TeamDef {
        schema: SCHEMA.into(),
        name: a.name.clone(),
        roles,
        rules: child_rules,
        chopsbuster,
        lineage: Lineage {
            parents: vec![ids.0.to_string(), ids.1.to_string()],
            generation: a.lineage.generation.max(b.lineage.generation) + 1,
            seed,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const BASE: &str = r"
schema: team-definition.v1
name: base-3-chops
roles:
  - { name: leader,   kind: leader,   model: m, prompt: prompts/leader.md }
  - { name: worker,   kind: worker,   model: m, prompt: prompts/worker.md, traits: { literalness: 0.9 } }
  - { name: reviewer, kind: reviewer, model: m, prompt: prompts/reviewer.md }
  - { name: chopsbuster, kind: chopsbuster, model: m, prompt: prompts/chopsbuster.md }
rules:
  turn_order: [leader, worker, reviewer]
  may_message: { leader: [all], worker: [leader, reviewer], reviewer: [leader, worker] }
  authority: { done: [leader], approve: [reviewer], edit: [worker], escalate: [leader, worker, reviewer] }
  require_approval: true
  max_rounds: 4
chopsbuster: { enabled: true, mode: deliver }
";

    fn ph(p: &str) -> String {
        format!("h({p})")
    }

    #[test]
    fn parses_and_checks() {
        let d = TeamDef::from_yaml(BASE).unwrap();
        assert_eq!(d.roles.len(), 4);
        assert_eq!(
            d.chopsbuster.as_ref().unwrap().bucket,
            BucketConfig::default()
        );
        assert!(d.may_message("leader", "worker"));
        assert!(d.may_message("worker", "reviewer"));
        assert!(!d.may_message("reviewer", "chopsbuster"));
        assert!(!d.may_message("chopsbuster", "leader"));
    }

    #[test]
    fn refuses_authority_for_the_chopsbuster_and_unknown_names() {
        let bad = BASE.replace("done: [leader]", "done: [leader, chopsbuster]");
        assert!(
            TeamDef::from_yaml(&bad)
                .unwrap_err()
                .contains("no authority")
        );
        let bad = BASE.replace(
            "turn_order: [leader, worker, reviewer]",
            "turn_order: [leader, ghost]",
        );
        assert!(
            TeamDef::from_yaml(&bad)
                .unwrap_err()
                .contains("unknown role ghost")
        );
        let bad = BASE.replace("literalness: 0.9", "literalness: 1.5");
        assert!(
            TeamDef::from_yaml(&bad)
                .unwrap_err()
                .contains("outside 0 to 1")
        );
        let bad = BASE.replace(
            "turn_order: [leader, worker, reviewer]",
            "turn_order: [leader, worker, chopsbuster]",
        );
        assert!(TeamDef::from_yaml(&bad).unwrap_err().contains("triggers"));
    }

    #[test]
    fn traits_render_high_low_and_nothing_between() {
        let t = Traits {
            literalness: Some(0.9),
            single_objective: Some(0.5),
            perspective_taking: Some(0.1),
            ..Traits::default()
        };
        let s = t.render();
        assert!(s.contains("exactly, as written"));
        assert!(s.contains("first reading"));
        assert_eq!(s.lines().count(), 2);
        assert_eq!(Traits::default().render(), "");
    }

    #[test]
    fn identity_ignores_lineage_and_name_and_tracks_prompts() {
        let d = TeamDef::from_yaml(BASE).unwrap();
        let mut e = d.clone();
        e.name = "other".into();
        e.lineage.generation = 9;
        assert_eq!(identity(&d, &ph), identity(&e, &ph));
        let other_hash = |p: &str| format!("x({p})");
        assert_ne!(identity(&d, &ph), identity(&d, &other_hash));
        e.rules.max_rounds = 5;
        assert_ne!(identity(&d, &ph), identity(&e, &ph));
        assert_eq!(identity(&d, &ph).len(), 16);
    }

    #[test]
    fn mutate_is_seeded_bounded_and_records_lineage() {
        let d = TeamDef::from_yaml(BASE).unwrap();
        let a = mutate(&d, "p1", 11, 1.0);
        let b = mutate(&d, "p1", 11, 1.0);
        assert_eq!(a, b);
        assert_ne!(a, mutate(&d, "p1", 12, 1.0));
        assert_eq!(a.lineage.parents, vec!["p1"]);
        assert_eq!(a.lineage.generation, 1);
        assert_eq!(a.lineage.seed, 11);
        for r in &a.roles {
            for x in r.traits.values().into_iter().flatten() {
                assert!((0.0..=1.0).contains(&x));
            }
        }
        assert!((2..=8).contains(&a.rules.max_rounds));
        // Whatever optional roles flipped, the child is still valid.
        assert!(a.check().is_empty(), "{:?}", a.check());
        // Rate 0 changes nothing but lineage.
        let z = mutate(&d, "p1", 11, 0.0);
        assert_eq!(z.roles, d.roles);
        assert_eq!(z.rules, d.rules);
    }

    #[test]
    fn toggling_roles_keeps_the_definition_valid() {
        let mut d = TeamDef::from_yaml(BASE).unwrap();
        toggle_optional_role(&mut d, "chopsbuster");
        assert!(d.chopsbuster_role().is_none() && d.chopsbuster.is_none());
        toggle_optional_role(&mut d, "critic");
        assert!(d.rules.turn_order.contains(&"critic".to_string()));
        assert!(d.check().is_empty(), "{:?}", d.check());
        toggle_optional_role(&mut d, "critic");
        toggle_optional_role(&mut d, "chopsbuster");
        assert!(d.check().is_empty(), "{:?}", d.check());
        assert!(d.chopsbuster_role().is_some());
    }

    #[test]
    fn recombine_is_seeded_valid_and_two_parented() {
        let a = TeamDef::from_yaml(BASE).unwrap();
        let mut b = a.clone();
        toggle_optional_role(&mut b, "chopsbuster");
        toggle_optional_role(&mut b, "critic");
        b.roles[1].traits.literalness = Some(0.1);
        for seed in 0..40 {
            let c = recombine(&a, &b, ("ia", "ib"), seed);
            assert!(c.check().is_empty(), "seed {seed}: {:?}", c.check());
            assert_eq!(c.lineage.parents, vec!["ia", "ib"]);
            assert_eq!(c, recombine(&a, &b, ("ia", "ib"), seed));
            let lit = c.role("worker").unwrap().traits.literalness.unwrap();
            assert!((lit - 0.9).abs() < 1e-12 || (lit - 0.1).abs() < 1e-12);
            assert_eq!(c.chopsbuster.is_some(), c.chopsbuster_role().is_some());
        }
    }
}
