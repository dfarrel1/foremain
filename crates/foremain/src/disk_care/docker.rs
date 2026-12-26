//! Docker's own garbage: old build cache, untagged images no container
//! uses, unnamed volumes with nothing in them ([`volumes`]). Docker itself refuses to remove
//! an image or a volume in use, and nothing here forces it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use foremain_git::{Outcome, run};
use serde_json::Value;

use super::{Item, Kind, volumes};

/// `docker system df` measures every volume, which takes minutes on a
/// computer with hundreds.
const LONG: Duration = Duration::from_secs(600);
/// How much docker cleans before it answers.
const IDLE_HOURS: i64 = 48;

/// An untagged image younger than this stays.
const IMAGE_HOURS: i64 = 7 * 24;

/// Docker is installed and its service is not running.
pub fn not_running(stderr: &str) -> bool {
    stderr.contains("Cannot connect to the Docker daemon")
}

fn docker(args: &[&str]) -> Result<String, String> {
    match run("docker", args, None, LONG) {
        Outcome::Success(o) => Ok(o.stdout),
        o => Err(crate::tools::common::describe(
            &format!("docker {}", args.first().unwrap_or(&"")),
            &o,
        )),
    }
}

/// Where docker keeps its data, when it runs here.
pub fn root() -> Option<PathBuf> {
    docker(&["info", "-f", "{{.DockerRootDir}}"])
        .ok()
        .map(|t| PathBuf::from(t.trim()))
        .filter(|p| p.is_absolute())
}

