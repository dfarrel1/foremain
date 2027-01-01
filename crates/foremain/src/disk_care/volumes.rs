//! What unnamed docker volumes hold. One that no container uses can still
//! be the only copy of a database, so only an empty one, or a Postgres
//! folder nobody made a table in, is garbage.
//!
//! Many volumes are mounted read-only in one container with no network.

use std::collections::BTreeMap;
use std::time::Duration;

use foremain_git::{Outcome, run};

/// Volumes looked at by one container.
const BATCH: usize = 100;
const LIMIT: Duration = Duration::from_secs(120);

/// What a volume holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holds {
    Nothing,
    /// A Postgres folder with no table, large object or file of its own.
    BlankPostgres,
    /// Databases by name; empty when the names could not be read.
    Databases(Vec<String>),
    /// Other files: the first few names.
    Files(String),
}

impl Holds {
    /// Why the volume is kept, when it is.
    pub fn kept(&self) -> Option<String> {
        match self {
            Self::Nothing | Self::BlankPostgres => None,
            Self::Databases(n) if n.is_empty() => {
                Some("an unnamed volume with a Postgres database".into())
            }
            Self::Databases(n) => Some(format!(
                "an unnamed volume with a Postgres database: {}",
                n.join(", ")
            )),
            Self::Files(f) => Some(format!("an unnamed volume holding {f}")),
        }
    }
}

