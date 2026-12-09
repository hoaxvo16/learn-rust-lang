# Chapter 2 — Rust for Java developers

> Goal: give you enough Rust to read and modify mini-redis. Every concept is tied
> to a real piece of code in the project. If you already know Java, this chapter is
> mostly about "translating" your mental model into Rust.

## Table of Contents

1. [struct, enum, impl — replacing class](#1-struct-enum-impl--replacing-class)
2. [Ownership — the most important concept](#2-ownership--the-most-important-concept)
3. [Borrowing — lending instead of copying](#3-borrowing--lending-instead-of-copying)
4. [String, &str, Vec<u8>](#4-string-str-vecu8)
5. [Option instead of null](#5-option-instead-of-null)
6. [Result and the ? operator](#6-result-and-the--operator)
7. [Pattern matching](#7-pattern-matching)
8. [Traits — interfaces, but more powerful](#8-traits--interfaces-but-more-powerful)
9. [Generics and trait bounds](#9-generics-and-trait-bounds)
10. [Lifetimes](#10-lifetimes)
11. [Closures and iterators](#11-closures-and-iterators)
12. [Modules, crates, visibility](#12-modules-crates-visibility)
13. [Thread, Arc, Mutex](#13-thread-arc-mutex)
14. [Macros and derive](#14-macros-and-derive)
15. [Exercises](#15-exercises)

## 1. struct, enum, impl — replacing class

Java bundles data and behavior into one `class`. Rust splits them into two:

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

- `struct` declares **data** only.
- `impl` declares **behavior** (methods).
- There is no special constructor; you usually write a `new` function or use a
  struct literal.
- There is no inheritance. To share behavior, use `trait` (section 8).

### Rust enums are different from Java enums

A Java enum is just a set of constants. A Rust enum can **carry data**, close to a
`sealed interface` plus multiple `record`s:

```rust
// src/store.rs
pub enum Ttl {
    Missing,
    Persistent,
    Milliseconds(u64),
}
```

```java
// The closest equivalent in Java 17+
sealed interface Ttl permits Missing, Persistent, Milliseconds {}
record Missing() implements Ttl {}
record Persistent() implements Ttl {}
record Milliseconds(long ms) implements Ttl {}
```

Using the Rust enum:

```rust
// src/command.rs (trimmed)
let remaining = match db.ttl(key) {
    Ttl::Missing => -2,
    Ttl::Persistent => -1,
    Ttl::Milliseconds(ms) => (ms / 1000) as i64,
};
```

`match` must handle **every arm** — the compiler errors if one is missing. This is
a big advantage over Java's `switch` or `instanceof`.

📌 **Lesson**: use enums to model "one of several states". You will see this pattern
all over Rust: `Option`, `Result`, `Ttl`, `ReadError`.

## 2. Ownership — the most important concept

Java has a GC. Rust has no GC; it manages memory through **ownership** and a
**borrow checker** that runs at compile time.

Three rules:

1. Every value has **exactly one owner**.
2. When the owner goes out of scope, the value is **dropped** (freed) deterministically.
3. You can **move** or **borrow**, but there are never two owners.

```mermaid
flowchart TD
    A["Value created<br/>let s = String::from(...)"] --> B["s is the only owner"]
    B -->|"assign to another variable<br/>let t = s"| C["move: t becomes owner, s is no longer usable"]
    B -->|"pass &s"| D["borrow: read-only loan, s is still usable"]
    B -->|"pass &mut s"| E["mutable borrow: only one borrower at a time"]
    C --> F["last owner drops -> memory is freed"]
    D --> F
    E --> F
```

Move example:

```rust
let name = String::from("redis");
let other = name;          // move
// println!("{name}");     // ERROR: name has been moved
println!("{other}");       // OK
```

In Java, `other = name` only copies the reference, so both point to the same
object. Rust is different: `String` owns a heap buffer, so the ownership is
transferred instead of copying.

### Seen in the project

```rust
// src/command.rs — the key is cloned before being stored
"SETNX" => {
    let mut db = shared.lock_db(*db_index);
    if db.exists(&rest[0]) {
        Ok(Value::Integer(0))
    } else {
        db.set(rest[0].clone(), rest[1].clone(), None);
        Ok(Value::Integer(1))
    }
}
```

`rest[0]` is a `Vec<u8>` inside `args`. To put the key into a `HashMap`, we need an
independently owned `Vec<u8>` → `.clone()`. But `db.exists(&rest[0])` only
**borrows**, so no clone is needed.

⚠️ **Java trap**: don't clone everything just to be safe. Clone = copy the actual
data. Rule of thumb: only clone when you need long-lived ownership (storing in a
collection, sending to a thread); otherwise pass `&T`.

### When to use `.clone()`?

| Situation | What to do |
|-----------|------------|
| Temporary read inside a function | `&value` |
| Return data from a function | `value.to_vec()` or return owned |
| Store in a `HashMap`/struct | `.clone()` or move |
| Send into a closure/thread | move or `Arc` |

In the project, replies like `Value::Bulk(Some(value.to_vec()))` clone because
`db` holds the lock; we cannot return a reference that outlives the lock.

## 3. Borrowing — lending instead of copying

```rust
fn strlen(db: &mut Database, key: &[u8]) -> usize {
    db.get(key).map(|v| v.len()).unwrap_or(0)
}
```

- `&T` — shared reference (read-only borrow); many can exist at once.
- `&mut T` — exclusive reference (mutable borrow); **only one** at a time.
- `&self` / `&mut self` — a method borrowing the struct itself.

The golden rule (borrow checker):

```mermaid
flowchart LR
    A["Want to access a value"] --> B{"Read only?"}
    B -->|Yes| C["Use &T<br/>many readers in parallel OK"]
    B -->|No| D["Use &mut T<br/>exclusive; no concurrent reads/writes"]
    C --> E["Compiler checks at compile time"]
    D --> E
    E --> F["No data races"]
```

Example in `store.rs`:

```rust
pub fn get(&mut self, key: &[u8]) -> Option<&[u8]> {
    self.purge_key(key);
    self.data.get(key).map(|entry| entry.value.as_slice())
}
```

- `&mut self` because `purge_key` may remove a key from the map.
- It returns `Option<&[u8]>` — a reference borrowed from `self`. Therefore the
  caller cannot mutate the database while holding this reference. The compiler
  guarantees safety.

Errors like this are normal when you are learning:

```text
error[E0502]: cannot borrow `db` as mutable because it is also borrowed as immutable
```

The usual fix is: copy/`to_vec()` the data you need, or narrow the reference's
scope (use a `{ }` block).

📌 **Tip for reading Rust code**: looking at `&self`/`&mut self` tells you whether
the method mutates data. Looking at `&T`/`&mut T` in parameters tells you whether a
function intends to read or write.

## 4. String, &str, Vec<u8>

Rust has several "string" types, which confuses Java developers:

| Type | Owned? | When to use | Java analogue |
|------|--------|-------------|---------------|
| `String` | Yes, heap | Strings you need to own and can mutate | `String` |
| `&str` | No, a view | Read-only parameters, literals | `String` (view) |
| `Vec<u8>` | Yes | Binary data, protocol | `byte[]` |
| `&[u8]` | No | Read-only binary parameters | `byte[]` view |

mini-redis chooses **`Vec<u8>` for keys and values** because Redis is binary-safe.
A client can store images, protobuf, or the byte `0x00`. Using `String` would force
UTF-8 handling and lose data.

```rust
// src/store.rs
pub fn set(&mut self, key: Vec<u8>, value: Vec<u8>, ttl: Option<Duration>) {
    ...
}
```

To read a command name, convert temporarily to text:

```rust
// src/command.rs
let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
```

- `from_utf8_lossy` — converts bytes to text, replacing invalid bytes with `�`
  instead of panicking. Suitable for comparing command names.
- `to_ascii_uppercase` — only touches ASCII, ignoring complex Unicode.

⚠️ **Trap**: do not use `String` for Redis values. Keep `Vec<u8>`.

## 5. Option instead of null

Rust has **no null** (no safe null). A value that may be absent is represented by
`Option<T>`:

```rust
pub enum Option<T> {
    Some(T),
    None,
}
```

```rust
// src/store.rs
pub fn get(&mut self, key: &[u8]) -> Option<&[u8]> {
    ...
}
```

Handling it:

```rust
// src/command.rs
match db.get(key) {
    Some(value) => Value::bulk(value.to_vec()),
    None => Value::null_bulk(),
}
```

Common helpers:

| Rust | Meaning | Java analogue |
|------|---------|---------------|
| `option.unwrap()` | Get the value, **panic** on None | `Optional.get()` (throws) |
| `option.unwrap_or(0)` | Get or use a default | `orElse(0)` |
| `option.map(f)` | Transform if Some | `map` |
| `option.and_then(f)` | Flat-map | `flatMap` |
| `if let Some(v) = option` | Handle Some | `ifPresent` |
| `option.is_some()` | Has a value? | `isPresent()` |

An `and_then` example in `set`:

```rust
// src/store.rs
let expires_at = ttl.and_then(|ttl| Instant::now().checked_add(ttl));
```

`checked_add` returns `Option<Instant>` (None on overflow). `and_then` chains two
Options: if `ttl` is `Some`, it calls the function, and the result is still an
`Option`.

📌 In the project, the client receives a "null bulk" (`$-1`) when the key does not
exist — exactly per the Redis protocol. `Value::Bulk(None)` is that representation.

## 6. Result and the ? operator

Java uses exceptions for errors. Rust uses the **value** `Result<T, E>`:

```rust
pub enum Result<T, E> {
    Ok(T),
    Err(E),
}
```

Throwing an exception = returning `Err(e)`; catching an exception = `match` or `?`.

### Defining errors as enums

```rust
// src/resp.rs
pub enum ReadError {
    Io(io::Error),
    Protocol(String),
}
```

Java equivalent:

```java
sealed interface ReadError permits IoError, ProtocolError {}
record IoError(IOException cause) implements ReadError {}
record ProtocolError(String message) implements ReadError {}
```

### `?` — "on error, return immediately"

```rust
// src/resp.rs
let line = read_line(reader)?.ok_or_else(|| protocol("unexpected end of input"))?;
```

`?` works like:

```rust
let line = match read_line(reader) {
    Ok(v) => v,
    Err(e) => return Err(e.into()),
};
```

It also calls `.into()` automatically to convert to the function's error type,
thanks to the `From` trait.

### Implementing the error traits

```rust
// src/resp.rs (trimmed)
impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        ReadError::Io(error)
    }
}

impl std::fmt::Display for ReadError { ... }
impl std::error::Error for ReadError { ... }
```

- `Display` ~ `toString()` / `getMessage()`.
- `std::error::Error` ~ `Throwable`, allowing it to be used as a standard error.
- `From` lets `?` convert error types automatically.

In `command.rs`, errors are represented simply as `String` (the message sent back
to the client), while I/O errors use `io::Error`. This is a pragmatic choice for a
small project.

### When to panic?

`unwrap()`, `expect()`, and indexing `args[0]` will **panic** (crash the thread) if
something is wrong. In the server, a panic in one client thread does not kill the
process, but it is still a crude way to handle things. Rules:

- Input from the network → **never trust it** → use `Result`.
- An internal invariant already checked → `unwrap()` is acceptable (for example,
  lock poisoning is handled with `unwrap_or_else`).
- Tests → `unwrap()`/`expect()` freely.

## 7. Pattern matching

```rust
// src/server.rs
let args = match resp::read_command(&mut reader) {
    Ok(Some(args)) => args,
    Ok(None) => return Ok(()),                 // EOF
    Err(ReadError::Io(error)) => return Err(error),
    Err(ReadError::Protocol(message)) => {
        let reply = Value::error(format!("ERR Protocol error: {message}"));
        ...
        return Ok(());
    }
};
```

Compared with Java:

```java
// Java
if (result.isPresent()) { ... }
else if (result.isEmpty()) { ... }
// or instanceof pattern matching
```

Rust merges all of this into `match`, and the compiler checks exhaustiveness.

Common forms:

```rust
// if let: only care about one branch
if let Some(value) = db.get(key) { ... }

// matches!: check a pattern, return bool
matches!(self.expires_at, Some(deadline) if deadline <= now)

// guard clause in match
match self.data.get_mut(&key) {
    Some(entry) if entry.expires_at.is_some() => { ... }
    _ => false,
}
```

`matches!` appears often in the project:

```rust
// src/resp.rs
if matches!(line[index], b'"' | b'\'') { ... }
```

📌 The `Some(x) if condition` pattern (match guard) is very powerful, equivalent to
`instanceof` + `if` in Java but more concise.

## 8. Traits — interfaces, but more powerful

```rust
pub trait Summary {
    fn summarize(&self) -> String;
}
```

Compared with Java interfaces:

| Java | Rust |
|------|------|
| `interface` | `trait` |
| `implements` | `impl Trait for Type` |
| default method | method with a body in the trait |
| no built-in generics for primitives | blanket impl for every `T: Bound` |
| interface + null | trait object `dyn Trait` |

A real example: `Value::bulk` accepts anything convertible into `Vec<u8>`:

```rust
// src/resp.rs
pub fn bulk(data: impl Into<Vec<u8>>) -> Self {
    Value::Bulk(Some(data.into()))
}
```

`impl Into<Vec<u8>>` is "impl trait in argument position" — equivalent to:

```rust
pub fn bulk<T: Into<Vec<u8>>>(data: T) -> Self { ... }
```

Thanks to this you can call `Value::bulk("OK")`, `Value::bulk(vec)`, and
`Value::bulk(&[1, 2, 3])`.

A `dyn` example:

```rust
// src/resp.rs
fn source(&self) -> Option<&(dyn std::error::Error + 'static)>
```

`dyn Trait` ~ an "interface type" in Java (dynamic dispatch). `'static` means the
object contains no short-lived references.

⚠️ Rust has no `extends`. To reuse behavior: composition (fields) or default
methods in a trait.

## 9. Generics and trait bounds

Java:

```java
public <T extends Comparable<T>> T max(List<T> list) { ... }
```

Rust:

```rust
fn max<T: Ord>(items: &[T]) -> Option<&T> { ... }
```

- `<T>` declares a generic.
- `T: Ord` is a **trait bound** — `T` must implement `Ord`.
- There are no erased generics: Rust **monomorphizes** (generates code for each
  concrete type), so there is no implicit boxing as in Java.

In the project:

```rust
// src/resp.rs
pub fn read_command<R: BufRead>(reader: &mut R) -> Result<Option<Vec<Vec<u8>>>, ReadError>
```

`R: BufRead` means any type that reads with buffering — `BufReader<TcpStream>`,
`Cursor<&[u8]>` in tests, and so on. That is why unit tests for RESP parsing do not
need a socket.

```rust
// tests use Cursor instead of TcpStream
let mut reader = Cursor::new(b"*2\r\n$4\r\nPING\r\n...");
read_command(&mut reader)
```

📌 This is why `read_command` is generic: **it is easy to test**. Remember this tip.

## 10. Lifetimes

A lifetime is a label describing how long a reference lives. The compiler usually
infers it; you only write it when the relationship between references is unclear.

```rust
// src/command.rs
fn one_arg<'a>(args: &'a [Vec<u8>], command: &str) -> Result<&'a [u8], String> {
    if args.len() != 1 {
        return Err(wrong_args(command));
    }
    Ok(&args[0])
}
```

Read it as: "the returned reference lives at least as long as `args`". Without
`'a`, the compiler does not know what `&args[0]` borrows from.

In Java, everything is a reference and the GC handles lifetime. Rust requires a
compile-time proof.

⚠️ Do not try to learn lifetimes too deeply at first. Let the compiler report
errors and fix them gradually. Most application code only needs simple borrowing.

## 11. Closures and iterators

### Closures ~ lambdas

```rust
// src/server.rs
thread::spawn(move || {
    shared.connected_clients.fetch_add(1, Ordering::Relaxed);
    ...
});
```

- `|| { ... }` is a closure with no parameters.
- `move` transfers ownership of the captured variables into the closure —
  required when the thread may outlive the current function.
- Java lambdas **require** effectively final variables; Rust allows moves and makes
  the intent explicit.

### Iterators ~ Stream API

```rust
// src/store.rs
self.data
    .keys()
    .filter(|key| glob_match(pattern, key))
    .cloned()
    .collect()
```

```java
// Java
data.keySet().stream()
    .filter(key -> globMatch(pattern, key))
    .map(byte[]::clone)
    .collect(Collectors.toList());
```

| Rust | Java Stream |
|------|-------------|
| `.map()` | `.map()` |
| `.filter()` | `.filter()` |
| `.collect()` | `.collect()` |
| `.any()` | `.anyMatch()` |
| `.all()` | `.allMatch()` |
| `.find()` | `.findFirst()` |
| `.sum()` | `.mapToLong().sum()` |

Difference: Rust iterators are **lazy** and zero-cost (they usually compile down to
a plain loop). There is no stream-pipeline overhead as in Java.

A neat example in the project:

```rust
// src/store.rs
(0..=text.len()).any(|skip| glob_match(&pattern[rest..], &text[skip..]))
```

## 12. Modules, crates, visibility

```rust
// src/lib.rs
pub mod command;
pub mod resp;
pub mod server;
pub mod store;
```

- `mod` ~ package.
- `pub` ~ public.
- Default is **private** within a module and its child modules. Java defaults to
  package-private.
- `use` ~ import.
- A **crate** = one compilation unit. The project has 2 crates: a library
  (`lib.rs`) and a binary (`main.rs`).

```rust
// src/main.rs — the binary uses the library crate
use mini_redis::server;
use mini_redis::store::Shared;
```

The `crate::` path is used inside the library:

```rust
// src/command.rs
use crate::resp::Value;
use crate::store::{Shared, Ttl};
```

`crate` ~ "root package" (like an absolute import in Java).

| Java | Rust |
|------|------|
| `package com.foo` | `mod foo` |
| `public` | `pub` |
| package-private | private by default |
| `import` | `use` |
| jar | crate (`lib`) / binary |
| Maven module | workspace member |

## 13. Thread, Arc, Mutex

### Thread

```rust
// src/server.rs
let shared = Arc::clone(&shared);
thread::spawn(move || {
    ...
});
```

- `thread::spawn` returns a `JoinHandle` (which you can ignore).
- The closure must be `move` and `'static` (it cannot borrow local data from the
  calling function).
- A thread panic does not crash the process; only that thread dies.

### Arc — shared ownership

`Arc<T>` is an atomic reference counter. `Arc::clone` increments the count; when the
count reaches 0, `T` is dropped. This is similar to multiple threads holding the
same object in Java, but Rust **does not allow mutation** through `Arc` without
synchronization.

### Mutex — a lock attached to the data

```rust
// src/store.rs
pub struct Shared {
    pub databases: Vec<Mutex<Database>>,
    ...
}

pub fn lock_db(&self, index: usize) -> MutexGuard<'_, Database> {
    self.databases[index]
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
```

- `lock()` returns a `MutexGuard`, which unlocks automatically when the guard goes
  out of scope (RAII).
- No need for `try/finally` as in Java.
- **Poisoning**: if a thread panics while holding the lock, the mutex is "poisoned".
  The project chooses `into_inner()` to keep serving instead of panicking in a
  chain.

```mermaid
flowchart LR
    A["Thread A calls lock_db(0)"] --> B["Holds MutexGuard"]
    B --> C["reads/writes Database"]
    C --> D["guard drops -> unlocks automatically"]
    E["Thread B calls lock_db(0)"] -->|"waits"| B
```

### Atomics — no lock needed for counters

```rust
shared.commands_processed.fetch_add(1, Ordering::Relaxed);
```

- `AtomicU64`, `AtomicUsize` ~ `AtomicLong`.
- `Ordering::Relaxed` is enough for statistic counters (no ordering required with
  other variables).

| Java | Rust |
|------|------|
| `synchronized` | `Mutex<T>` |
| `ReentrantLock` | `Mutex<T>` |
| `AtomicLong` | `AtomicU64` |
| `ConcurrentHashMap` | `Mutex<HashMap>` or the `dashmap` crate |
| `Thread` | `std::thread::spawn` |
| `ExecutorService` | not in std; use threads or Tokio |

📌 Note: `Mutex<HashMap>` **serializes all access**, which is worse than
`ConcurrentHashMap`. For mini-redis this is acceptable; chapter 08 suggests
optimizations using sharding or `dashmap`.

## 14. Macros and derive

Macros are "code that generates code". You will encounter several kinds:

| Macro | Effect | Java analogue |
|-------|--------|---------------|
| `println!`, `format!` | Print/format strings | `System.out.printf`, `String.format` |
| `vec![...]` | Create a `Vec` | `List.of(...)` |
| `matches!(x, pattern)` | Check a pattern | `instanceof` |
| `#[derive(Debug)]` | Generate `Debug` impl | `@ToString` (Lombok) |
| `#[derive(Clone)]` | Generate `Clone` impl | hand-written `clone()` |
| `#[derive(Default)]` | Generate a default constructor | empty constructor |
| `#[derive(PartialEq, Eq)]` | Generate comparison | `equals()` |
| `#[cfg(test)]` | Compile only when testing | test source set |

Examples in the project:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ttl { ... }

#[derive(Default)]
pub struct Database { ... }
```

And modern formatting (Rust 2021) lets you embed variables directly:

```rust
eprintln!("client error: {error}");          // instead of "{}", error
format!("ERR unknown command '{}'", name)
```

## 15. Exercises

1. **Ownership**: explain why `db.set(rest[0].clone(), ...)` needs `clone`, while
   `db.exists(&rest[0])` does not.
2. **Option**: write `first_word(s: &str) -> Option<&str>` that returns the first word.
3. **Result**: write `parse_port(s: &str) -> Result<u16, String>`; try it with
   `"6379"`, `"abc"`, and `"70000"`.
4. **Match**: write `describe(ttl: Ttl) -> String` using a `match` with all 3 arms.
5. **Trait**: add a `Default`-like `Database::new()` instead of using
   `Database::default()`.
6. **Lifetime**: explain the `one_arg<'a>` signature; try removing `'a` and see what
   the compiler says.
7. **Iterator**: rewrite the loop `for key in rest { if db.del(key) ... }` using
   iterators + `filter` + `count` (mind the borrowing rules).

Next: [Chapter 3 — RESP protocol](./03-resp-protocol.md).
