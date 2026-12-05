//! Paired phones (design 11.3): one-time pairing codes and device keys.
//!
//! `foremain serve pair --name <device>` writes a pairing code, valid once
//! for five minutes. The phone exchanges it for its own random device key,
//! kept in the app's storage. Only SHA-256 hashes of codes and keys are
//! stored, in `${XDG_STATE_HOME}/foremain/serve/devices.json`
//! (`serve-devices.v1`). `serve revoke <device>` ends a device at once:
//! the server reads the file on every request.

use std::fs;
use std::path::{Path, PathBuf};

use foremain_sys::fsx::{self, Durability, Mode};
use serde::{Deserialize, Serialize};

use crate::{random_hex, sha256_hex};

/// Seconds a pairing code stays valid.
pub const PAIRING_SECS: i64 = 300;

/// Largest devices file read.
const MAX_FILE: u64 = 1024 * 1024;

/// A device's last use is written at most this often (seconds).
const LAST_USE_EVERY: i64 = 60;

/// One paired phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Short random id, shown in logs and on the bus as `phone:<id>`.
    pub id: String,
    /// The name the person gave it.
    pub name: String,
    /// SHA-256 of the device key.
    pub key_sha256: String,
    /// Unix seconds.
    pub created: i64,
    /// Unix seconds of the last authenticated request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_use: Option<i64>,
    /// Unix seconds it was revoked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<i64>,
}

/// A pairing code waiting to be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    /// SHA-256 of the code.
    pub code_sha256: String,
    /// The device name it pairs.
    pub name: String,
    /// Unix seconds after which it no longer works.
    pub expires: i64,
}

/// `devices.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicesFile {
    /// Always `serve-devices.v1`.
    pub schema: String,
    /// Paired devices, revoked ones included.
    #[serde(default)]
    pub devices: Vec<Device>,
    /// Unused pairing codes.
    #[serde(default)]
    pub pairing: Vec<Pairing>,
}

impl Default for DevicesFile {
    fn default() -> Self {
        DevicesFile {
            schema: SCHEMA.to_owned(),
            devices: Vec::new(),
            pairing: Vec::new(),
        }
    }
}

/// The schema name of `devices.json`.
pub const SCHEMA: &str = "serve-devices.v1";

/// The device store under one directory (`.../foremain/serve`).
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

/// A device name: 1 to 40 letters, digits, spaces, `.`, `_` or `-`.
pub fn check_name(name: &str) -> Result<&str, String> {
    let n = name.trim();
    if n.is_empty()
        || n.chars().count() > 40
        || !n
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
    {
        return Err(format!(
            "device name {name:?}: use 1 to 40 letters, digits, spaces, '.', '_' or '-'"
        ));
    }
    Ok(n)
}

