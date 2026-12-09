//! The in-memory key/value store.
//!
//! Each database is a `HashMap` guarded by a mutex so that many client threads
//! can share it. Expired keys are removed lazily, whenever they are touched or
//! when the database is scanned.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

struct Entry {
    value: Vec<u8>,
    expires_at: Option<Instant>,
}

impl Entry {
    fn is_expired(&self, now: Instant) -> bool {
        matches!(self.expires_at, Some(deadline) if deadline <= now)
    }
}

/// Result of asking for a key's remaining lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ttl {
    /// The key does not exist.
    Missing,
    /// The key exists but has no expiry.
    Persistent,
    /// The key exists and expires in this many milliseconds.
    Milliseconds(u64),
}

#[derive(Default)]
pub struct Database {
    data: HashMap<Vec<u8>, Entry>,
}

impl Database {
    fn purge_key(&mut self, key: &[u8]) {
        let expired = match self.data.get(key) {
            Some(entry) => entry.is_expired(Instant::now()),
            None => false,
        };
        if expired {
            self.data.remove(key);
        }
    }

    fn purge_expired(&mut self) {
        let now = Instant::now();
        self.data.retain(|_, entry| !entry.is_expired(now));
    }

    pub fn get(&mut self, key: &[u8]) -> Option<&[u8]> {
        self.purge_key(key);
        self.data.get(key).map(|entry| entry.value.as_slice())
    }

    /// Insert or replace a value, optionally with an expiry.
    pub fn set(&mut self, key: Vec<u8>, value: Vec<u8>, ttl: Option<Duration>) {
        let expires_at = ttl.and_then(|ttl| Instant::now().checked_add(ttl));
        self.data.insert(key, Entry { value, expires_at });
    }

    /// Replace a value while preserving an existing expiry (used by INCR,
    /// APPEND, ... just like Redis does).
    pub fn set_keep_ttl(&mut self, key: Vec<u8>, value: Vec<u8>) {
        let now = Instant::now();
        match self.data.get_mut(&key) {
            Some(entry) if !entry.is_expired(now) => entry.value = value,
            _ => {
                self.data.insert(
                    key,
                    Entry {
                        value,
                        expires_at: None,
                    },
                );
            }
        }
    }

    pub fn del(&mut self, key: &[u8]) -> bool {
        self.purge_key(key);
        self.data.remove(key).is_some()
    }

    pub fn exists(&mut self, key: &[u8]) -> bool {
        self.get(key).is_some()
    }

    /// Set (or clear) a key's expiry. Returns `false` if the key is missing.
    pub fn set_expire(&mut self, key: &[u8], expires_at: Option<Instant>) -> bool {
        self.purge_key(key);
        match self.data.get_mut(key) {
            Some(entry) => {
                entry.expires_at = expires_at;
                true
            }
            None => false,
        }
    }

    /// Remove a key's expiry. Returns `true` only if an expiry was removed.
    pub fn persist(&mut self, key: &[u8]) -> bool {
        self.purge_key(key);
        match self.data.get_mut(key) {
            Some(entry) if entry.expires_at.is_some() => {
                entry.expires_at = None;
                true
            }
            _ => false,
        }
    }

    pub fn ttl(&mut self, key: &[u8]) -> Ttl {
        self.purge_key(key);
        match self.data.get(key) {
            None => Ttl::Missing,
            Some(entry) => match entry.expires_at {
                None => Ttl::Persistent,
                Some(deadline) => {
                    let now = Instant::now();
                    if deadline <= now {
                        Ttl::Missing
                    } else {
                        Ttl::Milliseconds((deadline - now).as_millis() as u64)
                    }
                }
            },
        }
    }

    pub fn keys(&mut self, pattern: &[u8]) -> Vec<Vec<u8>> {
        self.purge_expired();
        self.data
            .keys()
            .filter(|key| glob_match(pattern, key))
            .cloned()
            .collect()
    }

    pub fn len(&mut self) -> usize {
        self.purge_expired();
        self.data.len()
    }

    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    pub fn expires_count(&mut self) -> usize {
        self.purge_expired();
        self.data
            .values()
            .filter(|entry| entry.expires_at.is_some())
            .count()
    }

