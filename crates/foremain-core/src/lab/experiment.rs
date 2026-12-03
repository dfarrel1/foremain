//! Experiments (`experiment.v1`, `docs/experiments.md` 2.3) and arm
//! assignment (3.2): every task in every arm `replicates` times, in an order
//! drawn from the experiment seed, with run ids and seeds derived from it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::rng::{Rng, derive_seed, hash_hex};

/// The schema name an experiment file carries.
pub const SCHEMA: &str = "experiment.v1";

/// One experiment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Experiment {
    /// Always [`SCHEMA`].
    pub schema: String,
    /// The experiment's name.
    pub name: String,
    /// Drives order, run seeds and the statistics.
    pub seed: u64,
    /// The task-set directory, relative to the experiment file.
    pub task_set: String,
    /// Arm name to team-definition file, relative to the experiment file.
    pub arms: BTreeMap<String, String>,
    /// Runs per task per arm.
    pub replicates: u32,
    /// Stop starting runs past this total reported cost.
    pub budget_usd: f64,
    /// The blind grader of the final files and PR text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grader: Option<ModelPrompt>,
    /// The critic that rates chopsbuster remarks for tact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tact_critic: Option<ModelPrompt>,
    /// The pre-registration file.
    pub preregistration: String,
    /// The arm the others are compared with; default the first arm in name
    /// order, or `control` when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    /// The registered metric family for the Holm correction.
    #[serde(default)]
    pub metrics: Vec<String>,
}

/// A model and its prompt file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrompt {
    /// Model name.
    pub model: String,
    /// Prompt file, relative to the experiment file.
    pub prompt: String,
}

/// One planned run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedRun {
    /// First 16 hex of SHA-256 over (experiment, seed, arm, task, replicate).
    pub run_id: String,
    /// The arm.
    pub arm: String,
    /// The task name.
    pub task: String,
    /// 0-based replicate.
    pub replicate: u32,
    /// The run's own seed.
    pub run_seed: u64,
}

impl Experiment {
    /// Parse and check.
    pub fn from_yaml(text: &str) -> Result<Experiment, String> {
        let e: Experiment = serde_norway::from_str(text).map_err(|e| e.to_string())?;
        if e.schema != SCHEMA {
            return Err(format!("schema is {:?}, expected {SCHEMA}", e.schema));
        }
        if e.arms.is_empty() {
            return Err("no arms".into());
        }
        if e.replicates == 0 {
            return Err("replicates must be at least 1".into());
        }
        if let Some(b) = &e.baseline
            && !e.arms.contains_key(b)
        {
            return Err(format!("baseline {b} is not an arm"));
        }
        Ok(e)
    }

    /// The baseline arm.
    pub fn baseline_arm(&self) -> String {
        self.baseline.clone().unwrap_or_else(|| {
            if self.arms.contains_key("control") {
                "control".into()
            } else {
                self.arms.keys().next().cloned().unwrap_or_default()
            }
        })
    }

    /// Every run, in execution order.
    pub fn plan(&self, tasks: &[String]) -> Vec<PlannedRun> {
        let seed = self.seed.to_string();
        let mut runs = Vec::new();
        for arm in self.arms.keys() {
            for task in tasks {
                for rep in 0..self.replicates {
                    let r = rep.to_string();
                    let parts = [self.name.as_str(), &seed, arm, task, &r];
                    runs.push(PlannedRun {
                        run_id: hash_hex(&parts)[..16].to_string(),
                        arm: arm.clone(),
                        task: task.clone(),
                        replicate: rep,
                        run_seed: derive_seed(&parts),
                    });
                }
            }
        }
        Rng::new(self.seed).shuffle(&mut runs);
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXP: &str = r"
schema: experiment.v1
name: chopsbuster-v1
seed: 20261203
task_set: ../tasks/v1
arms: { control: teams/a.yaml, treatment: teams/b.yaml }
replicates: 3
budget_usd: 20
preregistration: preregistration.md
";

    #[test]
    fn plan_is_full_blocked_seeded_and_shuffled() {
        let e = Experiment::from_yaml(EXP).unwrap();
        let tasks: Vec<String> = (0..8).map(|i| format!("t{i}")).collect();
        let p = e.plan(&tasks);
        assert_eq!(p.len(), 48);
        for t in &tasks {
            for arm in ["control", "treatment"] {
                assert_eq!(p.iter().filter(|r| &r.task == t && r.arm == arm).count(), 3);
            }
        }
        assert_eq!(p, e.plan(&tasks));
        let mut ids: Vec<_> = p.iter().map(|r| r.run_id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 48);
        // Shuffled: not all control runs first.
        assert!(p[..24].iter().any(|r| r.arm == "treatment"));
        let mut e2 = e.clone();
        e2.seed += 1;
        assert_ne!(e2.plan(&tasks)[0].run_id, p[0].run_id);
        assert_eq!(e.baseline_arm(), "control");
    }

    #[test]
    fn refuses_bad_files() {
        assert!(Experiment::from_yaml(&EXP.replace("replicates: 3", "replicates: 0")).is_err());
        assert!(Experiment::from_yaml(&EXP.replace("experiment.v1", "experiment.v9")).is_err());
        assert!(Experiment::from_yaml(&format!("{EXP}baseline: nope\n")).is_err());
        assert!(Experiment::from_yaml(&format!("{EXP}surprise: 1\n")).is_err());
    }
}