/// `1.2GB`, `37.4MB (12%)`, `0B`: docker counts in thousands.
fn size(text: &str) -> u64 {
    let t = text.split_whitespace().next().unwrap_or("");
    let at = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let unit = match t[at..].to_ascii_lowercase().as_str() {
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => 1.0,
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    t[..at].parse::<f64>().map_or(0, |n| (n * unit) as u64)
}

/// `2026-12-20 10:11:12 +0000 UTC` or RFC 3339, as Unix seconds.
fn time(text: &str) -> Option<i64> {
    let mut w = text.split_whitespace();
    let first = w.next()?;
    let iso = match (w.next(), w.next()) {
        (Some(t), Some(z)) if z.len() == 5 => format!("{first}T{t}{}:{}", &z[..3], &z[3..]),
        _ => first.to_owned(),
    };
    foremain_core::time::Timestamp::parse(&iso).map(|t| t.unix)
}

/// What docker holds that is garbage, and the unused volumes someone named.
/// Empty when docker is not here or not running.
pub fn find(now: i64) -> Result<Vec<Item>, String> {
    match run("docker", ["ps", "-q"], None, LONG) {
        Outcome::Success(_) => {}
        Outcome::NotFound => return Ok(Vec::new()),
        Outcome::Failed(o) if not_running(&o.stderr) => return Ok(Vec::new()),
        o => return Err(crate::tools::common::describe("docker ps", &o)),
    }
    let v: Value =
        serde_json::from_str(&docker(&["system", "df", "-v", "--format", "{{json .}}"])?)
            .map_err(|e| format!("docker system df: {e}"))?;
    let mut items = items(&v, now);
    let unnamed: Vec<String> = items
        .iter()
        .filter(|i| i.kind == Kind::Volume && i.kept.is_none())
        .map(|i| i.what.clone())
        .collect();
    let unnamed: Vec<&str> = unnamed.iter().map(String::as_str).collect();
    let made = made(&unnamed)?;
    let held = volumes::look(&unnamed);
    for i in items
        .iter_mut()
        .filter(|i| i.kind == Kind::Volume && i.kept.is_none())
    {
        i.kept = kept(&held, &i.what);
        i.idle_secs = made.get(&i.what).map_or(0, |t| now - t);
        if i.kept.is_none() && i.idle_secs < IDLE_HOURS * 3600 {
            i.recent = true;
            i.kept = Some("goes 48 h after it was made".into());
        }
    }
    Ok(items)
}

/// When each volume was made. One removed since the list was made, or whose
/// time cannot be read, is missing.
fn made(names: &[&str]) -> Result<BTreeMap<String, i64>, String> {
    if names.is_empty() {
        return Ok(BTreeMap::new());
    }
    let args = ["volume", "inspect", "-f", "{{.Name}} {{.CreatedAt}}"];
    let said = match run("docker", args.iter().chain(names).copied(), None, LONG) {
        Outcome::Success(o) => o.stdout,
        Outcome::Failed(o) if o.stderr.to_lowercase().contains("no such volume") => o.stdout,
        o => return Err(crate::tools::common::describe("docker volume inspect", &o)),
    };
    Ok(said
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter_map(|(n, t)| Some((n.to_owned(), time(t)?)))
        .collect())
}

/// Why an unnamed volume is kept: what it holds, or that nobody could look.
fn kept(held: &Result<BTreeMap<String, volumes::Holds>, String>, volume: &str) -> Option<String> {
    match held {
        Ok(h) => h.get(volume).map_or_else(
            || Some("an unnamed volume that could not be read".into()),
            volumes::Holds::kept,
        ),
        Err(e) => Some(format!("an unnamed volume nobody could look into: {e}")),
    }
}

fn items(v: &Value, now: i64) -> Vec<Item> {
    let mut out = Vec::new();
    let rows = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    let text = |r: &Value, k: &str| r[k].as_str().unwrap_or("").to_owned();
    let old = |r: &Value, k: &str, hours: i64| {
        time(&text(r, k))
            .map(|t| now - t)
            .filter(|a| *a >= hours * 3600)
    };
    let cache: Vec<(u64, i64)> = rows("BuildCache")
        .iter()
        .filter(|r| text(r, "InUse") != "true" && text(r, "Shared") != "true")
        .filter_map(|r| {
            let used = if text(r, "LastUsedAt").is_empty() {
                "CreatedAt"
            } else {
                "LastUsedAt"
            };
            Some((size(&text(r, "Size")), old(r, used, IDLE_HOURS)?))
        })
        .collect();
    let bytes = cache.iter().map(|c| c.0).sum();
    if bytes > 0 {
        out.push(Item {
            kind: Kind::DockerCache,
            what: "docker build cache".into(),
            bytes,
            idle_secs: cache.iter().map(|c| c.1).min().unwrap_or(0),
            kept: None,
            recent: false,
        });
    }
    for r in rows("Images") {
        let nobody = text(&r, "Containers") == "0";
        if text(&r, "Repository") == "<none>"
            && text(&r, "Tag") == "<none>"
            && nobody
            && let Some(idle_secs) = old(&r, "CreatedAt", IMAGE_HOURS)
        {
            out.push(Item {
                kind: Kind::Image,
                what: text(&r, "ID"),
                bytes: size(&text(&r, "UniqueSize")),
                idle_secs,
                kept: None,
                recent: false,
            });
        }
    }
    for r in rows("Volumes") {
        let name = text(&r, "Name");
        if text(&r, "Links") != "0" {
            continue;
        }
        let unnamed = name.len() == 64
            && name.bytes().all(|b| b.is_ascii_hexdigit())
            && text(&r, "Labels").contains("com.docker.volume.anonymous");
        out.push(Item {
            kind: Kind::Volume,
            what: name,
            bytes: size(&text(&r, "Size")),
            idle_secs: 0,
            kept: (!unnamed).then(|| "a named volume no container uses".into()),
            recent: false,
        });
    }
    out
}

/// Remove one item [`find`] returned. A volume made in the last two days is
/// left, as its container may be about to start, and what it holds is looked
/// at again.
pub fn remove(i: &Item, now: i64) -> Result<(), String> {
    match i.kind {
        Kind::DockerCache => docker(&["builder", "prune", "-f", "--filter", "until=48h"]).map(drop),
        Kind::Image => docker(&["image", "rm", &i.what]).map(drop),
        Kind::Volume => {
            young(&i.what, now)?;
            if let Some(why) = kept(&volumes::look(&[&i.what]), &i.what) {
                return Err(why);
            }
            docker(&["volume", "rm", &i.what]).map(drop)
        }
        _ => Err("not docker's".into()),
    }
}

fn young(volume: &str, now: i64) -> Result<(), String> {
    match made(&[volume])?.get(volume) {
        Some(t) if now - t >= IDLE_HOURS * 3600 => Ok(()),
        Some(_) => Err("made less than 48 hours ago".into()),
        None => Err("cannot read when it was made".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sizes_and_times_read_as_docker_writes_them() {
        assert_eq!(size("1.2GB"), 1_200_000_000);
        assert_eq!(size("37.4MB (12%)"), 37_400_000);
        assert_eq!(size("0B"), 0);
        assert_eq!(size("N/A"), 0);
        assert_eq!(
            time("1970-01-02 01:00:00 +0100 CET"),
            time("1970-01-02T00:00:00Z")
        );
        assert_eq!(time("1970-01-02T00:00:00Z"), Some(86_400));
        assert_eq!(time("3 weeks ago"), None);
    }

    #[test]
    fn only_untagged_unnamed_and_unused_things_go() {
        let day = "1970-01-01T00:00:00Z";
        let anon = "a".repeat(64);
        let image = |id: &str, repo: &str, tag: &str, n: &str| {
            json!({"ID": id, "Repository": repo, "Tag": tag, "Containers": n,
                   "CreatedAt": day, "UniqueSize": "1GB"})
        };
        let volume = |name: &str, links: &str, labels: &str| json!({"Name": name, "Links": links, "Labels": labels, "Size": "5MB"});
        let label = "com.docker.volume.anonymous=";
        let v = json!({
            "Images": [
                image("gone", "<none>", "<none>", "0"),
                image("used", "<none>", "<none>", "1"),
                image("tagged", "app", "latest", "0"),
                image("digest", "app", "<none>", "0"),
            ],
            "Volumes": [
                volume(&anon, "0", label),
                volume(&"b".repeat(64), "1", label),
                volume(&"c".repeat(64), "0", ""),
                volume("pgdata", "0", ""),
                volume("live", "2", ""),
            ],
            "BuildCache": [
                {"Size": "2GB", "InUse": "false", "Shared": "false", "CreatedAt": day, "LastUsedAt": day},
                {"Size": "4GB", "InUse": "true", "Shared": "false", "CreatedAt": day, "LastUsedAt": day},
            ],
        });
        let got = items(&v, 10 * 86_400);
        let go: Vec<&str> = got
            .iter()
            .filter(|i| i.kept.is_none())
            .map(|i| i.what.as_str())
            .collect();
        assert_eq!(go, ["docker build cache", "gone", anon.as_str()]);
        assert_eq!(got[0].bytes, 2_000_000_000);
        let kept: Vec<&str> = got
            .iter()
            .filter(|i| i.kept.is_some())
            .map(|i| i.what.as_str())
            .collect();
        assert_eq!(kept, ["c".repeat(64).as_str(), "pgdata"]);
        assert_eq!(items(&v, 3600).len(), 3, "young: only the volumes show");
    }
}
