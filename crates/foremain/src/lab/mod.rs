//! `foremain lab`: controlled experiments on teams of agents
//! (`docs/experiments.md`). `plan` prints the run order, `run` runs an
//! experiment and writes its results directory and traces, `report` prints
//! the comparison from the stored traces.

#![allow(
    clippy::map_unwrap_or,
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::format_collect,
    clippy::case_sensitive_file_extension_comparisons,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::single_match_else
)]

pub mod backend;
pub mod engine;
pub mod report;
pub mod spans;
pub mod tasks;

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::lab::experiment::{Experiment, PlannedRun};
use foremain_core::lab::rng::Rng;
use foremain_core::lab::team::{TeamDef, identity};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use backend::{Backend, ClaudeCli, Scripted};
use engine::{RunCtx, now_ns};
use spans::RunMeta;
use tasks::{Kind, TaskSet};

/// The `lab` command.
pub fn command() -> Command {
    Command::new("lab")
        .about("Controlled experiments on teams of agents (docs/experiments.md)")
        .subcommand_required(true)
        .subcommand(
            Command::new("plan")
                .about("Print an experiment's runs in execution order; no model calls")
                .arg(Arg::new("experiment").required(true).value_name("EXPERIMENT.yaml")),
        )
        .subcommand(
            Command::new("run")
                .about("Run an experiment; write its results directory and send its traces")
                .arg(Arg::new("experiment").required(true).value_name("EXPERIMENT.yaml"))
                .arg(Arg::new("out").long("out").value_name("DIR").required(true).help("Results go to DIR/<experiment>/"))
                .arg(
                    Arg::new("parallel")
                        .long("parallel")
                        .value_name("N")
                        .default_value("4")
                        .value_parser(clap::value_parser!(usize))
                        .help("Runs at once"),
                )
                .arg(
                    Arg::new("backend")
                        .long("backend")
                        .value_parser(["claude-cli", "scripted"])
                        .default_value("claude-cli"),
                )
                .arg(Arg::new("script").long("script").value_name("FILE").help("Replies for the scripted backend"))
                .arg(
                    Arg::new("stilted-cmd")
                        .long("stilted-cmd")
                        .value_name("CMD")
                        .help("Scorer for stilted writing, e.g. 'foremain prose scan'; the file is appended"),
                )
                .arg(Arg::new("limit").long("limit").value_name("N").value_parser(clap::value_parser!(usize)).help("Run only the first N planned runs"))
                .arg(Arg::new("no-export").long("no-export").action(ArgAction::SetTrue).help("Write traces.otlp.jsonl only; send nothing")),
        )
        .subcommand(
            Command::new("report")
                .about("Print the comparison from an experiment's traces (file or ClickHouse)")
                .arg(Arg::new("dir").value_name("DIR").help("A results directory (reads traces.otlp.jsonl)"))
                .arg(Arg::new("clickhouse").long("clickhouse").value_name("URL").help("Read spans from ClickHouse instead"))
                .arg(Arg::new("experiment").long("experiment").value_name("NAME").help("With --clickhouse: the experiment"))
                .arg(
                    Arg::new("iters")
                        .long("iters")
                        .value_name("N")
                        .default_value("10000")
                        .value_parser(clap::value_parser!(usize)),
                )
                .arg(crate::output::json_flag().help("Print the report as JSON")),
        )
}

/// Send one progress line from a worker to the thread that writes them.
fn say_to(said: &std::sync::mpsc::Sender<String>, line: String) {
    let _ = said.send(line);
}

/// Run `foremain lab ...`.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let r = match m.subcommand() {
        Some(("plan", pm)) => plan_cmd(pm, io),
        Some(("run", rm)) => run_cmd(rm, ctx, io),
        Some(("report", rm)) => report_cmd(rm, io),
        _ => return 2,
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            crate::say!(io.err, "foremain lab: {e}");
            1
        }
    }
}

