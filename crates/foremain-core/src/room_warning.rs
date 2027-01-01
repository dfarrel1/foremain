//! The early warning (design 52.9): a machine on which the next job will
//! soon be refused for want of room. Everything here is pure; the readings
//! and the asks come from `foremain`'s `tools::room::warn`.

use serde::{Deserialize, Serialize};

use crate::peripheral_resources::span;

/// Bytes in a GiB.
pub const GIB: u64 = 1 << 30;
/// An ask counts this long.
pub const ASKED_SECS: i64 = 86_400;
/// Said when the room is gone within this at the present pace.
const SOON_SECS: i64 = 90 * 60;
/// The pace is the steepest loss since any moment of this last time,
const BACK_SECS: i64 = 3 * 3600;
/// except since the newest: builds take and give back room all the time.
const YOUNG_SECS: i64 = 30 * 60;
/// A reading is the middle one of up to this many of the last 20 minutes.
const MIDDLE_OF: usize = 5;
const MIDDLE_SECS: i64 = 20 * 60;
/// No word of a machine whose newest reading is older.
const STALE_SECS: i64 = 15 * 60;
/// A warning is over once the room was enough this long.
const OVER_SECS: i64 = 3600;

/// How bad it is, worst last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Room enough.
    #[default]
    Enough,
    /// Enough now, and not for long.
    Soon,
    /// A job that asks for as much as one did is refused now.
    Refused,
}

/// The largest ask of the last day that this disk could have met at some time
/// of it, in GiB. `asks` has a line of Unix seconds and GiB for each.
pub fn largest_ask(asks: &str, readings: &[(i64, u64)], now: i64) -> Option<u64> {
    let most = readings
        .iter()
        .filter(|(at, _)| now - at <= ASKED_SECS)
        .map(|(_, free)| free / GIB)
        .max()?;
    asks.lines()
        .filter_map(|l| {
            let (at, gib) = l.split_once(' ')?;
            Some((at.parse::<i64>().ok()?, gib.trim().parse::<u64>().ok()?))
        })
        .filter(|(at, gib)| (0..=ASKED_SECS).contains(&(now - at)) && *gib <= most)
        .map(|(_, gib)| gib)
        .max()
}

/// How a disk with these `readings` (Unix seconds and free bytes, oldest
/// first) stands against an ask of `need` GiB, and the seconds until the ask
/// is refused.
pub fn stage(readings: &[(i64, u64)], need: u64, now: i64) -> (Stage, Option<i64>) {
    let Some(&(last, free)) = readings.last() else {
        return (Stage::Enough, None);
    };
    if now - last > STALE_SECS {
        return (Stage::Enough, None);
    }
    // As `job run` compares them.
    if free / GIB < need {
        return (Stage::Refused, Some(0));
    }
    let middle = |i: usize| {
        let mut v: Vec<u64> = readings[(i + 1).saturating_sub(MIDDLE_OF)..=i]
            .iter()
            .filter(|(at, _)| *at > readings[i].0 - MIDDLE_SECS)
            .map(|(_, f)| *f)
            .collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    let here = middle(readings.len() - 1);
    let spare = u128::from(here.saturating_sub(need * GIB));
    let left = readings
        .iter()
        .enumerate()
        .filter(|(_, (at, _))| (YOUNG_SECS..=BACK_SECS).contains(&(last - at)))
        .filter_map(|(i, (at, _))| {
            let drop = middle(i).checked_sub(here).filter(|l| *l > 0)?;
            let secs = u128::from((last - at).unsigned_abs());
            i64::try_from(spare * secs / u128::from(drop)).ok()
        })
        .min();
    match left {
        Some(s) if s <= SOON_SECS => (Stage::Soon, Some(s)),
        left => (Stage::Enough, left),
    }
}

/// What is said of a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    /// The machine.
    pub machine: String,
    /// When it was found.
    pub at: i64,
    /// How bad it is.
    pub stage: Stage,
    /// Free GiB then.
    pub free: u64,
    /// The largest ask, in GiB.
    pub need: u64,
    /// Seconds until that ask is refused.
    pub left: i64,
    /// The largest folders without a lease, with their GiB.
    pub folders: Vec<(String, u64)>,
}

impl Warning {
    /// One warning apart from every other.
    pub fn id(&self) -> String {
        format!("room-{}-{}", plain(&self.machine), self.at)
    }

    /// It in one line, of plain characters only: it is typed into terminals.
    pub fn line(&self) -> String {
        let when = match self.stage {
            Stage::Refused => "and such a job is refused now".to_owned(),
            _ => format!(
                "and at the pace of the last hours such a job is refused in {}",
                span(self.left)
            ),
        };
        let folders: Vec<String> = self
            .folders
            .iter()
            .map(|(p, g)| format!("{} {g} GiB", plain(p)))
            .collect();
        let who = if folders.is_empty() {
            "no large folder without a lease was found".to_owned()
        } else {
            format!("largest folders without a lease: {}", folders.join(", "))
        };
        format!(
            "{} has {} GiB free, a job asked for {} GiB, {when}; {who}.",
            plain(&self.machine),
            self.free,
            self.need
        )
    }
}

