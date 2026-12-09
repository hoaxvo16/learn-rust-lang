# Chapter 8 — Exercises & roadmap

> Goal: turn reading code into writing code. This chapter groups exercises by
> level, with acceptance criteria and a path to grow mini-redis into a complete
> project for learning Rust.

## Table of Contents

1. [How to use this chapter](#1-how-to-use-this-chapter)
2. [Overall roadmap](#2-overall-roadmap)
3. [Level 1 — Read, understand, basic operations](#3-level-1--read-understand-basic-operations)
4. [Level 2 — Add string commands](#4-level-2--add-string-commands)
5. [Level 3 — Add new data types](#5-level-3--add-new-data-types)
6. [Level 4 — Persistence](#6-level-4--persistence)
7. [Level 5 — Async & performance](#7-level-5--async--performance)
8. [Level 6 — Pub/Sub & replication](#8-level-6--pubsub--replication)
9. [Suggested 4-week schedule](#9-suggested-4-week-schedule)
10. [Self-assessment criteria](#10-self-assessment-criteria)

## 1. How to use this chapter

For each exercise:

1. Read the **goal** and **acceptance criteria**.
2. Try it yourself first; only open the hints when stuck.
3. Write tests before code (when possible).
4. Run `cargo test` + `cargo clippy` before considering it done.
5. Commit in small steps with clear messages.

Principle: **a new command = one dispatch arm + one store method (if needed) + two
tests (happy path, error)**.

## 2. Overall roadmap

```mermaid
flowchart LR
    P1["Phase 1<br/>Read & run the project"] --> P2["Phase 2<br/>Add string commands"]
    P2 --> P3["Phase 3<br/>Data types: list, hash, set"]
    P3 --> P4["Phase 4<br/>Persistence: RDB / AOF"]
    P4 --> P5["Phase 5<br/>Async Tokio & performance"]
    P5 --> P6["Phase 6<br/>Pub/Sub & replication"]
```

| Phase | Outcome | Difficulty | Rust knowledge |
|-------|---------|------------|----------------|
| 1 | Understand and make small changes | ★ | struct, match, Result |
| 2 | 5–10 new commands | ★★ | borrow, iterator, trait |
| 3 | List/Hash/Set | ★★★ | enums with data, `VecDeque`, `HashSet`, `WRONGTYPE` |
| 4 | Data survives restart | ★★★★ | serde/binary, `fs`, error handling |
| 5 | Better load capacity | ★★★★★ | async/await, Tokio, `Arc<RwLock>` |
| 6 | Many clients receive messages, replicas | ★★★★★ | channels, background tasks, network protocol |

## 3. Level 1 — Read, understand, basic operations

### 1.1 Run and observe

- **Goal**: run the server, connect with `nc`, execute 10 commands.
- **Do**:

```bash
cargo run -- --port 6380
# another terminal
printf 'PING\r\nSET a 1\r\nINCR a\r\nGET a\r\nTTL a\r\nQUIT\r\n' | nc 127.0.0.1 6380
```

- **Acceptance**: you can explain each reply line.

### 1.2 Change the default port

- **Goal**: change `Config::default()` in `src/main.rs` to port 7000.
- **Acceptance**: `cargo run` prints "listening on 127.0.0.1:7000".

### 1.3 Add logging

- **Goal**: log every received command (name + argument count) to stderr.
- **Hint**: in `handle_client`, before `execute`, use
  `eprintln!("command: {}", String::from_utf8_lossy(&args[0]));`.
- **Acceptance**: logs appear, tests still pass.
- **Advanced**: only log when the environment variable `MINI_REDIS_DEBUG=1` is set.

### 1.4 Read and redraw

- **Goal**: redraw the `GET`/`SET` flow without looking at this document.
- **Acceptance**: the diagram has all 4 layers and the data returns back up.

## 4. Level 2 — Add string commands

Each exercise requires: a branch in `dispatch`, input validation, an integration
test, and updating the command table in `README.md`.

### 2.1 GETDEL (required)

- **Behavior**: return the value then delete it; null if missing.
- **Hint**: see chapter 5, section 8. Remember `to_vec()` before `del`.
- **Acceptance**: 3 tests (key exists, no key, wrong args) pass.

### 2.2 RENAME key newkey

- **Behavior**:
  - Source key missing → `-ERR no such key`.
  - Destination exists → overwrite.
  - Preserve the source key's TTL.
- **Hint**: add a `Database::rename` method using `remove` + `insert`; note that
  `HashMap::remove` returns an `Entry` (private → do this inside `store.rs`).
- **Acceptance**: tests for preserved TTL, overwrite, and error.

### 2.3 GETEX key [EX n | PX n | PERSIST]

- **Behavior**: get the value; optionally change the TTL; do not delete the key.
- **Hint**: reuse the EX/PX parsing logic from `SET`, extracting a function
  `parse_expire(args, cmd) -> Result<Option<Duration>, String>`.
- **Acceptance**: `GETEX k PERSIST` makes `TTL k` return -1.

### 2.4 SETEX / PSETEX

- **Behavior**: `SETEX key seconds value`.
- **Hint**: call `db.set(key, value, Some(ttl))`.
- **Acceptance**: test the TTL, test that seconds <= 0 returns an error.

### 2.5 EXPIRE with NX / XX / GT / LT flags

- **Behavior**:
  - `NX`: only set an expiry if the key has none.
  - `XX`: only set an expiry if the key already has one.
  - `GT`: only set if the new expiry is greater than the current one.
  - `LT`: only set if the new expiry is smaller.
- **Acceptance**: test each flag, test that conflicting flags return an error.
- **Challenge**: you need to read the current expiry while holding the lock — avoid
  locking twice.

### 2.6 INCRBYFLOAT

- **Behavior**: add floating-point numbers, store in canonical string form.
- **Hint**: `f64::from_str`, check `is_finite()`; format with `format!("{}", value)`.
- **Acceptance**: `INCRBYFLOAT k 0.1` repeated 10 times gives a sensible result.

## 5. Level 3 — Add new data types

This is a turning point: `Entry.value` is currently `Vec<u8>`. To support
list/hash/set, change it to an enum:

```rust
// Suggested design
enum Data {
    String(Vec<u8>),
    List(VecDeque<Vec<u8>>),
    Hash(HashMap<Vec<u8>, Vec<u8>>),
    Set(HashSet<Vec<u8>>),
}

struct Entry {
    data: Data,
    expires_at: Option<Instant>,
}
```

### 5.1 List

- **Commands**: `LPUSH`, `RPUSH`, `LLEN`, `LPOP`, `RPOP`, `LRANGE key start stop`.
- **Hints**:
  - `VecDeque` gives O(1) push/pop at both ends (Java `ArrayDeque`).
  - `LRANGE` supports negative indexes like Python.
  - `Entry::data` must be `Data::List`; otherwise return
    `-WRONGTYPE Operation against a key holding the wrong kind of value`.
- **Acceptance**: test push/pop, negative ranges, and WRONGTYPE.

### 5.2 Hash

- **Commands**: `HSET`, `HGET`, `HDEL`, `HGETALL`, `HLEN`, `HINCRBY`.
- **Hint**: `HashMap<Vec<u8>, Vec<u8>>`. `HGETALL` returns a flat array
  `[field1, value1, field2, value2, ...]`.
- **Acceptance**: test that duplicate fields overwrite, and that HINCRBY creates a
  new field.

### 5.3 Set

- **Commands**: `SADD`, `SREM`, `SISMEMBER`, `SMEMBERS`, `SCARD`.
- **Hint**: `HashSet<Vec<u8>>`; order is not guaranteed, so tests should sort before
  comparing.
- **Acceptance**: test that adding a duplicate returns 0, and deleting a missing
  member returns 0.

### 5.4 TYPE returns the right answer

- **Behavior**: `TYPE` returns `string`, `list`, `hash`, `set`, or `none`.
- **Hint**: `match entry.data`.
- **Acceptance**: test each type.

### 5.5 Safe refactor

- Changing `Data` will break every existing string command. Strategy:
  1. Add the enum while keeping `get`/`set` working for strings.
  2. Add `get_string_mut` returning `Result<&mut Vec<u8>, WrongType>`.
  3. Migrate commands one at a time, running tests after each step.
- **Acceptance**: all old tests still pass after the refactor.

## 6. Level 4 — Persistence

### 6.1 SAVE / LOAD with a custom binary format

- **Goal**: save the whole DB to a file on `SAVE`, reload on startup.
- **Hints**:
  - Write: magic `MINIREDIS1`, DB count, each key/value (length `u32` + bytes),
    remaining TTL (ms, `u64`, 0 = no expiry).
  - Read: use `BufReader`, `read_exact`.
  - Reconstruct `expires_at` with `Instant::now() + Duration::from_millis(ttl)`.
- **Acceptance**: `SET a 1`, `SAVE`, restart, `GET a` returns `1`.

### 6.2 AOF (append-only file)

- **Goal**: write every write command to a file and replay on startup.
- **Hints**:
  - After each successful command (that changed data), append the original RESP to
    the file.
  - On startup, read the file with `read_command` itself, calling `execute` for each
    command.
  - Only replay write commands (`SET`, `DEL`, `INCR`, ...), not `GET`.
- **Acceptance**: run commands, `kill -9`, restart, data is still there.

```mermaid
flowchart LR
    A["Client: SET a 1"] --> B["execute succeeds"]
    B --> C["append RESP to appendonly.aof"]
    C --> D["restart server"]
    D --> E["replay read_command line by line"]
    E --> F["state restored"]
```

⚠️ Careful: the append must be **flushed to the OS** (`File::sync_data`) for
durability. And replay must be deterministic (for example, `INCR` depends on prior
state — replaying in order works).

## 7. Level 5 — Async & performance

### 7.1 Move to Tokio (separate project)

- **Goal**: rewrite the server using `tokio::net::TcpListener`.
- **Skeleton hint**:

```rust
#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:6379").await.unwrap();
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let shared = shared.clone();
        tokio::spawn(async move {
            handle(socket, shared).await;
        });
    }
}
```

- **Difficulty**: `std::sync::Mutex` in async code can block the executor; use
  `tokio::sync::Mutex` or `RwLock`. `BufReader` needs `AsyncBufReadExt`.
- **Acceptance**: the same integration test suite passes against the async server.

### 7.2 Benchmark

- **Goal**: measure throughput of the threaded vs async versions.
- **Hint**: write a small binary that opens N connections and sends PING
  continuously, timing 5 seconds with `Instant`. Or use `redis-benchmark` if
  available.
- **Acceptance**: a qps table for N = 1, 10, 100 clients.

### 7.3 Reduce lock contention

- **Goal**: replace `Mutex<Database>` with sharding (16 shards/DB) or
  `RwLock`/`dashmap`.
- **Acceptance**: benchmarks improve with many reading clients; tests still pass.

## 8. Level 6 — Pub/Sub & replication

### 8.1 PUBLISH / SUBSCRIBE

- **Commands**: `SUBSCRIBE channel`, `PUBLISH channel message`.
- **Hints**:
  - Each subscriber holds an `mpsc::Sender<Vec<u8>>`; the connection thread reads
    from a `Receiver` and writes to the socket. You need to split reader/writer or
    use `tokio::select!`.
  - `SUBSCRIBE` switches the connection into message-only mode.
- **Acceptance**: 2 clients subscribe, 1 client publishes, both receive the message.

### 8.2 REPLICAOF

- **Goal**: a replica connects to the master, receives the command stream, and
  applies it.
- **Hint**: the master sends every write command to replicas; a replica calls
  `execute`.
- **Acceptance**: write on the master, read on the replica and see the data.

## 9. Suggested 4-week schedule

| Week | Content | Outcome |
|------|---------|---------|
| 1 | Chapters 0–3 + level 1 exercises | Understand architecture, RESP; server runs |
| 2 | Chapters 4–5 + GETDEL, RENAME, SETEX | 5 new commands, full tests |
| 3 | Chapters 6–7 + level 3 (list/hash) | Refactor the `Data` enum, 2 data types |
| 4 | Level 4 or 5 | SAVE/LOAD or a Tokio version |

If you only have 1 hour per day: stretch it to 6–8 weeks, one chapter + one
exercise per week.

## 10. Self-assessment criteria

| Skill | Not yet | Pass | Good |
|-------|---------|------|------|
| Reading Rust code | Need to ask about every line | Read all of `src/` alone | Explain it to someone else |
| Borrow checker | Fix by trial and error | Understand why it errors | Design signatures that avoid cloning |
| Error handling | Use `unwrap` everywhere | Use `?` and error enums | Distinguish client vs system errors |
| Testing | Only run existing tests | Write tests for new code | Write tests first (TDD) |
| Concurrency | Afraid to change it | Understand `Arc`/`Mutex` | Optimize locks, benchmark |
| Design | Copy-paste commands | Extract helpers and methods | Clean data-type enum design |

When you finish level 3 and have at least 20 tests, you are confident enough to read
real Rust projects such as `tokio`, `serde`, or a Rust Redis client.

Next: [Chapter 9 — Java ↔ Rust cheatsheet](./09-java-rust-cheatsheet.md).