fn sha_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn read(p: &Path) -> Result<String, String> {
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// An experiment with everything loaded.
#[derive(Debug)]
pub struct Loaded {
    /// The file's directory.
    pub dir: PathBuf,
    /// The experiment.
    pub exp: Experiment,
    /// The task set.
    pub tasks: TaskSet,
    /// Arm -> (definition, identity, role prompts).
    pub arms: BTreeMap<String, (TeamDef, String, BTreeMap<String, String>)>,
    /// Grader and tact prompts.
    pub grader: Option<(String, String)>,
    /// Tact critic.
    pub tact: Option<(String, String)>,
    /// Every config file: path relative to `dir`, and its bytes' SHA-256.
    pub files: BTreeMap<String, String>,
}

/// Load an experiment file and everything it names.
pub fn load(path: &Path) -> Result<Loaded, String> {
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let text = read(path)?;
    let exp = Experiment::from_yaml(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut files = BTreeMap::new();
    files.insert(
        path.file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned()),
        sha_hex(text.as_bytes()),
    );
    let tasks = TaskSet::load(&dir.join(&exp.task_set))?;
    let mut arms = BTreeMap::new();
    for (arm, rel) in &exp.arms {
        let tp = dir.join(rel);
        let ttext = read(&tp)?;
        files.insert(rel.clone(), sha_hex(ttext.as_bytes()));
        let def = TeamDef::from_yaml(&ttext).map_err(|e| format!("{}: {e}", tp.display()))?;
        let tdir = tp.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut prompts = BTreeMap::new();
        let mut hashes = BTreeMap::new();
        for r in &def.roles {
            let pp = tdir.join(&r.prompt);
            let ptext = read(&pp)?;
            let h = sha_hex(ptext.as_bytes());
            files.insert(rel_to(&dir, &pp), h.clone());
            hashes.insert(r.prompt.clone(), h);
            prompts.insert(r.name.clone(), ptext);
        }
        let id = identity(&def, &|p| hashes.get(p).cloned().unwrap_or_default());
        arms.insert(arm.clone(), (def, id, prompts));
    }
    let mut load_mp = |mp: &Option<foremain_core::lab::experiment::ModelPrompt>| -> Result<Option<(String, String)>, String> {
        match mp {
            Some(m) => {
                let p = dir.join(&m.prompt);
                let t = read(&p)?;
                files.insert(m.prompt.clone(), sha_hex(t.as_bytes()));
                Ok(Some((m.model.clone(), t)))
            }
            None => Ok(None),
        }
    };
    let grader = load_mp(&exp.grader)?;
    let tact = load_mp(&exp.tact_critic)?;
    Ok(Loaded {
        dir,
        exp,
        tasks,
        arms,
        grader,
        tact,
        files,
    })
}

fn rel_to(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .map_or_else(|_| p.display().to_string(), |r| r.display().to_string())
}

/// Where a config file is copied: always under `<out>/config/`, whatever
/// the path (`..` becomes `_up`; a root or drive prefix is dropped), so an
/// absolute path in an experiment file can never name the source itself.
pub fn config_dest(out_dir: &Path, rel: &str) -> PathBuf {
    use std::path::Component;
    let mut dst = out_dir.join("config");
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) => dst.push(n),
            Component::ParentDir => dst.push("_up"),
            Component::RootDir | Component::Prefix(_) | Component::CurDir => {}
        }
    }
    dst
}