    pub fn clear(&mut self) {
        self.data.clear();
    }
}

/// Shared server state: all databases plus a few counters used by INFO.
pub struct Shared {
    pub databases: Vec<Mutex<Database>>,
    pub started_at: Instant,
    pub commands_processed: AtomicU64,
    pub connected_clients: AtomicUsize,
}

impl Shared {
    pub fn new(database_count: usize) -> Self {
        let database_count = database_count.max(1);
        Shared {
            databases: (0..database_count)
                .map(|_| Mutex::new(Database::default()))
                .collect(),
            started_at: Instant::now(),
            commands_processed: AtomicU64::new(0),
            connected_clients: AtomicUsize::new(0),
        }
    }

    /// Lock one database, recovering from a poisoned mutex instead of
    /// panicking (a panicked client handler should not take the server down).
    pub fn lock_db(&self, index: usize) -> MutexGuard<'_, Database> {
        self.databases[index]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Minimal glob matcher supporting `*`, `?` and `\` escapes.
pub fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some(b'*') => {
            let mut rest = 1;
            while rest < pattern.len() && pattern[rest] == b'*' {
                rest += 1;
            }
            if rest == pattern.len() {
                return true;
            }
            (0..=text.len()).any(|skip| glob_match(&pattern[rest..], &text[skip..]))
        }
        Some(b'?') => !text.is_empty() && glob_match(&pattern[1..], &text[1..]),
        Some(b'\\') if pattern.len() > 1 => {
            !text.is_empty() && text[0] == pattern[1] && glob_match(&pattern[2..], &text[1..])
        }
        Some(byte) => !text.is_empty() && text[0] == *byte && glob_match(&pattern[1..], &text[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_reads_values() {
        let mut db = Database::default();
        db.set(b"foo".to_vec(), b"bar".to_vec(), None);
        assert_eq!(db.get(b"foo"), Some(b"bar".as_slice()));
        assert_eq!(db.get(b"missing"), None);
        assert!(db.del(b"foo"));
        assert!(!db.del(b"foo"));
    }

    #[test]
    fn expires_keys() {
        let mut db = Database::default();
        db.set(
            b"foo".to_vec(),
            b"bar".to_vec(),
            Some(Duration::from_millis(10)),
        );
        assert_eq!(db.get(b"foo"), Some(b"bar".as_slice()));
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(db.get(b"foo"), None);
        assert_eq!(db.ttl(b"foo"), Ttl::Missing);
    }

    #[test]
    fn reports_ttl_states() {
        let mut db = Database::default();
        db.set(b"foo".to_vec(), b"bar".to_vec(), None);
        assert_eq!(db.ttl(b"foo"), Ttl::Persistent);

        db.set_expire(b"foo", Some(Instant::now() + Duration::from_secs(5)));
        match db.ttl(b"foo") {
            Ttl::Milliseconds(ms) => assert!(ms > 4_000 && ms <= 5_000),
            other => panic!("unexpected ttl: {other:?}"),
        }

        assert!(db.persist(b"foo"));
        assert_eq!(db.ttl(b"foo"), Ttl::Persistent);
    }

    #[test]
    fn set_keep_ttl_preserves_expiry() {
        let mut db = Database::default();
        db.set(b"n".to_vec(), b"1".to_vec(), Some(Duration::from_secs(10)));
        db.set_keep_ttl(b"n".to_vec(), b"2".to_vec());
        assert!(matches!(db.ttl(b"n"), Ttl::Milliseconds(ms) if ms > 9_000));
        assert_eq!(db.get(b"n"), Some(b"2".as_slice()));
    }

    #[test]
    fn glob_matching() {
        assert!(glob_match(b"*", b"anything"));
        assert!(glob_match(b"user:*", b"user:42"));
        assert!(!glob_match(b"user:*", b"post:42"));
        assert!(glob_match(b"h?llo", b"hello"));
        assert!(!glob_match(b"h?llo", b"heello"));
        assert!(glob_match(b"\\*", b"*"));
        assert!(!glob_match(b"\\*", b"x"));
    }
}