impl Store {
    /// The store in `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into() }
    }

    /// Its directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self) -> PathBuf {
        self.dir.join("devices.json")
    }

    /// Run `f` on the file under an exclusive lock, saving it when `f`
    /// returns `Ok(true)`.
    fn update<T>(
        &self,
        f: impl FnOnce(&mut DevicesFile) -> Result<(T, bool), String>,
    ) -> Result<T, String> {
        fsx::ensure_private_dir(&self.dir)
            .map_err(|e| format!("could not create {}: {e}", self.dir.display()))?;
        let lock_path = self.dir.join("devices.lock");
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|e| format!("could not open {}: {e}", lock_path.display()))?;
        lock.lock()
            .map_err(|e| format!("could not lock {}: {e}", lock_path.display()))?;
        let mut file = self.load()?;
        let (out, save) = f(&mut file)?;
        if save {
            let mut text = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
            text.push(b'\n');
            fsx::write_atomic(&self.file(), &text, Mode::Private, Durability::Durable)
                .map_err(|e| format!("could not write {}: {e}", self.file().display()))?;
        }
        Ok(out)
    }

    /// The file as stored; an empty one when there is none.
    pub fn load(&self) -> Result<DevicesFile, String> {
        match fsx::read_limited(&self.file(), MAX_FILE) {
            Ok(b) => {
                let f: DevicesFile = serde_json::from_slice(&b)
                    .map_err(|e| format!("{}: {e}", self.file().display()))?;
                if f.schema != SCHEMA {
                    return Err(format!(
                        "{}: schema {:?}, expected {SCHEMA}",
                        self.file().display(),
                        f.schema
                    ));
                }
                Ok(f)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DevicesFile::default()),
            Err(e) => Err(format!("{}: {e}", self.file().display())),
        }
    }

    /// Create a pairing code for `name`; returns the code (shown once).
    pub fn new_pairing(&self, name: &str, now: i64) -> Result<String, String> {
        let name = check_name(name)?.to_owned();
        let code = random_hex(16)?;
        let hash = sha256_hex(&code);
        self.update(|f| {
            f.pairing.retain(|p| p.expires > now);
            f.pairing.push(Pairing {
                code_sha256: hash,
                name,
                expires: now + PAIRING_SECS,
            });
            Ok(((), true))
        })?;
        Ok(code)
    }

    /// Exchange a pairing code for a new device; returns the device and its
    /// key (shown once, to the phone).
    pub fn redeem(&self, code: &str, now: i64) -> Result<(Device, String), String> {
        let hash = sha256_hex(code.trim());
        let key = random_hex(32)?;
        let id = random_hex(4)?;
        self.update(|f| {
            f.pairing.retain(|p| p.expires > now);
            let Some(i) = f.pairing.iter().position(|p| p.code_sha256 == hash) else {
                // Expired codes were dropped above; save that.
                return Ok((
                    Err("the pairing code is unknown, used or expired".to_owned()),
                    true,
                ));
            };
            let p = f.pairing.remove(i);
            let d = Device {
                id: id.clone(),
                name: p.name,
                key_sha256: sha256_hex(&key),
                created: now,
                last_use: Some(now),
                revoked: None,
            };
            f.devices.push(d.clone());
            Ok((Ok((d, key.clone())), true))
        })?
    }

    /// The active device a key belongs to, recording its use (at most once a
    /// minute).
    pub fn authenticate(&self, key: &str, now: i64) -> Option<Device> {
        let hash = sha256_hex(key.trim());
        let file = self.load().ok()?;
        let d = file
            .devices
            .iter()
            .find(|d| d.key_sha256 == hash && d.revoked.is_none())?
            .clone();
        if d.last_use.is_none_or(|t| now - t >= LAST_USE_EVERY) {
            let _ = self.update(|f| {
                if let Some(x) = f.devices.iter_mut().find(|x| x.id == d.id) {
                    x.last_use = Some(now);
                }
                Ok(((), true))
            });
        }
        Some(d)
    }

    /// Revoke every active device named `name_or_id` (by name or id);
    /// returns how many.
    pub fn revoke(&self, name_or_id: &str, now: i64) -> Result<usize, String> {
        self.update(|f| {
            let mut n = 0;
            for d in &mut f.devices {
                if d.revoked.is_none() && (d.name == name_or_id || d.id == name_or_id) {
                    d.revoked = Some(now);
                    n += 1;
                }
            }
            Ok((n, n > 0))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_once_authenticate_revoke() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("serve"));
        let code = s.new_pairing("phone a", 1000).unwrap();
        assert_eq!(code.len(), 32);
        let text = fs::read_to_string(t.path().join("serve/devices.json")).unwrap();
        assert!(!text.contains(&code), "only the hash is stored");

        let (d, key) = s.redeem(&code, 1010).unwrap();
        assert_eq!(d.name, "phone a");
        assert!(s.redeem(&code, 1011).is_err(), "a code works once");
        let text = fs::read_to_string(t.path().join("serve/devices.json")).unwrap();
        assert!(!text.contains(&key));

        assert_eq!(s.authenticate(&key, 1020).unwrap().id, d.id);
        assert!(s.authenticate("nope", 1020).is_none());
        assert_eq!(s.revoke("phone a", 1030).unwrap(), 1);
        assert!(
            s.authenticate(&key, 1040).is_none(),
            "revocation is immediate"
        );
        assert_eq!(s.revoke("phone a", 1050).unwrap(), 0);
    }

    #[test]
    fn codes_expire_and_names_are_checked() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path());
        let code = s.new_pairing("p", 1000).unwrap();
        assert!(s.redeem(&code, 1000 + PAIRING_SECS).is_err());
        assert!(
            s.load().unwrap().pairing.is_empty(),
            "expired codes are dropped"
        );
        assert!(s.new_pairing("", 0).is_err());
        assert!(s.new_pairing("a/b", 0).is_err());
        assert!(s.new_pairing(&"x".repeat(41), 0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("serve"));
        s.new_pairing("p", 0).unwrap();
        let m = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(m(&t.path().join("serve")), 0o700);
        assert_eq!(m(&t.path().join("serve/devices.json")), 0o600);
    }
}
