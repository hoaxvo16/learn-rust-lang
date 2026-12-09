# Chapter 5 — Command dispatch

> Goal: understand how a list of arguments becomes an action, how errors are
> handled in Redis style, and how to add a new command from start to finish
> yourself.

## Table of Contents

1. [Dispatch architecture](#1-dispatch-architecture)
2. [`execute` and `dispatch`](#2-execute-and-dispatch)
3. [Error model: `Result<Value, String>`](#3-error-model-resultvalue-string)
4. [Helpers: `one_arg`, `parse_i64`, `wrong_args`](#4-helpers-one_arg-parse_i64-wrong_args)
5. [Parsing SET and its options](#5-parsing-set-and-its-options)
6. [INCR and overflow checks](#6-incr-and-overflow-checks)
7. [SELECT and per-connection state](#7-select-and-per-connection-state)
8. [Adding a command yourself: GETDEL](#8-adding-a-command-yourself-getdel)
9. [Table of existing commands](#9-table-of-existing-commands)
10. [Exercises](#10-exercises)

## 1. Dispatch architecture

```mermaid
flowchart LR
    A["server::handle_client<br/>Vec<Vec<u8>>"] --> B["command::execute"]
    B --> C{"dispatch: match on name"}
    C -->|"PING / ECHO"| D["reply directly"]
    C -->|"GET / SET / INCR..."| E["lock_db + store operation"]
    C -->|"SELECT"| F["change the connection's db_index"]
    C -->|"INFO"| G["read counters + each DB"]
    C -->|"no match"| H["Err(unknown command)"]
    D --> I["Value"]
    E --> I
    F --> I
    G --> I
    H --> J["Value::Error"]
```

The command layer is the "service layer": it knows nothing about TCP, only
`&Shared`, `db_index`, and `args`.

## 2. `execute` and `dispatch`

```rust
// src/command.rs
pub fn execute(shared: &Shared, db_index: &mut usize, args: &[Vec<u8>]) -> Value {
    match dispatch(shared, db_index, args) {
        Ok(value) => value,
        Err(message) => Value::error(message),
    }
}
```

Splitting them into two functions has a reason:

- `dispatch` uses `?` and returns `Result<Value, String>` → concise code.
- `execute` converts errors into `Value::Error` in the correct RESP format.

If merged into one, every branch would have to build `Value::Error` itself,
repeating code and inviting mistakes.

```rust
fn dispatch(shared: &Shared, db_index: &mut usize, args: &[Vec<u8>]) -> Result<Value, String> {
    let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
    let rest = &args[1..];

    match name.as_str() {
        "PING" => match rest.len() {
            0 => Ok(Value::pong()),
            1 => Ok(Value::bulk(rest[0].clone())),
            _ => Err(wrong_args("ping")),
        },
        // ...
        _ => Err(format!(
            "ERR unknown command '{}'",
            String::from_utf8_lossy(&args[0])
        )),
    }
}
```

Java comparison:

```java
switch (name.toUpperCase()) {
    case "PING" -> ping(rest);
    case "GET" -> get(rest);
    // ...
    default -> throw new CommandException("unknown command");
}
```

Difference: `match` on `&str` does not need `equals`, and the `_` arm is required.
`Result` replaces exceptions.

📌 The command name is uppercased **once** at the start of dispatch. Every later
comparison uses `name.as_str()`. Do not uppercase repeatedly inside each branch.

## 3. Error model: `Result<Value, String>`

In the project, a command error is a **message sent straight to the client**:

```rust
Err("ERR syntax error".to_string())
Err("ERR value is not an integer or out of range".to_string())
Err(format!("ERR unknown command '{}'", raw))
```

Why use `String` instead of an error enum?

- Every error at this layer goes out to the client as `-ERR ...`.
- No error classification is needed for different handling.
- Less boilerplate for a learning project.

For a larger project, an enum is better:

```rust
enum CommandError {
    WrongArgs(&'static str),
    Syntax,
    NotInteger,
    UnknownCommand(String),
}
// impl Display -> return the RESP message
```

General principle (same as Java): **structured errors if the caller needs to
classify them; message-style errors if they are only displayed**.

### Redis error format

| Situation | Message |
|-----------|---------|
| Wrong number of arguments | `ERR wrong number of arguments for 'get' command` |
| Unrecognized option | `ERR syntax error` |
| Value is not a number | `ERR value is not an integer or out of range` |
| Overflow | `ERR increment or decrement would overflow` |
| Bad DB index | `ERR DB index is out of range` |
| Unknown command | `ERR unknown command 'foo'` |

## 4. Helpers: `one_arg`, `parse_i64`, `wrong_args`

```rust
fn one_arg<'a>(args: &'a [Vec<u8>], command: &str) -> Result<&'a [u8], String> {
    if args.len() != 1 {
        return Err(wrong_args(command));
    }
    Ok(&args[0])
}

fn parse_i64(bytes: &[u8]) -> Result<i64, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "ERR value is not an integer or out of range".to_string())?;
    text.trim()
        .parse::<i64>()
        .map_err(|_| "ERR value is not an integer or out of range".to_string())
}

fn wrong_args(command: &str) -> String {
    format!(
        "ERR wrong number of arguments for '{}' command",
        command.to_ascii_lowercase()
    )
}
```

Usage example:

```rust
"GET" => {
    let key = one_arg(rest, "get")?;   // key: &[u8]
    ...
}
```

📌 `one_arg` returns `&[u8]` **borrowed** from `args`, not copied. That is why the
`'a` lifetime is needed. Returning `Vec<u8>` would waste a copy.

## 5. Parsing SET and its options

`SET` is the most syntactically complex command:

```text
SET key value [NX | XX] [EX seconds | PX milliseconds | KEEPTTL]
```

```mermaid
flowchart TD
    A["SET key value ..."] --> B{"At least 2 args?"}
    B -- No --> ERR1["ERR wrong number of arguments"]
    B -- Yes --> C["Take key, value"]
    C --> D["Walk the remaining options"]
    D --> E{"Option?"}
    E -- "NX" --> F["nx = true"]
    E -- "XX" --> G["xx = true"]
    E -- "KEEPTTL" --> H["keep_ttl = true"]
    E -- "EX/PX" --> I{"Valid number > 0?"}
    I -- No --> ERR2["ERR invalid expire time"]
    I -- Yes --> J["ttl = Duration"]
    E -- "other" --> ERR3["ERR syntax error"]
    F --> K["Check for conflicts"]
    G --> K
    H --> K
    J --> K
    K --> L{"nx && xx?"}
    L -- Yes --> ERR3
    L -- No --> M["lock DB, check existence"]
    M --> N{"nx && key exists?"}
    N -- Yes --> NULL["return null (do not set)"]
    N -- No --> O{"xx && key does not exist?"}
    O -- Yes --> NULL
    O -- No --> P["set / set_keep_ttl"]
    P --> OK["+OK"]
```

Real code:

```rust
// src/command.rs — the set() function
let mut ttl: Option<Duration> = None;
let mut nx = false;
let mut xx = false;
let mut keep_ttl = false;

let mut index = 2;
while index < rest.len() {
    let option = String::from_utf8_lossy(&rest[index]).to_ascii_uppercase();
    match option.as_str() {
        "NX" => { nx = true; index += 1; }
        "XX" => { xx = true; index += 1; }
        "KEEPTTL" => { keep_ttl = true; index += 1; }
        "EX" | "PX" => {
            let argument = rest.get(index + 1).ok_or_else(|| "ERR syntax error".to_string())?;
            let amount = parse_i64(argument)
                .map_err(|_| "ERR value is not an integer or out of range".to_string())?;
            if amount <= 0 {
                return Err("ERR invalid expire time in 'set' command".to_string());
            }
            ttl = Some(if option == "EX" {
                Duration::from_secs(amount as u64)
            } else {
                Duration::from_millis(amount as u64)
            });
            index += 2;
        }
        _ => return Err("ERR syntax error".to_string()),
    }
}

if nx && xx || keep_ttl && ttl.is_some() {
    return Err("ERR syntax error".to_string());
}
```

Observations:

- `index += 1` or `+= 2` depending on whether the option takes an argument.
- `rest.get(index + 1)` returns an `Option`, avoiding a panic when an argument is
  missing.
- Conflicts are checked **after** parsing, because all flags must be known first.
- `set()` is a separate function because its body is fairly long — easier to read
  than stuffing it into `match`.

### NX/XX behavior

```rust
let mut db = shared.lock_db(db_index);
let exists = db.exists(&key);

if nx && exists || xx && !exists {
    return Ok(Value::null_bulk());
}

if keep_ttl {
    db.set_keep_ttl(key, value);
} else {
    db.set(key, value, ttl);
}
Ok(Value::ok())
```

- `SET k v NX` on an existing key → **do not set**, return null.
- `SET k v XX` on a missing key → **do not set**, return null.
- Exactly like Redis, the client distinguishes this via the `(nil)` reply.

⚠️ **Deadlock check**: this code holds the `db` lock while calling `exists` and
`set`. That is OK because it does not lock another DB. But if you later add logic
that needs a second DB lock, drop `db` first (using a scope) to avoid lock-order
deadlocks.

## 6. INCR and overflow checks

```rust
// src/command.rs — the increment() function
let current = match db.get(key) {
    Some(bytes) => parse_i64(bytes)?,
    None => 0,
};
let updated = current
    .checked_add(step)
    .ok_or_else(|| "ERR increment or decrement would overflow".to_string())?;

db.set_keep_ttl(key.clone(), updated.to_string().into_bytes());
Ok(Value::Integer(updated))
```

- `checked_add` returns an `Option`; overflow → `None` → error. Equivalent to
  `Math.addExact`, which throws `ArithmeticException`.
- `set_keep_ttl` preserves the key's TTL.
- `updated.to_string().into_bytes()` converts the number into `Vec<u8>`.

`DECRBY` with a negative amount: `DECRBY k -5` = increment by 5. The code handles
this with:

```rust
let step = if name.starts_with("DECR") {
    amount.checked_neg().ok_or_else(...)?
} else {
    amount
};
```

`checked_neg` handles the case `amount == i64::MIN` (whose sign cannot be flipped).

📌 Java developers often forget overflow. Rust **panics on overflow in debug mode by
default**, but the project uses `checked_*` to return an error instead — matching
Redis semantics.

## 7. SELECT and per-connection state

```rust
"SELECT" => {
    let index = one_arg(rest, "select")
        .and_then(parse_i64)
        .map_err(|_| "ERR value is not an integer or out of range".to_string())?;
    if index < 0 || index as usize >= shared.databases.len() {
        return Err("ERR DB index is out of range".to_string());
    }
    *db_index = index as usize;
    Ok(Value::ok())
}
```

- `db_index: &mut usize` comes from `handle_client` and is **not** part of `Shared`.
- Therefore each connection has its own "current DB", exactly like Redis.
- `one_arg` reports a wrong-argument error; `and_then(parse_i64)` chains the parse.

```mermaid
sequenceDiagram
    participant C1 as Client 1
    participant C2 as Client 2
    participant S as Shared

    C1->>S: SELECT 1
    Note over C1: db_index = 1
    C1->>S: SET foo bar
    Note over S: writes to DB 1
    C2->>S: GET foo
    Note over C2: db_index = 0
    S-->>C2: nil (DB 0 has no foo)
```

## 8. Adding a command yourself: GETDEL

We will add `GETDEL key` — return the value and then delete the key (available in
Redis 6.2+). This is a sample exercise to get familiar with the process.

### Step 1 — Describe the behavior

```text
GETDEL key
- If the key exists: return the bulk value, delete the key.
- If it does not exist: return null bulk.
- Wrong number of args: wrong number of arguments error.
```

### Step 2 — Add it to `dispatch`

In `src/command.rs`, add a branch before `_`:

```rust
"GETDEL" => {
    let key = one_arg(rest, "getdel")?;
    let mut db = shared.lock_db(*db_index);
    let value = db.get(key).map(|value| value.to_vec());
    if value.is_some() {
        db.del(key);
    }
    Ok(match value {
        Some(value) => Value::bulk(value),
        None => Value::null_bulk(),
    })
}
```

Borrow note: `db.get(key)` returns a reference; you must `to_vec()` before calling
`db.del` (because `del` needs `&mut db`). If you write:

```rust
let value = db.get(key);       // borrows db
db.del(key);                   // ERROR: db is still borrowed
```

the compiler reports `E0502`. The fix is `to_vec()` as above.

### Step 3 — Write a test

In `tests/integration.rs`:

```rust
#[test]
fn getdel_returns_value_and_deletes() {
    let mut client = Client::connect(start_server());
    client.send(&["SET", "k", "v"]);
    assert_eq!(client.send(&["GETDEL", "k"]), Reply::Bulk("v".into()));
    assert_eq!(client.send(&["GET", "k"]), Reply::Null);
    assert_eq!(client.send(&["GETDEL", "k"]), Reply::Null);
}
```

### Step 4 — Run and check

```bash
cargo test getdel
cargo run -- --port 6380
# another terminal:
redis-cli -p 6380 SET k v
redis-cli -p 6380 GETDEL k
redis-cli -p 6380 GET k
```

### Checklist when adding a command

- [ ] There is a branch in `dispatch`, with the name uppercased.
- [ ] Argument count is validated with `one_arg` or a `rest.len()` check.
- [ ] Data types are validated with `parse_i64` if needed.
- [ ] The DB is locked exactly once; release the lock before heavy work if any.
- [ ] Return the correct `Value` type (Simple/Bulk/Integer/Array/Error).
- [ ] At least 1 test for the happy path + 1 test for an error.
- [ ] Update the command table in `README.md` and in this chapter.

## 9. Table of existing commands

| Group | Commands | Notes |
|-------|----------|-------|
| Connection | `PING`, `ECHO`, `QUIT` | `QUIT` is handled in `server.rs` |
| Handshake | `HELLO`, `CLIENT`, `COMMAND`, `CONFIG`, `RESET` | Enough for `redis-cli` to work |
| String | `GET`, `SET`, `SETNX`, `GETSET`, `MSET`, `MGET`, `APPEND`, `STRLEN` | `SET` supports EX/PX/NX/XX/KEEPTTL |
| Counter | `INCR`, `DECR`, `INCRBY`, `DECRBY` | Overflow-safe |
| Key | `DEL`, `UNLINK`, `EXISTS`, `TYPE`, `KEYS`, `DBSIZE`, `FLUSHDB`, `FLUSHALL` | `UNLINK` is an alias of `DEL` |
| Expiry | `EXPIRE`, `PEXPIRE`, `TTL`, `PTTL`, `PERSIST` | Does not support NX/XX/GT/LT flags |
| Server | `SELECT`, `INFO` | `SELECT` changes the connection's DB |

## 10. Exercises

1. **GETDEL** as described, without looking at the sample code.
2. **RENAME key newkey**: return an error if the source key does not exist; delete
   the destination if it exists; preserve the TTL. Hint: you need a new `Database`
   method.
3. **GETEX key [EX n | PERSIST]**: get the value and optionally change the TTL.
4. **EXPIRE flags**: add `NX`, `XX`, `GT`, `LT` to `EXPIRE`. Start by reading the
   real Redis command documentation.
5. **Refactor**: move `String` errors to a `CommandError` enum and implement
   `Display`. Make sure the messages sent to clients do not change (tests still
   pass).
6. **Case-insensitive test**: make sure `get`, `Get`, and `GET` all work; write an
   integration test.

Next: [Chapter 6 — TCP server & concurrency](./06-tcp-server-and-concurrency.md).
