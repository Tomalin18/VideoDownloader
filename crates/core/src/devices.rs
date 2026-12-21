//! Device credentials and single-use pairing invitations.
//!
//! `issuer: None` means the host itself (the menu bar / tray app or the engine
//! CLI); `Some(device_id)` means an owner device acting from its browser.
//! The schema is unchanged from the original Python engine, so existing
//! `devices.sqlite3` files keep working.

use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{Error, Result};

pub const INVITE_TTL: i64 = 600;
pub const DEVICE_TTL: i64 = 180 * 86400;
pub const COOKIE: &str = "__Host-video-device";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Manages other devices; host-issued owner invitations self-approve.
    Owner,
    /// Must be confirmed on the host or by an owner device.
    Member,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Member => "member",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Invitation {
    pub id: String,
    #[serde(skip)]
    pub token: String,
    pub url: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Request {
    pub id: String,
    pub name: Option<String>,
    pub status: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub devices: Vec<Device>,
    pub invitations: Vec<Request>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairingStatus {
    pub status: String,
    pub expires_at: i64,
    #[serde(skip)]
    pub device: Option<Device>,
}

pub struct DeviceStore {
    db: Connection,
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn digest(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

pub fn token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buffer);
    hex::encode(buffer)
}

fn db_error(error: rusqlite::Error) -> Error {
    Error::with("device_store", error)
}

/// Lowercase hex of exactly `len` characters.
pub fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Constant-time comparison of two hex digests.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Accepts only an HTTPS origin (no path, query, credentials or whitespace).
pub fn public_origin(value: &str) -> Result<String> {
    let trimmed = value.strip_suffix('/').unwrap_or(value);
    let rest = trimmed.strip_prefix("https://").ok_or_else(|| Error::new("public_url_invalid"))?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => (host, Some(port)),
        _ => (rest, None),
    };
    let valid = !host.is_empty()
        && !rest.contains(['/', '?', '#', '@', '\\'])
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    if valid { Ok(trimmed.to_string()) } else { Err(Error::new("public_url_invalid")) }
}

impl DeviceStore {
    pub fn open(state: &Path) -> Result<Self> {
        crate::config::ensure_state_dir(state)?;
        let path = state.join("devices.sqlite3");
        // Create with private permissions before SQLite opens it.
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)
            .map_err(|e| Error::with("state_unwritable", e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        drop(file);
        let db = Connection::open(&path).map_err(db_error)?;
        db.busy_timeout(Duration::from_secs(10)).map_err(db_error)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS devices (
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, role TEXT NOT NULL,
                 token_hash TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL,
                 expires_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS invitations (
                 id TEXT PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE,
                 role TEXT NOT NULL, created_by TEXT REFERENCES devices(id) ON DELETE CASCADE,
                 expires_at INTEGER NOT NULL, status TEXT NOT NULL DEFAULT 'invited',
                 claim_hash TEXT UNIQUE, name TEXT,
                 device_id TEXT REFERENCES devices(id) ON DELETE CASCADE
             );",
        )
        .map_err(db_error)?;
        Ok(Self { db })
    }

    fn require_owner(&self, device_id: &str) -> Result<()> {
        let role: Option<String> = self.db
            .query_row("SELECT role FROM devices WHERE id=?1 AND expires_at>?2", params![device_id, now()], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        if role.as_deref() == Some("owner") { Ok(()) } else { Err(Error::new("forbidden")) }
    }

    pub fn authenticate(&self, token: Option<&str>) -> Option<Device> {
        let token = token.filter(|token| token.len() == 64)?;
        self.db
            .query_row(
                "SELECT id,name,role,expires_at FROM devices WHERE token_hash=?1 AND expires_at>?2",
                params![digest(token), now()],
                |r| Ok(Device { id: r.get(0)?, name: r.get(1)?, role: r.get(2)?, created_at: None, expires_at: r.get(3)? }),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn active(&self, device_id: &str) -> bool {
        self.db
            .query_row("SELECT 1 FROM devices WHERE id=?1 AND expires_at>?2", params![device_id, now()], |_| Ok(()))
            .optional()
            .map(|row| row.is_some())
            .unwrap_or(false)
    }

    /// Creates a single-use, ten-minute pairing link. A new link replaces the
    /// issuer's previous unanswered one. Owner devices can only invite members.
    pub fn invite(&mut self, origin: &str, issuer: Option<&str>, role: Role) -> Result<Invitation> {
        let origin = public_origin(origin)?;
        if let Some(owner) = issuer {
            self.require_owner(owner)?;
        }
        let role = if issuer.is_some() { Role::Member } else { role };
        let now = now();
        let (id, secret) = (token(16), token(32));
        let expires_at = now + INVITE_TTL;
        let tx = self.db.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM invitations WHERE expires_at<=?1", params![now]).map_err(db_error)?;
        match issuer {
            None => tx.execute(
                "DELETE FROM invitations WHERE created_by IS NULL AND role=?1 AND status!='approved'",
                params![role.as_str()],
            ),
            Some(owner) => tx.execute("DELETE FROM invitations WHERE created_by=?1", params![owner]),
        }
        .map_err(db_error)?;
        tx.execute(
            "INSERT INTO invitations(id,token_hash,role,created_by,expires_at) VALUES(?1,?2,?3,?4,?5)",
            params![id, digest(&secret), role.as_str(), issuer, expires_at],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(Invitation { url: format!("{origin}/pair#{id}.{secret}"), id, token: secret, expires_at })
    }

    /// A phone submits its name and a fresh secret (`claim`) for an invitation.
    pub fn claim(&mut self, invite_id: &str, secret: &str, claim: &str, name: Option<&str>) -> Result<PairingStatus> {
        let name = name.map(str::trim).filter(|name| {
            !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(|c| (c as u32) < 32)
        });
        let Some(name) = name else {
            return Err(Error::new("invalid_device_name"));
        };
        let tx = self.db.transaction().map_err(db_error)?;
        let row: Option<(String, Option<String>, String, Option<String>)> = tx
            .query_row(
                "SELECT token_hash,claim_hash,role,created_by FROM invitations WHERE id=?1 AND expires_at>?2",
                params![invite_id, now()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(db_error)?;
        let Some((token_hash, claim_hash, role, created_by)) = row else {
            return Err(Error::new("pairing_expired"));
        };
        if !same(&token_hash, &digest(secret)) {
            return Err(Error::new("pairing_expired"));
        }
        match claim_hash {
            Some(existing) if !same(&existing, &digest(claim)) => return Err(Error::new("pairing_used")),
            Some(_) => {}
            None => {
                let reused: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM devices WHERE token_hash=?1 UNION SELECT 1 FROM invitations WHERE claim_hash=?1",
                        params![digest(claim)],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_error)?;
                if reused.is_some() {
                    return Err(Error::new("pairing_used"));
                }
                tx.execute(
                    "UPDATE invitations SET claim_hash=?1,name=?2,status='pending' WHERE id=?3",
                    params![digest(claim), name, invite_id],
                )
                .map_err(db_error)?;
                // Owner invitations are only ever minted by the host itself.
                if role == "owner" && created_by.is_none() {
                    approve(&tx, invite_id)?;
                }
            }
        }
        tx.commit().map_err(db_error)?;
        self.status(invite_id, claim)
    }

    pub fn status(&self, invite_id: &str, claim: &str) -> Result<PairingStatus> {
        let row: Option<(Option<String>, String, i64)> = self.db
            .query_row(
                "SELECT claim_hash,status,expires_at FROM invitations WHERE id=?1 AND expires_at>?2",
                params![invite_id, now()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_error)?;
        let Some((Some(claim_hash), status, expires_at)) = row else {
            return Err(Error::new("pairing_expired"));
        };
        if !same(&claim_hash, &digest(claim)) {
            return Err(Error::new("pairing_expired"));
        }
        let device = if status == "approved" {
            Some(self.authenticate(Some(claim)).ok_or_else(|| Error::new("pairing_expired"))?)
        } else {
            None
        };
        Ok(PairingStatus { status, expires_at, device })
    }

    /// Devices plus the issuer's open requests.
    pub fn listing(&self, issuer: Option<&str>) -> Result<Listing> {
        if let Some(owner) = issuer {
            self.require_owner(owner)?;
        }
        let now = now();
        let mut statement = self.db
            .prepare("SELECT id,name,role,created_at,expires_at FROM devices WHERE expires_at>?1 ORDER BY created_at")
            .map_err(db_error)?;
        let devices = statement
            .query_map(params![now], |r| {
                Ok(Device { id: r.get(0)?, name: r.get(1)?, role: r.get(2)?, created_at: Some(r.get(3)?), expires_at: r.get(4)? })
            })
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(db_error)?;
        let query = if issuer.is_some() {
            "SELECT id,name,status,expires_at FROM invitations WHERE created_by=?2 AND expires_at>?1 \
             AND status IN ('invited','pending') ORDER BY expires_at"
        } else {
            "SELECT id,name,status,expires_at FROM invitations WHERE created_by IS NULL AND role='member' \
             AND expires_at>?1 AND status IN ('invited','pending') AND ?2 IS NULL ORDER BY expires_at"
        };
        let mut statement = self.db.prepare(query).map_err(db_error)?;
        let invitations = statement
            .query_map(params![now, issuer], |r| {
                Ok(Request { id: r.get(0)?, name: r.get(1)?, status: r.get(2)?, expires_at: r.get(3)? })
            })
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(db_error)?;
        Ok(Listing { devices, invitations })
    }

    /// Approves or rejects a pending request on one of the issuer's invitations.
    pub fn decide(&mut self, issuer: Option<&str>, invite_id: &str, accept: bool) -> Result<()> {
        if let Some(owner) = issuer {
            self.require_owner(owner)?;
        }
        let tx = self.db.transaction().map_err(db_error)?;
        let row: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT status,created_by FROM invitations WHERE id=?1 AND expires_at>?2",
                params![invite_id, now()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        let Some((status, created_by)) = row else {
            return Err(Error::new("pairing_expired"));
        };
        if created_by.as_deref() != issuer {
            return Err(Error::new("forbidden"));
        }
        if accept {
            if status != "approved" {
                approve(&tx, invite_id)?;
            }
        } else {
            if status == "approved" {
                return Err(Error::new("pairing_changed"));
            }
            tx.execute("DELETE FROM invitations WHERE id=?1", params![invite_id]).map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }

    /// Removes a device; open streams stop because the engine re-checks while sending.
    /// The host may revoke anything; owner devices cannot remove the last owner.
    pub fn revoke(&mut self, issuer: Option<&str>, device_id: &str) -> Result<()> {
        if let Some(owner) = issuer {
            self.require_owner(owner)?;
        }
        let tx = self.db.transaction().map_err(db_error)?;
        let role: Option<String> = tx
            .query_row("SELECT role FROM devices WHERE id=?1", params![device_id], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        let Some(role) = role else {
            return Err(Error::new("missing"));
        };
        if role == "owner" && issuer.is_some() {
            let owners: i64 = tx
                .query_row("SELECT count(*) FROM devices WHERE role='owner' AND expires_at>?1", params![now()], |r| r.get(0))
                .map_err(db_error)?;
            if owners <= 1 {
                return Err(Error::new("last_owner"));
            }
        }
        tx.execute("DELETE FROM devices WHERE id=?1", params![device_id]).map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    /// Whether an invitation has been approved (the phone is now paired).
    pub fn approved(&self, invite_id: &str) -> Result<bool> {
        self.db
            .query_row("SELECT status='approved' FROM invitations WHERE id=?1", params![invite_id], |r| r.get(0))
            .optional()
            .map(|value| value.unwrap_or(false))
            .map_err(db_error)
    }
}

fn approve(tx: &rusqlite::Transaction<'_>, invite_id: &str) -> Result<()> {
    let row: Option<(String, Option<String>, Option<String>, String)> = tx
        .query_row(
            "SELECT status,claim_hash,name,role FROM invitations WHERE id=?1 AND expires_at>?2",
            params![invite_id, now()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(db_error)?;
    let Some((status, Some(claim_hash), Some(name), role)) = row else {
        return Err(Error::new("pairing_changed"));
    };
    if status != "pending" {
        return Err(Error::new("pairing_changed"));
    }
    let device_id = token(16);
    let now = now();
    tx.execute(
        "INSERT INTO devices VALUES(?1,?2,?3,?4,?5,?6)",
        params![device_id, name, role, claim_hash, now, now + DEVICE_TTL],
    )
    .map_err(db_error)?;
    // The phone may need a moment to collect its cookie when approved near expiry;
    // the invitation stays bound to its claim, so it cannot pair a second phone.
    tx.execute(
        "UPDATE invitations SET status='approved',device_id=?1,expires_at=max(expires_at,?2) WHERE id=?3",
        params![device_id, now + 60, invite_id],
    )
    .map_err(db_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (DeviceStore, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("video-devices-{}", token(8)));
        (DeviceStore::open(&dir).unwrap(), dir)
    }

    #[test]
    fn host_invitation_requires_confirmation_and_revocation_ends_access() {
        let (mut store, dir) = store();
        let invite = store.invite("https://h.example:8443", None, Role::Member).unwrap();
        let claim = token(32);
        let pending = store.claim(&invite.id, &invite.token, &claim, Some(" iPhone ")).unwrap();
        assert_eq!(pending.status, "pending");
        assert!(store.authenticate(Some(&claim)).is_none());
        assert_eq!(store.listing(None).unwrap().invitations[0].name.as_deref(), Some("iPhone"));
        store.decide(None, &invite.id, true).unwrap();
        let device = store.status(&invite.id, &claim).unwrap().device.unwrap();
        assert_eq!(device.role, "member");
        // A second phone cannot reuse the link.
        assert_eq!(store.claim(&invite.id, &invite.token, &token(32), Some("x")).unwrap_err().code, "pairing_used");
        store.revoke(None, &device.id).unwrap();
        assert!(store.authenticate(Some(&claim)).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn owner_invitations_self_approve_and_owners_manage_members() {
        let (mut store, dir) = store();
        let invite = store.invite("https://h.example", None, Role::Owner).unwrap();
        let claim = token(32);
        let owner = store.claim(&invite.id, &invite.token, &claim, Some("Mac")).unwrap().device.unwrap();
        assert_eq!(owner.role, "owner");
        let member = store.invite("https://h.example", Some(&owner.id), Role::Owner).unwrap();
        let phone = token(32);
        store.claim(&member.id, &member.token, &phone, Some("Phone")).unwrap();
        assert_eq!(store.decide(None, &member.id, true).unwrap_err().code, "forbidden");
        store.decide(Some(&owner.id), &member.id, true).unwrap();
        let phone_device = store.authenticate(Some(&phone)).unwrap();
        assert_eq!(phone_device.role, "member");
        assert_eq!(store.invite("https://h.example", Some(&phone_device.id), Role::Member).unwrap_err().code, "forbidden");
        assert_eq!(store.revoke(Some(&owner.id), &owner.id).unwrap_err().code, "last_owner");
        assert!(store.authenticate(Some(&token(32))).is_none());
        assert!(public_origin("http://h.example").is_err() && public_origin("https://h.example/x").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
