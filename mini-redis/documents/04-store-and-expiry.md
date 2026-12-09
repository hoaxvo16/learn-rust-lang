# Chapter 4 — Store & expiry

> Goal: understand the data layer — `HashMap`, how TTL is represented, the lazy
> expiration mechanism, glob matching, and how `Mutex` makes shared data safe.

## Table of Contents

1. [Data model](#1-data-model)
2. [Why keys/values are `Vec<u8>`](#2-why-keysvalues-are-vecu8)
3. [Entry and expiry](#3-entry-and-expiry)
4. [Lazy expiration](#4-lazy-expiration)
5. [set, set_keep_ttl, and key operations](#5-set-set_keep_ttl-and-key-operations)
6. [The TTL enum and its states](#6-the-ttl-enum-and-its-states)
7. [Glob matching for KEYS](#7-glob-matching-for-keys)
8. [Shared, Mutex, and poisoning](#8-shared-mutex-and-poisoning)
9. [Atomic counters](#9-atomic-counters)
10. [Exercises](#10-exercises)

## 1. Data model

```mermaid
classDiagram
    class Shared {
        +databases: Vec
        +started_at: Instant
        +commands_processed: AtomicU64
        +connected_clients: AtomicUsize
        +lock_db(index) MutexGuard
        +new(count) Shared
    }

    class Database {
        -data: HashMap
        +get(key) Option
        +set(key, value, ttl)
        +set_keep_ttl(key, value)
        +del(key) bool
        +exists(key) bool
        +set_expire(key, expires_at) bool
        +persist(key) bool
        +ttl(key) Ttl
        +keys(pattern) Vec
        +len() usize
        +clear()
    }

    class Entry {
        +value: Vec
        +expires_at: Option
        +is_expired(now) bool
    }

    class Ttl {
        <<enumeration>>
        Missing
        Persistent
        Milliseconds(u64)
    }

    Shared "1" --> "1..*" Database : wrapped in Mutex
    Database "1" --> "*" Entry : data
    Database ..> Ttl : returns
```

Concept map:

| Rust | Role | Java analogue |
|------|------|---------------|
| `Shared` | The entire server state | Singleton bean |
| `Database` | One Redis "DB" (0..15) | One `Map` instance |
| `Entry` | A value plus its expiry | `CacheEntry` |
| `HashMap<Vec<u8>, Entry>` | Hash table | `HashMap<byte[], Entry>` |

⚠️ Java's `HashMap<byte[], V>` is **wrong** because `byte[]` uses identity hashing,
not content comparison. Rust's `HashMap<Vec<u8>, V>` is correct because `Vec<u8>`
implements `Hash` and `Eq` by content — like `List<Byte>` but more efficient.

## 2. Why keys/values are `Vec<u8>`

```rust
// src/store.rs
pub struct Database {
    data: HashMap<Vec<u8>, Entry>,
}
```

Reasons:

1. **Binary-safe**: Redis allows keys/values to contain any byte (`\0`, `\xFF`, ...).
2. **No UTF-8 dependency**: clients can store images, protobuf, serialized objects.
3. **Hash/Eq by content**: `Vec<u8>` compares byte by byte.

If you used `String`, you would have to:

- Validate UTF-8 every time data arrives.
- Be unable to store binary data.
- Pay for conversion back and forth.

Reading a command name is the only exception — names are always ASCII, so they are
converted temporarily:

```rust
// src/command.rs
let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
```

## 3. Entry and expiry

```rust
// src/store.rs
struct Entry {
    value: Vec<u8>,
    expires_at: Option<Instant>,
}

impl Entry {
    fn is_expired(&self, now: Instant) -> bool {
        matches!(self.expires_at, Some(deadline) if deadline <= now)
    }
}
```

- `expires_at: Option<Instant>`: `None` = never expires; `Some(t)` = expires at `t`.
- Use `Instant` (monotonic clock) instead of `SystemTime`. `Instant` is unaffected
  when the OS clock changes — correct for measuring deadlines.
- `is_expired` receives `now` from outside, making it easy to test (independent of
  real time).

Java equivalent:

```java
record Entry(byte[] value, Optional<Instant> expiresAt) {
    boolean isExpired(Instant now) {
        return expiresAt.map(t -> !t.isAfter(now)).orElse(false);
    }
}
```

📌 Passing `now` into a function instead of calling `Instant::now()` inside is a
testability technique worth learning. The project uses both styles:
`is_expired(now)` (easy to test) and `purge_key` calling `Instant::now()`
(convenient).

## 4. Lazy expiration

mini-redis does **not run a timer** to scan for expired keys. Instead, a key is
checked whenever it is touched, and cleaned up when the whole DB is scanned.

```mermaid
flowchart TD
    A["Client sends GET key"] --> B["Database::get"]
    B --> C["purge_key(key)"]
    C --> D{"Key in the map?"}
    D -- No --> E["Do nothing"]
    D -- Yes --> F{"expires_at <= now?"}
    F -- Yes --> G["remove(key)"]
    G --> H["get returns None -> client receives $-1"]
    F -- Not yet --> I["leave as is"]
    E --> H
    I --> J["return value -> client receives bulk string"]
```

```rust
// src/store.rs
fn purge_key(&mut self, key: &[u8]) {
    let expired = match self.data.get(key) {
        Some(entry) => entry.is_expired(Instant::now()),
        None => false,
    };
    if expired {
        self.data.remove(key);
    }
}
```

When a full scan is needed (KEYS, DBSIZE), use `retain`:

```rust
fn purge_expired(&mut self) {
    let now = Instant::now();
    self.data.retain(|_, entry| !entry.is_expired(now));
}
```

`retain` ~ `Map.removeIf` in Java, but it operates in place without creating an
intermediate collection.

### Pros / cons

| Pros | Cons |
|------|------|
| No timer thread needed | Expired keys still occupy RAM until touched |
| Simple, fewer bugs | `DBSIZE`/`KEYS` must scan to be accurate |
| No periodic lock contention | On large datasets, scanning can be slow |

Real Redis combines **lazy** and **active expiry** (periodically sampling keys).
Chapter 08 proposes an exercise to add active expiry.

## 5. set, set_keep_ttl, and key operations

### set — overwrite, set a new TTL

```rust
// src/store.rs
pub fn set(&mut self, key: Vec<u8>, value: Vec<u8>, ttl: Option<Duration>) {
    let expires_at = ttl.and_then(|ttl| Instant::now().checked_add(ttl));
    self.data.insert(key, Entry { value, expires_at });
}
```

- Takes `key`/`value` **owned** (`Vec<u8>`), because they are stored long-term.
- `ttl: Option<Duration>` — `None` = no expiration.
- `checked_add` avoids a panic when the TTL is too large.
- `HashMap::insert` returns the old value; the project ignores it (but it could be
  used for `GETSET`).

### set_keep_ttl — keep the old TTL

Used by `INCR` and `APPEND`: modify the value but do **not** reset the expiry.

```rust
// src/store.rs
pub fn set_keep_ttl(&mut self, key: Vec<u8>, value: Vec<u8>) {
    let now = Instant::now();
    match self.data.get_mut(&key) {
        Some(entry) if !entry.is_expired(now) => entry.value = value,
        _ => {
            self.data.insert(key, Entry { value, expires_at: None });
        }
    }
}
```

Two branches:

1. The key exists and has not expired → only change `value`, keep `expires_at`.
2. Otherwise (missing or expired) → create a new entry with **no expiry**.

📌 This is exactly Redis semantics: `INCR` on a key with a TTL does not lose the TTL.

### del, exists, set_expire, persist

```rust
pub fn del(&mut self, key: &[u8]) -> bool {
    self.purge_key(key);
    self.data.remove(key).is_some()
}

pub fn exists(&mut self, key: &[u8]) -> bool {
    self.get(key).is_some()
}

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
```

Note that `persist` returns `true` **only when** the key exists **and** has a TTL —
exactly like Redis returning `1`. `set_expire` returns `false` if the key does not
exist.

## 6. The TTL enum and its states

```rust
pub enum Ttl {
    Missing,          // key does not exist        -> TTL -2
    Persistent,       // key has no expiry         -> TTL -1
    Milliseconds(u64) // remaining milliseconds
}
```

```mermaid
stateDiagram-v2
    [*] --> Missing: key does not exist yet
    Missing --> Persistent: SET without EX/PX
    Persistent --> Milliseconds: EXPIRE / SET EX
    Milliseconds --> TtlExpired: time runs out
    TtlExpired --> Missing: purge
    Milliseconds --> Persistent: PERSIST
    Missing --> Persistent: SET
```

Reading the TTL:

```rust
// src/store.rs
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
```

`(deadline - now)` is a `Duration`; `.as_millis()` returns `u128`, cast with `as u64`.

📌 Returning an enum from the store layer instead of the numbers `-1`/`-2` makes the
command layer easier to read and avoids "magic numbers". Only the command layer
converts it to a number for the client.

## 7. Glob matching for KEYS

`KEYS user:*` needs pattern matching. The project implements a small recursive
matcher:

```rust
// src/store.rs
pub fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some(b'*') => {
            let mut rest = 1;
            while rest < pattern.len() && pattern[rest] == b'*' {
                rest += 1;                       // collapse consecutive '*'
            }
            if rest == pattern.len() {
                return true;                     // trailing '*' matches everything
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
```

```mermaid
flowchart TD
    A["glob_match(pattern, text)"] --> B{"pattern empty?"}
    B -- Yes --> C{"text empty?"}
    C -- Yes --> OK1["true"]
    C -- No --> NO1["false"]
    B -- No --> D{"First character?"}
    D -- "'*'" --> E["Try matching the rest against every suffix of text"]
    D -- "'?'" --> F["Match exactly 1 byte, then recurse"]
    D -- "'\\'" --> G["Match the next byte literally"]
    D -- "any other byte" --> H["First byte must match, then recurse"]
    E --> RESULT["true / false"]
    F --> RESULT
    G --> RESULT
    H --> RESULT
```

Two clever tricks:

- Collapse consecutive `**` to avoid redundant recursion.
- `*` tries every `skip` position — simple, accepting O(n²) for a small project.

⚠️ With complex patterns, the recursion can get deep. Redis uses an iterative
algorithm with backtracking. This is an advanced exercise in chapter 08.

## 8. Shared, Mutex, and poisoning

```rust
pub struct Shared {
    pub databases: Vec<Mutex<Database>>,
    pub started_at: Instant,
    pub commands_processed: AtomicU64,
    pub connected_clients: AtomicUsize,
}
```

```rust
pub fn lock_db(&self, index: usize) -> MutexGuard<'_, Database> {
    self.databases[index]
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
```

### Why wrap each DB in a Mutex?

- Many client threads access it concurrently.
- `Mutex` ensures only one thread mutates a given DB at a time.
- Different DBs (0..15) can be accessed in parallel — reducing contention compared
  with a single global lock.

### What is poisoning?

If a thread **panics while holding the lock**, the mutex is marked "poisoned".
Subsequent `lock()` calls return `Err(PoisonError)`.

The project chooses **recovery**:

```rust
.unwrap_or_else(|poisoned| poisoned.into_inner())
```

`into_inner()` retrieves the guard even though it was poisoned, letting the server
keep running. This is a reasonable choice for an in-memory cache: one client
panicking should not bring down the whole server.

For financial data, you might prefer to **fail fast** (panic) rather than continue
with potentially inconsistent state.

### Comparison with Java

| Java | Rust |
|------|------|
| `synchronized` method | No direct equivalent |
| `ReentrantLock` | `Mutex<T>` (not reentrant!) |
| Guard via `try/finally` | Guard dropped automatically (RAII) |
| `Hashtable`/`Collections.synchronizedMap` | `Mutex<HashMap>` |
| `ConcurrentHashMap` | Not in std; use a crate or sharding |

📌 `std::sync::Mutex` is **not reentrant**. If a function holding the lock calls
another function that locks the same DB → deadlock. In `command.rs`, each command
locks only once and does not call other commands, so it is safe.

## 9. Atomic counters

```rust
shared.commands_processed.fetch_add(1, Ordering::Relaxed);
shared.connected_clients.fetch_add(1, Ordering::Relaxed);
```

- `fetch_add` ~ `AtomicLong.incrementAndGet()`.
- `Ordering::Relaxed` = no barrier needed; only the final number must be correct.
- Used for `INFO` statistics, not business logic.

For Java developers: this is `LongAdder`/`AtomicLong`, but with explicit memory
ordering. If you are only counting, `Relaxed` is enough.

## 10. Exercises

1. **Add `RANDOMKEY`**: return a random live key. Hint: `keys(b"*")` then pick using
   `Instant::now().elapsed().subsec_nanos()`.
2. **Active expiry**: add a `purge_expired` function called every N seconds from a
   background thread. You need `Arc<Shared>`; be careful with locking.
3. **Count expires**: `INFO` already shows `expires=`; explain how `expires_count`
   works.
4. **Advanced glob**: support `[abc]` and `[a-z]`. Write the test first, then the
   code.
5. **Exact TTL**: modify `ttl()` to return `Ttl::Missing` when less than 1ms remains
   instead of returning `Milliseconds(0)`. Compare with real Redis behavior.
6. **Small benchmark**: write a test that times 100k `set` + `get` operations (use
   `Instant`). No library needed.

Next: [Chapter 5 — Command dispatch](./05-command-dispatch.md).