/// One line per volume: its number, then `empty`, `blank`, `files <names>`
/// or `data <pg_database in hex>`. A volume it cannot read gets no line.
const LOOK: &str = r#"
for d in /v/*; do
  n=${d##*/}
  cd "$d" || continue
  all=$(ls -A) || continue
  [ -z "$all" ] && { echo "$n empty"; continue; }
  if ! { [ -f PG_VERSION ] && [ -d base ] && [ -d global ]; }; then
    echo "$n files" $(ls -A | head -n 4)
    continue
  fi
  own=
  for f in base/*/*; do
    b=${f##*/}; b=${b%%[._]*}
    case $b in ''|*[!0-9]*) ;; *) [ "$b" -ge 16384 ] && own=1 ;; esac
  done
  for f in base/*/2613; do [ -s "$f" ] && own=1; done
  tbl=$(ls -A pg_tblspc) || own=1
  [ -n "$tbl" ] && own=1
  for f in $all; do
    case $f in
      base|global|pg_*|PG_VERSION|postgresql.conf|postgresql.auto.conf|postmaster.opts|postmaster.pid) ;;
      *) own=1 ;;
    esac
  done
  if [ -z "$own" ]; then echo "$n blank"; continue; fi
  echo "$n data $(od -An -v -tx1 global/1262 2>/dev/null | tr -d ' \n')"
done
"#;

/// What each volume holds. One missing from the answer could not be read.
/// `Err` when no container could look.
pub fn look(names: &[&str]) -> Result<BTreeMap<String, Holds>, String> {
    let mut out = BTreeMap::new();
    if names.is_empty() {
        return Ok(out);
    }
    let images = images()?;
    let mut why = "no local image with a shell (busybox, alpine, debian, ubuntu, postgres)".into();
    let mut works = None;
    for batch in names.chunks(BATCH) {
        let tried: Vec<&String> =
            works.map_or_else(|| images.iter().take(4).collect(), |i| vec![i]);
        let mut said = None;
        for image in tried {
            match look_with(image, batch) {
                Ok(t) => {
                    (said, works) = (Some(t), Some(image));
                    break;
                }
                Err(e) => why = e,
            }
        }
        let Some(said) = said else {
            return Err(why);
        };
        out.extend(parse(&said, batch));
    }
    Ok(out)
}

fn look_with(image: &str, names: &[&str]) -> Result<String, String> {
    // The volumes are given by name, so `--rm` leaves them; it removes only
    // the container and what the image itself declares.
    let mut args: Vec<String> = [
        "run",
        "--rm",
        "--pull=never",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--cap-add=DAC_READ_SEARCH",
        "--security-opt=no-new-privileges",
        "--user=0",
        "--entrypoint=sh",
    ]
    .map(str::to_owned)
    .to_vec();
    for (i, n) in names.iter().enumerate() {
        args.push(format!("--volume={n}:/v/{i}:ro,nocopy"));
    }
    args.extend([image.to_owned(), "-c".into(), LOOK.to_owned()]);
    match run("docker", &args, None, LIMIT) {
        Outcome::Success(o) => Ok(o.stdout),
        o => Err(crate::tools::common::describe("docker run", &o)),
    }
}

/// Local images that have a shell, the smallest kinds first.
fn images() -> Result<Vec<String>, String> {
    const SHELLS: &[&str] = &["busybox", "alpine", "debian", "ubuntu", "postgres"];
    let args = ["images", "--format", "{{.Repository}}:{{.Tag}}"];
    let text = match run("docker", args, None, LIMIT) {
        Outcome::Success(o) => o.stdout,
        o => return Err(crate::tools::common::describe("docker images", &o)),
    };
    let mut found: Vec<(usize, String)> = text
        .lines()
        .filter(|l| !l.contains("<none>"))
        .filter_map(|l| {
            let name = l.rsplit('/').next()?.split(':').next()?;
            Some((SHELLS.iter().position(|s| *s == name)?, l.to_owned()))
        })
        .collect();
    found.sort();
    Ok(found.into_iter().map(|f| f.1).collect())
}

fn parse(said: &str, names: &[&str]) -> BTreeMap<String, Holds> {
    said.lines()
        .filter_map(|l| {
            let mut w = l.splitn(3, ' ');
            let name = names.get(w.next()?.parse::<usize>().ok()?)?;
            let holds = match (w.next()?, w.next()) {
                ("empty", None) => Holds::Nothing,
                ("blank", None) => Holds::BlankPostgres,
                ("files", f) => Holds::Files(f.unwrap_or("files").to_owned()),
                ("data", h) => Holds::Databases(databases(&hex::decode(h?.trim()).ok()?)),
                _ => return None,
            };
            Some(((*name).to_owned(), holds))
        })
        .collect()
}

/// Database names in the `pg_database` table file: 8 KiB pages of rows, each
/// found by a line pointer; the name is the first column, after the id
/// where the id is a column (Postgres 12 and later; before, bit 8 of the
/// row's flags says the id is in its header).
fn databases(file: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for page in file.as_chunks::<8192>().0 {
        let lower = usize::from(u16::from_le_bytes([page[12], page[13]])).min(page.len());
        for p in page.get(24..lower).unwrap_or(&[]).as_chunks::<4>().0 {
            let p = u32::from_le_bytes(*p);
            // Offset in 15 bits, state in 2 (1 is a row in use), length.
            let (at, state) = ((p & 0x7fff) as usize, (p >> 15) & 3);
            let Some(row) = page.get(at..).filter(|_| state == 1) else {
                continue;
            };
            let Some(data) = row.get(22).and_then(|h| row.get(usize::from(*h)..)) else {
                continue;
            };
            if let Some(n) = name(data, if row[20] & 8 == 0 { 4 } else { 0 })
                && !["template0", "template1"].contains(&n.as_str())
                && !out.contains(&n)
            {
                out.push(n);
            }
        }
    }
    // Every server has `postgres`: it says something only when it is alone.
    if out.len() > 1 {
        out.retain(|n| n != "postgres");
    }
    out.sort();
    out
}

/// A name column at `at`: 64 bytes, filled up with zeros.
fn name(data: &[u8], at: usize) -> Option<String> {
    let raw = data.get(at..at + 64)?;
    let end = raw.iter().position(|b| *b == 0)?;
    let n = std::str::from_utf8(&raw[..end]).ok()?;
    let filled = raw[end..].iter().all(|b| *b == 0);
    (filled && !n.is_empty() && !n.chars().any(char::is_control)).then(|| n.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One page of `pg_database` with these names.
    fn page(names: &[&str], id: bool) -> Vec<u8> {
        let mut p = vec![0_u8; 8192];
        let lower = u16::try_from(24 + 4 * names.len()).unwrap();
        p[12..14].copy_from_slice(&lower.to_le_bytes());
        for (i, n) in names.iter().enumerate() {
            let at = 8192 - 256 * (i + 1);
            let line = u32::try_from(at).unwrap() | (1 << 15) | (200 << 17);
            p[24 + 4 * i..28 + 4 * i].copy_from_slice(&line.to_le_bytes());
            p[at + 22] = 32;
            p[at + 20] = if id { 0 } else { 8 };
            let from = at + 32 + if id { 4 } else { 0 };
            if id {
                p[at + 32..at + 36].copy_from_slice(&16_385_u32.to_le_bytes());
            }
            p[from..from + n.len()].copy_from_slice(n.as_bytes());
        }
        p
    }

    #[test]
    fn database_names_are_read_from_the_table_file() {
        let names = ["postgres", "template1", "shop", "app_admin"];
        for id in [true, false] {
            assert_eq!(databases(&page(&names, id)), ["app_admin", "shop"]);
        }
        assert_eq!(
            databases(&page(&["template0", "postgres"], true)),
            ["postgres"]
        );
        assert_eq!(databases(&[0; 100]).len(), 0);
        assert_eq!(databases(&[0xff; 8192]).len(), 0);
    }

    #[test]
    fn only_nothing_and_a_blank_postgres_may_go() {
        let said = format!(
            "0 empty\n1 blank\n2 data {}\n3 files dump.sql a b\n4 data \n5 odd\n9 empty\nnoise\n",
            hex::encode(page(&["spire"], true))
        );
        let got = parse(&said, &["a", "b", "c", "d", "e", "f"]);
        let kept = |n: &str| got.get(n).map(Holds::kept);
        assert_eq!(kept("a"), Some(None));
        assert_eq!(kept("b"), Some(None));
        assert!(kept("c").unwrap().unwrap().ends_with("database: spire"));
        assert!(kept("d").unwrap().unwrap().contains("dump.sql"));
        assert!(kept("e").unwrap().is_some());
        assert_eq!(kept("f"), None, "not told: not in the answer");
        assert_eq!(got.len(), 5);
    }

    /// The script itself, on folders laid out as volumes are mounted.
    #[test]
    fn the_script_tells_the_folders_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let v = tmp.path().join("v");
        let file = |p: &str, text: &[u8]| {
            let p = v.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let postgres = |n: &str| {
            for f in [
                "PG_VERSION",
                "base/1/1259",
                "base/5/16383",
                "postgresql.conf",
            ] {
                file(&format!("{n}/{f}"), b"x");
            }
            file(&format!("{n}/global/1262"), &page(&["shop"], true));
            std::fs::create_dir_all(v.join(n).join("pg_tblspc")).unwrap();
        };
        std::fs::create_dir_all(v.join("0")).unwrap();
        for n in ["1", "2", "3", "4", "5"] {
            postgres(n);
        }
        file("2/base/16384/16390_fsm", b"x");
        file("3/base/5/2613", b"a large object");
        file("4/pg_tblspc/16400", b"x");
        file("5/notes.txt", b"x");
        file("6/dump.sql", b"x");
        let script = LOOK.replace("/v/*", &format!("{}/*", v.display()));
        let o = std::process::Command::new("sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        let got = parse(
            &String::from_utf8_lossy(&o.stdout),
            &["0", "1", "2", "3", "4", "5", "6"],
        );
        let data = Holds::Databases(vec!["shop".into()]);
        assert_eq!(got["0"], Holds::Nothing);
        assert_eq!(got["1"], Holds::BlankPostgres);
        for n in ["2", "3", "4", "5"] {
            assert_eq!(got[n], data, "{n}");
        }
        assert_eq!(got["6"], Holds::Files("dump.sql".into()));
    }
}