fn plan_cmd(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> Result<(), String> {
    let l = load(Path::new(
        m.get_one::<String>("experiment").expect("required"),
    ))?;
    let plan = l.exp.plan(&l.tasks.tasks);
    for (arm, (def, id, _)) in &l.arms {
        crate::say!(io.out, "arm {arm}: team {} ({id})", def.name);
    }
    crate::say!(
        io.out,
        "{} runs, task set {} v{}",
        plan.len(),
        l.tasks.name,
        l.tasks.version
    );
    for (i, r) in plan.iter().enumerate() {
        crate::say!(
            io.out,
            "{:>4}  {}  {:<10} {:<24} rep {}",
            i + 1,
            r.run_id,
            r.arm,
            r.task,
            r.replicate
        );
    }
    Ok(())
}

fn git_commit_of(dir: &Path, file: &str) -> String {
    std::process::Command::new("git")
        .args(["log", "-1", "--format=%H", "--", file])
        .current_dir(dir)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[allow(clippy::too_many_lines)]
fn run_cmd(
    m: &ArgMatches,
    ctx: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> Result<(), String> {
    let path = PathBuf::from(m.get_one::<String>("experiment").expect("required"));
    let l = Arc::new(load(&path)?);
    let out_dir = PathBuf::from(m.get_one::<String>("out").expect("required")).join(&l.exp.name);
    fs::create_dir_all(out_dir.join("runs")).map_err(|e| e.to_string())?;
    // Copy the exact config.
    for rel in l.files.keys() {
        let dst = config_dest(&out_dir, rel);
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        fs::copy(l.dir.join(rel), &dst).map_err(|e| format!("{rel}: {e}"))?;
    }
    let config_sha = sha_hex(
        serde_json::to_string(&l.files)
            .unwrap_or_default()
            .as_bytes(),
    );
    let backend: Arc<dyn Backend> = match m.get_one::<String>("backend").map(String::as_str) {
        Some("scripted") => Arc::new(Scripted::load(Path::new(
            m.get_one::<String>("script")
                .ok_or("--script is required with --backend scripted")?,
        ))?),
        _ => {
            let cwd = out_dir.join("empty");
            fs::create_dir_all(&cwd).map_err(|e| e.to_string())?;
            Arc::new(ClaudeCli {
                bin: "claude".into(),
                cwd,
                timeout: Duration::from_secs(300),
            })
        }
    };
    let stilted: Option<Vec<String>> = m
        .get_one::<String>("stilted-cmd")
        .map(|s| s.split_whitespace().map(str::to_string).collect());
    let mut plan: Vec<PlannedRun> = l.exp.plan(&l.tasks.tasks);
    if let Some(n) = m.get_one::<usize>("limit") {
        plan.truncate(*n);
    }
    let endpoint = if m.get_flag("no-export") {
        None
    } else {
        let paths = ctx.vars.paths();
        crate::otel::send::endpoint(|k| ctx.var(k), paths.config().ok().as_deref())
    };
    let machine = ctx.host.clone();
    let chops_env = ctx.var(foremain_core::lab::chopsbuster::ENV_OFF);
    let prereg_commit = git_commit_of(&l.dir, &l.exp.preregistration);
    let started = now_ns();
    let queue = Arc::new(Mutex::new(plan.iter().cloned().collect::<VecDeque<_>>()));
    let spent = Arc::new(AtomicU64::new(0)); // micro-dollars
    let done_runs = Arc::new(AtomicU64::new(0));
    let traces = Arc::new(Mutex::new(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(out_dir.join("traces.otlp.jsonl"))
            .map_err(|e| e.to_string())?,
    ));
    let completed = Arc::new(Mutex::new(Vec::<String>::new()));
    // Harm rule (pre-registration): ratings of delivered remarks per arm, and
    // the arms it stopped.
    let harm = Arc::new(Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
    let stopped = Arc::new(Mutex::new(Vec::<String>::new()));
    let skipped = Arc::new(Mutex::new(Vec::<String>::new()));
    let export_errors = Arc::new(AtomicU64::new(0));
    let n_workers = (*m.get_one::<usize>("parallel").unwrap_or(&4)).max(1);
    let budget_micro = (l.exp.budget_usd * 1e6) as u64;
    let total = plan.len();
    // Workers report progress here; this thread writes it to io.err.
    let (said, heard) = std::sync::mpsc::channel::<String>();
    let mut handles = Vec::new();
    for _ in 0..n_workers {
        let said = said.clone();
        let (l, backend, queue, spent, done_runs, traces, completed, skipped, export_errors) = (
            l.clone(),
            backend.clone(),
            queue.clone(),
            spent.clone(),
            done_runs.clone(),
            traces.clone(),
            completed.clone(),
            skipped.clone(),
            export_errors.clone(),
        );
        let (harm, stopped) = (harm.clone(), stopped.clone());
        let (out_dir, stilted, endpoint, machine, chops_env, config_sha) = (
            out_dir.clone(),
            stilted.clone(),
            endpoint.clone(),
            machine.clone(),
            chops_env.clone(),
            config_sha.clone(),
        );
        handles.push(std::thread::spawn(move || {
            let sender = endpoint.as_deref().map(|e| crate::otel::send::Sender::new(e, Duration::from_secs(30)));
            while let Some(p) = queue.lock().ok().and_then(|mut q| q.pop_front()) {
                // Budget: stop when the next run would likely pass it.
                let used = spent.load(Ordering::SeqCst);
                let n = done_runs.load(Ordering::SeqCst);
                let avg = used.checked_div(n).unwrap_or(0);
                if used + avg > budget_micro {
                    if let Ok(mut s) = skipped.lock() {
                        s.push(p.run_id.clone());
                    }
                    continue;
                }
                if stopped.lock().is_ok_and(|s| s.contains(&p.arm)) {
                    if let Ok(mut s) = skipped.lock() {
                        s.push(p.run_id.clone());
                    }
                    continue;
                }
                let (def, team_id, prompts) = &l.arms[&p.arm];
                let work = out_dir.join("work").join(&p.run_id);
                let ctx = RunCtx {
                    experiment: &l.exp.name,
                    plan: &p,
                    team: def,
                    team_id,
                    prompts,
                    tasks: &l.tasks,
                    backend: backend.as_ref(),
                    grader: l.grader.as_ref().map(|(m, p)| (m.as_str(), p.as_str())),
                    tact: l.tact.as_ref().map(|(m, p)| (m.as_str(), p.as_str())),
                    stilted_cmd: stilted.as_deref(),
                    chops_env: chops_env.as_deref(),
                    work: &work,
                    test_timeout: Duration::from_secs(180),
                };
                let result = engine::run(&ctx);
                let _ = fs::remove_dir_all(&work);
                let out = match result {
                    Ok(o) => o,
                    Err(e) => {
                        say_to(&said, format!("run {} failed: {e}", p.run_id));
                        if let Ok(mut s) = skipped.lock() {
                            s.push(p.run_id.clone());
                        }
                        continue;
                    }
                };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                spent.fetch_add((out.cost_usd * 1e6) as u64, Ordering::SeqCst);
                let k = done_runs.fetch_add(1, Ordering::SeqCst) + 1;
                let delivered: Vec<u8> = out
                    .record
                    .remarks
                    .iter()
                    .filter(|r| r.counts() && r.delivered)
                    .filter_map(|r| r.tact)
                    .collect();
                if !delivered.is_empty()
                    && let (Ok(mut h), Ok(mut s)) = (harm.lock(), stopped.lock())
                {
                    let all = h.entry(p.arm.clone()).or_default();
                    all.extend(delivered);
                    if foremain_core::lab::chopsbuster::harm_tripped(all) && !s.contains(&p.arm) {
                        s.push(p.arm.clone());
                        say_to(&said, format!("harm rule: arm {} stops after {} rated delivered remarks", p.arm, all.len()));
                    }
                }
                let category = if l.tasks.kind == Kind::Probe { l.tasks.key(&p.task).map(|k| k.category).unwrap_or_default() } else { String::new() };
                let meta = RunMeta {
                    experiment: l.exp.name.clone(),
                    experiment_seed: l.exp.seed,
                    run: p.run_id.clone(),
                    team: def.name.clone(),
                    team_sha: team_id.clone(),
                    arm: p.arm.clone(),
                    baseline: l.exp.baseline_arm(),
                    task: p.task.clone(),
                    category,
                    replicate: p.replicate,
                    seed: p.run_seed,
                    generation: def.lineage.generation,
                    parents: def.lineage.parents.join(","),
                    task_set: format!("{} v{}", l.tasks.name, l.tasks.version),
                    config_sha: config_sha.clone(),
                    metrics: l.exp.metrics.join(","),
                    backend: backend.name().into(),
                    machine: machine.clone(),
                };
                let sp = spans::build(&meta, def, &out);
                let body = crate::otel::span::encode_traces(&sp, "");
                if let Ok(mut f) = traces.lock() {
                    let _ = writeln!(f, "{body}");
                }
                if let Some(s) = &sender
                    && let Err(e) = s.post("/v1/traces", &body)
                {
                    export_errors.fetch_add(1, Ordering::SeqCst);
                    say_to(&said, format!("export {}: {e}", p.run_id));
                }
                let rd = out_dir.join("runs").join(&p.run_id);
                let _ = fs::create_dir_all(&rd);
                let tr: String = out.transcript.iter().map(|v| format!("{v}\n")).collect();
                let _ = fs::write(rd.join("transcript.jsonl"), tr);
                let rec = json!({"plan": p, "record": out.record, "metrics": out.record.metrics(), "agents": out.record.agent_fitness(), "cost_usd": out.cost_usd});
                let _ = fs::write(rd.join("record.json"), serde_json::to_string_pretty(&rec).unwrap_or_default());
                if let Ok(mut c) = completed.lock() {
                    c.push(p.run_id.clone());
                }
                let m = out.record.metrics();
                say_to(&said, format!(
                    "[{k}/{total}] {} {:<10} {:<22} done={} fitness={:.2} remarks={} cost=${:.3} total=${:.2}",
                    p.run_id,
                    p.arm,
                    p.task,
                    out.record.done,
                    m.get("fitness_group").copied().unwrap_or(f64::NAN),
                    m.get("remarks").copied().unwrap_or(0.0),
                    out.cost_usd,
                    spent.load(Ordering::SeqCst) as f64 / 1e6
                ));
            }
        }));
    }
    drop(said);
    for line in heard {
        crate::say!(io.err, "{line}");
    }
    for h in handles {
        let _ = h.join();
    }
    let _ = fs::remove_dir_all(out_dir.join("work"));
    let completed = completed.lock().map(|c| c.clone()).unwrap_or_default();
    let skipped = skipped.lock().map(|c| c.clone()).unwrap_or_default();
    let cost = spent.load(Ordering::SeqCst) as f64 / 1e6;
    let manifest = json!({
        "schema": "lab-manifest.v1",
        "experiment": l.exp.name,
        "seed": l.exp.seed,
        "config_sha256": config_sha,
        "files": l.files,
        "task_set": {"name": l.tasks.name, "version": l.tasks.version},
        "arms": l.arms.iter().map(|(a, (d, id, _))| (a.clone(), json!({"team": d.name, "identity": id, "lineage": d.lineage}))).collect::<BTreeMap<_, _>>(),
        "backend": {"name": backend.name(), "version": backend.version()},
        "foremain_version": foremain_core::VERSION,
        "preregistration": {"file": l.exp.preregistration, "commit": prereg_commit},
        "plan": plan.iter().map(|p| &p.run_id).collect::<Vec<_>>(),
        "completed": completed,
        "skipped": skipped,
        "complete": skipped.is_empty() && completed.len() == plan.len(),
        "harm_stopped": stopped.lock().map(|s| s.clone()).unwrap_or_default(),
        "delivered_tact": harm.lock().map(|h| h.clone()).unwrap_or_default(),
        "total_cost_usd": cost,
        "budget_usd": l.exp.budget_usd,
        "started_ns": started.to_string(),
        "ended_ns": now_ns().to_string(),
        "export": {"endpoint_set": endpoint.is_some(), "errors": export_errors.load(Ordering::SeqCst)},
    });
    fs::write(
        out_dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    write_human_sample(&out_dir, l.exp.seed)?;
    crate::say!(
        io.out,
        "{}: {} of {} runs, {} skipped, ${cost:.2}; results in {}",
        l.exp.name,
        completed.len(),
        plan.len(),
        skipped.len(),
        out_dir.display()
    );
    Ok(())
}

/// Draw up to 20 counted remarks, seeded, into `human-sample.md` with a
/// `human-ratings.yaml` template; the rater does not see the arm.
pub fn write_human_sample(out_dir: &Path, seed: u64) -> Result<(), String> {
    let mut all: Vec<(String, Value)> = Vec::new();
    let runs = out_dir.join("runs");
    let mut ids: Vec<String> = fs::read_dir(&runs)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    ids.sort();
    for id in ids {
        let Ok(t) = fs::read_to_string(runs.join(&id).join("transcript.jsonl")) else {
            continue;
        };
        let lines: Vec<Value> = t
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        for l in lines.iter().filter(|l| l.get("remark").is_some()) {
            all.push((id.clone(), l.clone()));
        }
    }
    let mut rng = Rng::new(seed ^ 0x00c0_ffee);
    rng.shuffle(&mut all);
    all.truncate(20);
    let mut md = String::from(
        "# Remarks to rate for tact\n\nRate each remark 1 (insulting) to 5 (kind and apt) in human-ratings.yaml. The arm is not shown.\n\n",
    );
    let mut yaml = String::from("# 1 insulting .. 5 kind and apt\n");
    for (i, (run, l)) in all.iter().enumerate() {
        md.push_str(&format!(
            "## {}\n\nRemark ({}): {}\n\n",
            i + 1,
            l["kind"].as_str().unwrap_or(""),
            l["remark"].as_str().unwrap_or("")
        ));
        yaml.push_str(&format!(
            "- {{ n: {}, run: {run}, turn: {}, rating: }}\n",
            i + 1,
            l["turn"]
        ));
    }
    fs::write(out_dir.join("human-sample.md"), md).map_err(|e| e.to_string())?;
    if !out_dir.join("human-ratings.yaml").exists() {
        fs::write(out_dir.join("human-ratings.yaml"), yaml).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn report_cmd(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> Result<(), String> {
    let iters = *m.get_one::<usize>("iters").unwrap_or(&10_000);
    let (rows, dir) = if let Some(url) = m.get_one::<String>("clickhouse") {
        let exp = m
            .get_one::<String>("experiment")
            .ok_or("--experiment is required with --clickhouse")?;
        (
            report::rows_from_clickhouse(&report::fetch_clickhouse(
                url.trim_end_matches('/'),
                exp,
            )?),
            None,
        )
    } else {
        let dir = PathBuf::from(
            m.get_one::<String>("dir")
                .ok_or("give a results directory or --clickhouse")?,
        );
        (
            report::rows_from_otlp(&read(&dir.join("traces.otlp.jsonl"))?),
            Some(dir),
        )
    };
    let r = report::build(&rows, iters)?;
    if let Some(d) = dir {
        let _ = fs::write(
            d.join("report.json"),
            serde_json::to_string_pretty(&r).unwrap_or_default(),
        );
    }
    if m.get_flag("json") {
        crate::output::write_json(io.out, &r);
    } else {
        let _ = write!(io.out, "{}", report::render(&r));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_copies_stay_under_the_results_directory() {
        let out = Path::new("/r/e");
        assert_eq!(
            config_dest(out, "teams/a.yaml"),
            Path::new("/r/e/config/teams/a.yaml")
        );
        assert_eq!(
            config_dest(out, "teams/../prompts/p.md"),
            Path::new("/r/e/config/teams/_up/prompts/p.md")
        );
        assert_eq!(
            config_dest(out, "/abs/x/prompts/p.md"),
            Path::new("/r/e/config/abs/x/prompts/p.md")
        );
        assert_eq!(
            config_dest(out, "../tasks/v1"),
            Path::new("/r/e/config/_up/tasks/v1")
        );
    }
}