fn plain(s: &str) -> String {
    s.replace(
        |c: char| !(c.is_ascii_alphanumeric() || "_.-/~".contains(c)),
        "-",
    )
}

/// What a machine remembers between two looks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Watched {
    /// The worst that was said and is not over.
    pub said: Stage,
    /// Since when the room is enough again.
    pub enough_since: Option<i64>,
    /// The newest warning that is not over.
    pub warning: Option<Warning>,
}

impl Watched {
    /// Take a look; true when it is worse than what was said.
    pub fn look(&mut self, stage: Stage, now: i64) -> bool {
        if stage == Stage::Enough {
            let since = *self.enough_since.get_or_insert(now);
            if !(0..OVER_SECS).contains(&(now - since)) {
                *self = Self::default();
            }
            return false;
        }
        self.enough_since = None;
        if stage <= self.said {
            return false;
        }
        self.said = stage;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build machine's disk over two and a half hours, in minutes and tenths
    /// of a GiB, as its keeper read it. Jobs asked for 12 GiB; at minute 188
    /// three were refused, and nobody had been told.
    const NIGHT: &str = "0 203 10 206 20 196 30 195 40 191 50 190 60 222 70 179 81 177 84 206 \
        86 206 89 206 92 206 94 206 97 204 99 204 102 203 105 202 107 202 110 202 113 201 \
        115 201 118 199 120 189 123 183 125 169 128 167 131 136 134 134 136 137 138 136 \
        139 133 141 158 143 155 145 145 148 138 150 138 152 146 156 138 158 145 162 138 \
        164 138 165 137 168 137 172 136 173 136 174 143 176 136 179 136 183 135 185 135 \
        188 111 190 156 195 255 200 255 260 252";

    fn night() -> Vec<(i64, u64)> {
        let n: Vec<i64> = NIGHT
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        n.chunks(2)
            .map(|p| (p[0] * 60, p[1].unsigned_abs() * GIB / 10))
            .collect()
    }

    fn said(readings: &[(i64, u64)], need: u64) -> Vec<(i64, Stage)> {
        let mut w = Watched::default();
        (1..=readings.len())
            .filter_map(|n| {
                let now = readings[n - 1].0;
                let (s, _) = stage(&readings[..n], need, now);
                w.look(s, now).then_some((now / 60, s))
            })
            .collect()
    }

    #[test]
    fn the_night_three_jobs_were_refused_is_said_an_hour_before() {
        let s = said(&night(), 12);
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(s[0].1, Stage::Soon);
        assert!((120..=131).contains(&s[0].0), "{s:?}");
        assert_eq!(s[1], (188, Stage::Refused));
    }

    #[test]
    fn a_disk_with_room_or_without_loss_says_nothing() {
        // The same night on a disk with 40 GiB more.
        let roomy: Vec<_> = night().iter().map(|(t, f)| (*t, f + 40 * GIB)).collect();
        assert_eq!(said(&roomy, 12), vec![]);
        let still: Vec<_> = (0..300).map(|m| (m * 60, 13 * GIB)).collect();
        assert_eq!(said(&still, 12), vec![]);
        assert_eq!(stage(&[], 12, 0), (Stage::Enough, None));
        // An old reading says nothing of now.
        assert_eq!(stage(&[(0, GIB)], 12, 3600), (Stage::Enough, None));
    }

    #[test]
    fn it_is_said_again_only_when_it_is_worse_or_was_over_for_an_hour() {
        let mut w = Watched::default();
        assert!(w.look(Stage::Soon, 0));
        assert!(!w.look(Stage::Soon, 60));
        assert!(w.look(Stage::Refused, 120));
        assert!(!w.look(Stage::Enough, 180));
        assert!(!w.look(Stage::Refused, 240));
        assert!(!w.look(Stage::Soon, 300));
        assert!(!w.look(Stage::Enough, 360));
        assert!(!w.look(Stage::Enough, 360 + OVER_SECS));
        assert!(w.look(Stage::Soon, 420 + OVER_SECS));
    }

    #[test]
    fn the_largest_ask_is_one_of_today_that_the_disk_could_have_met() {
        let r = [(90_000, 20 * GIB), (100_000, 11 * GIB)];
        let asks = "99000 12\n99500 5\n99600 300\n10 15\nbroken\n99700 x\n";
        assert_eq!(largest_ask(asks, &r, 100_000), Some(12));
        assert_eq!(largest_ask("", &r, 100_000), None);
        assert_eq!(largest_ask(asks, &[], 100_000), None);
    }

    #[test]
    fn the_line_says_how_much_when_and_whose_in_plain_characters() {
        let mut w = Warning {
            machine: "host-a".into(),
            at: 7,
            stage: Stage::Soon,
            free: 16,
            need: 12,
            left: 4800,
            folders: vec![("~/scratch/one;two".into(), 40), ("~/go".into(), 10)],
        };
        assert_eq!(
            w.line(),
            "host-a has 16 GiB free, a job asked for 12 GiB, and at the pace of the last hours such a job is refused in 1h20m; largest folders without a lease: ~/scratch/one-two 40 GiB, ~/go 10 GiB."
        );
        w.stage = Stage::Refused;
        w.folders.clear();
        assert!(w.line().contains("is refused now; no large folder"));
    }
}
