//! Relay state that must survive restarts: accounts (from payments), monthly
//! traffic per account, and processed payment events. Kept in one JSON file;
//! small enough for the first thousands of users.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Account {
    /// Payment provider customer id.
    pub customer: String,
    /// Paid until (unix seconds).
    pub expires: i64,
    /// `active`, `canceled` or `refunded`.
    pub status: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    pub month: String,
    pub bytes: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    accounts: HashMap<String, Account>,
    #[serde(default)]
    customers: HashMap<String, String>,
    #[serde(default)]
    sessions: HashMap<String, String>,
    #[serde(default)]
    usage: HashMap<String, Usage>,
    #[serde(default)]
    events: VecDeque<String>,
}

pub struct Store {
    path: Option<PathBuf>,
    data: Mutex<Data>,
    dirty: AtomicBool,
}

/// `YYYY-MM` (UTC) for a unix time.
pub fn month(unix: i64) -> String {
    // Civil-from-days (Howard Hinnant).
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}")
}

impl Store {
    pub fn open(path: Option<PathBuf>) -> Self {
        let data = path.as_ref().and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        Self { path, data: Mutex::new(data), dirty: AtomicBool::new(false) }
    }

    pub fn flush(&self) {
        let Some(path) = &self.path else { return };
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let bytes = serde_json::to_vec(&*self.data.lock().unwrap()).unwrap_or_default();
        let temporary = path.with_extension("tmp");
        if std::fs::write(&temporary, bytes).and_then(|_| std::fs::rename(&temporary, path)).is_err() {
            self.dirty.store(true, Ordering::SeqCst);
        }
    }

    fn change<T>(&self, f: impl FnOnce(&mut Data) -> T) -> T {
        let result = f(&mut self.data.lock().unwrap());
        self.dirty.store(true, Ordering::SeqCst);
        result
    }

    pub fn account(&self, id: &str) -> Option<Account> {
        self.data.lock().unwrap().accounts.get(id).cloned()
    }

    /// A license id is refused once its account was canceled or refunded.
    pub fn revoked(&self, id: &str) -> bool {
        self.account(id).is_some_and(|a| a.status != "active")
    }

    /// Records a payment event id; false if it was already handled.
    pub fn first_time(&self, event: &str) -> bool {
        self.change(|data| {
            if data.events.iter().any(|e| e == event) {
                return false;
            }
            data.events.push_back(event.to_string());
            while data.events.len() > 2_000 {
                data.events.pop_front();
            }
            true
        })
    }

    /// Account id for a customer, created on first payment.
    pub fn account_for(&self, customer: &str) -> String {
        self.change(|data| {
            let id = data.customers.entry(customer.to_string())
                .or_insert_with(|| {
                    use sha2::{Digest, Sha256};
                    format!("acct_{}", &hex::encode(Sha256::digest(customer.as_bytes()))[..20])
                }).clone();
            data.accounts.entry(id.clone()).or_insert_with(|| Account {
                customer: customer.to_string(), expires: 0, status: "active".into(),
            });
            id
        })
    }

    pub fn extend(&self, id: &str, until: i64) {
        self.change(|data| {
            if let Some(account) = data.accounts.get_mut(id) {
                account.expires = account.expires.max(until);
                account.status = "active".into();
            }
        });
    }

    pub fn end(&self, id: &str, status: &str, now: i64) {
        self.change(|data| {
            if let Some(account) = data.accounts.get_mut(id) {
                account.status = status.into();
                account.expires = account.expires.min(now);
            }
        });
    }

    pub fn customer_account(&self, customer: &str) -> Option<String> {
        self.data.lock().unwrap().customers.get(customer).cloned()
    }

    pub fn remember_session(&self, session: &str, id: &str) {
        self.change(|data| data.sessions.insert(session.to_string(), id.to_string()));
    }

    pub fn session_account(&self, session: &str) -> Option<String> {
        self.data.lock().unwrap().sessions.get(session).cloned()
    }

    /// Adds relay traffic for this month.
    pub fn add_usage(&self, id: &str, bytes: u64, now: i64) {
        let current = month(now);
        self.change(|data| {
            let usage = data.usage.entry(id.to_string()).or_default();
            if usage.month != current {
                *usage = Usage { month: current, bytes: 0 };
            }
            usage.bytes += bytes;
        });
    }

    pub fn usage(&self, id: &str, now: i64) -> u64 {
        let current = month(now);
        self.data.lock().unwrap().usage.get(id).filter(|u| u.month == current).map(|u| u.bytes).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_accounts_usage() {
        assert_eq!(month(0), "1970-01");
        assert_eq!(month(1_798_329_600), "2026-12"); // 2026-12-27
        assert_eq!(month(951_782_400), "2000-02"); // 2000-02-29
        let store = Store::open(None);
        let id = store.account_for("cus_1");
        assert_eq!(store.account_for("cus_1"), id);
        store.extend(&id, 500);
        assert!(!store.revoked(&id));
        store.add_usage(&id, 10, 1_798_329_600);
        store.add_usage(&id, 5, 1_798_329_600);
        assert_eq!(store.usage(&id, 1_798_329_600), 15);
        assert_eq!(store.usage(&id, 1_800_000_000), 0);
        assert!(store.first_time("evt_1") && !store.first_time("evt_1"));
        store.end(&id, "refunded", 100);
        assert!(store.revoked(&id) && store.account(&id).unwrap().expires == 100);
    }
}
