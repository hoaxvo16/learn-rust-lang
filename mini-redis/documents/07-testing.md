# Chapter 7 — Testing

> Goal: understand how the project is tested at two levels — unit tests for pure
> logic and integration tests for the whole server over TCP — then write tests for
> a new feature yourself.

## Table of Contents

1. [The project's test pyramid](#1-the-projects-test-pyramid)
2. [Running tests and useful commands](#2-running-tests-and-useful-commands)
3. [Unit tests in the same file](#3-unit-tests-in-the-same-file)
4. [Testing the RESP parser](#4-testing-the-resp-parser)
5. [Testing store & expiry](#5-testing-store--expiry)
6. [Integration tests over TCP](#6-integration-tests-over-tcp)
7. [Comparison with JUnit](#7-comparison-with-junit)
8. [Asynchronous and time-based tests](#8-asynchronous-and-time-based-tests)
9. [Exercises](#9-exercises)

## 1. The project's test pyramid

```mermaid
flowchart TB
    subgraph L3["Integration — tests/integration.rs"]
        I["10 end-to-end tests<br/>real server + real TCP"]
    end
    subgraph L2["Unit — in src/resp.rs, src/store.rs"]
        U1["7 RESP parser/encoder tests"]
        U2["6 store, TTL, glob tests"]
    end
    subgraph L1["cargo test"]
        C["Run everything in parallel"]
    end
    I --> U1
    I --> U2
    U1 --> C
    U2 --> C
```

| Level | Location | What is tested | Count |
|-------|----------|----------------|-------|
| Unit | `#[cfg(test)] mod tests` in `src/*.rs` | Pure functions, no I/O | 13 |
| Integration | `tests/integration.rs` | The whole server over a socket | 10 |
| Doc test | `///` comments containing code | Documentation examples | 0 (currently) |

Principle: **test pure logic with unit tests; test end-to-end behavior with
integration tests**. Do not use integration tests to test every parser branch — slow
and hard to debug.

## 2. Running tests and useful commands

```bash
cargo test                      # everything
cargo test --lib                # only unit tests in the library
cargo test --test integration   # only integration tests
cargo test expiry               # only tests whose name contains "expiry"
cargo test -- --nocapture       # show test stdout
cargo test --release            # optimized build (use for benchmarks)
cargo test -- --test-threads=1  # run serially (debug races)
```

Sample output:

```text
running 13 tests
test resp::tests::parses_inline_command ... ok
...
test result: ok. 13 passed; 0 failed
```

📌 Test names in Rust are `snake_case` functions; no class, no `@Test` annotation.

## 3. Unit tests in the same file

Rust places tests **in the same file** as the code, inside a special module:

```rust
// src/store.rs (end of file)
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_reads_values() {
        let mut db = Database::default();
        db.set(b"foo".to_vec(), b"bar".to_vec(), None);
        assert_eq!(db.get(b"foo"), Some(b"bar".as_slice()));
        assert_eq!(db.get(b"missing"), None);
    }
}
```

Explanation:

- `#[cfg(test)]` — the module is compiled only when running tests; it is not in the
  binary.
- `use super::*;` — import everything from the parent module so `Database`, `Ttl`,
  etc. are in scope.
- `#[test]` — marks a test function. The test harness finds it automatically.
- Tests run **in parallel** by default; each test should be independent.

Compared with Java:

```java
class DatabaseTest {
    @Test
    void storesAndReadsValues() { ... }
}
```

Rust does not need an enclosing class; the test module plays that role.

## 4. Testing the RESP parser

The parser takes `R: BufRead`, so tests use `Cursor<&[u8]>` instead of a socket:

```rust
// src/resp.rs
fn command(input: &[u8]) -> Vec<Vec<u8>> {
    let mut reader = Cursor::new(input);
    read_command(&mut reader).unwrap().unwrap()
}

#[test]
fn parses_multibulk_command() {
    let input = b"*2\r\n$4\r\nPING\r\n$5\r\nhello\r\n";
    assert_eq!(command(input), vec![b"PING".to_vec(), b"hello".to_vec()]);
}

#[test]
fn rejects_broken_bulk() {
    let mut reader = Cursor::new(b"*1\r\n$4\r\nPINGXX");
    assert!(matches!(read_command(&mut reader), Err(ReadError::Protocol(_))));
}
```

```mermaid
flowchart LR
    A["sample bytes"] --> B["Cursor"]
    B --> C["read_command"]
    C --> D["Vec<Vec<u8>>"]
    D --> E["assert_eq!"]
    C -->|error| F["matches!(.., Err(Protocol))"]
```

Why use `Cursor`:

- No network needed, so tests run extremely fast.
- Exact control over input bytes, including EOF in the middle.
- The same `read_command` function is used in tests and production → tests exercise
  real code.

📌 This is the benefit of the generic `R: BufRead` from chapter 2: **dependency
inversion** for testing.

## 5. Testing store & expiry

```rust
// src/store.rs
#[test]
fn expires_keys() {
    let mut db = Database::default();
    db.set(b"foo".to_vec(), b"bar".to_vec(), Some(Duration::from_millis(10)));
    assert_eq!(db.get(b"foo"), Some(b"bar".as_slice()));
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(db.get(b"foo"), None);
    assert_eq!(db.ttl(b"foo"), Ttl::Missing);
}
```

Notes:

- Sleep 20ms for a 10ms TTL — a ×2 safety margin to avoid flakiness on slow
  machines.
- You can test `Ttl::Milliseconds` without sleeping by checking a range:

```rust
match db.ttl(b"foo") {
    Ttl::Milliseconds(ms) => assert!(ms > 4_000 && ms <= 5_000),
    other => panic!("unexpected ttl: {other:?}"),
}
```

- `assert!(cond, "message {x:?}")` prints debug info on failure.

⚠️ Time-dependent tests are always at risk of flakiness. A better approach
(exercise): let `ttl` accept `now: Instant` or use a `Clock` trait to inject fake
time.

A pure glob test, no time involved:

```rust
#[test]
fn glob_matching() {
    assert!(glob_match(b"*", b"anything"));
    assert!(glob_match(b"user:*", b"user:42"));
    assert!(!glob_match(b"user:*", b"post:42"));
    assert!(glob_match(b"h?llo", b"hello"));
    assert!(glob_match(b"\\*", b"*"));
}
```

## 6. Integration tests over TCP

`tests/integration.rs` is a **separate crate** that can only see the library's
public API.

### Step 1 — start a server on a random port

```rust
fn start_server() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().unwrap().port();
    let shared = Arc::new(Shared::new(16));
    thread::spawn(move || {
        let _ = server::serve(listener, shared);
    });
    port
}
```

- Port `0` → the OS picks a free port.
- Each test calls `start_server()` separately → **no shared state**, safe to run in
  parallel.
- The server thread lives until the test process ends.

### Step 2 — write a client

```rust
struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Client {
    fn connect(port: u16) -> Self { ... }

    fn send(&mut self, args: &[&str]) -> Reply {
        let mut request = format!("*{}\r\n", args.len()).into_bytes();
        for arg in args {
            request.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
            request.extend_from_slice(arg.as_bytes());
            request.extend_from_slice(b"\r\n");
        }
        self.writer.write_all(&request).unwrap();
        self.writer.flush().unwrap();
        read_reply(&mut self.reader)
    }
}
```

### Step 3 — decode replies into an enum

```rust
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(String),
    Null,
    Array(Vec<Reply>),
}

fn read_reply(reader: &mut BufReader<TcpStream>) -> Reply {
    let line = read_line(reader);
    let prefix = line.chars().next().expect("reply must not be empty");
    let rest = &line[prefix.len_utf8()..];

    match prefix {
        '+' => Reply::Simple(rest.to_string()),
        '-' => Reply::Error(rest.to_string()),
        ':' => Reply::Int(rest.parse().unwrap()),
        '$' => { /* read the length, read bytes, Null if -1 */ }
        '*' => { /* read the count, recurse for each element */ }
        other => panic!("unexpected reply prefix '{other}'"),
    }
}
```

The nice part: `Reply` is a Rust enum with `derive(PartialEq)` → comparisons with
`assert_eq!` are very concise:

```rust
assert_eq!(
    client.send(&["MGET", "a", "missing", "b"]),
    Reply::Array(vec![
        Reply::Bulk("1".into()),
        Reply::Null,
        Reply::Bulk("2".into()),
    ])
);
```

### Step 4 — the test

```rust
#[test]
fn set_get_del() {
    let mut client = Client::connect(start_server());

    assert_eq!(client.send(&["GET", "missing"]), Reply::Null);
    assert_eq!(client.send(&["SET", "foo", "bar"]), Reply::Simple("OK".into()));
    assert_eq!(client.send(&["GET", "foo"]), Reply::Bulk("bar".into()));
    assert_eq!(client.send(&["DEL", "foo"]), Reply::Int(1));
    assert_eq!(client.send(&["GET", "foo"]), Reply::Null);
}
```

```mermaid
sequenceDiagram
    autonumber
    participant T as Test
    participant L as Listener :0
    participant S as Server thread
    participant C as Client

    T->>L: bind 127.0.0.1:0
    L-->>T: port (e.g. 54321)
    T->>S: thread::spawn(serve)
    T->>C: connect(54321)
    C->>S: *3 SET foo bar
    S-->>C: +OK
    C->>S: *2 GET foo
    S-->>C: $3 bar
    C-->>T: Reply::Bulk("bar")
    T->>T: assert_eq!
```

## 7. Comparison with JUnit

| JUnit | Rust |
|-------|------|
| `@Test` | `#[test]` |
| test class | `mod tests` (or a file in `tests/`) |
| `assertEquals(expected, actual)` | `assert_eq!(expected, actual)` |
| `assertTrue(x)` | `assert!(x)` |
| `assertThrows(E.class, ...)` | `matches!(result, Err(E::...))` or `#[should_panic]` |
| `assertInstanceOf(T.class, x)` | `matches!(x, Value::Integer(_))` |
| `fail("msg")` | `panic!("msg")` |
| `@BeforeEach` | a normal setup function / `Default` |
| `@Disabled` | `#[ignore]` |
| Maven Surefire | `cargo test` |
| `assertEquals` on objects | requires `#[derive(PartialEq)]` |

Example of asserting an error type:

```rust
match client.send(&["INCR", "text"]) {
    Reply::Error(message) => assert!(message.starts_with("ERR")),
    other => panic!("expected error, got {other:?}"),
}
```

There is no `assertThrows` as concise as JUnit's; pattern matching is more explicit.

### `#[should_panic]`

Test that code **must panic**:

```rust
#[test]
#[should_panic(expected = "out of range")]
fn panics_on_bad_index() {
    let v = vec![1, 2, 3];
    let _ = v[10];
}
```

The project does not use this, because the server should not panic on input.

## 8. Asynchronous and time-based tests

Integration tests use real sockets, so they must:

1. **Wait for the server to be ready**: here `serve` receives an already-bound
   listener, so once `start_server` returns the port, the socket is already
   listening — no startup sleep needed.
2. **Wait for expiry**: use sleep with a safety margin.

```rust
client.send(&["SET", "ephemeral", "value", "PX", "40"]);
thread::sleep(Duration::from_millis(80));
assert_eq!(client.send(&["GET", "ephemeral"]), Reply::Null);
```

Notes:

- Do not use `sleep(40ms)` right at the TTL — slow CI machines can be flaky.
- Prefer a ×2 margin.
- Avoid sleep entirely in tests unrelated to time.

### Tests that touch real time

If you want precise tests, refactor to inject a clock:

```rust
trait Clock { fn now(&self) -> Instant; }
```

This is an advanced exercise, not required for this project.

## 9. Exercises

1. **GETDEL test**: write integration tests for `GETDEL` (chapter 5) — happy path,
   missing key, wrong number of args.
2. **Parser edge case**: add a unit test for inline quotes with `\n` and `\t`
   escapes.
3. **TTL boundary**: test that `TTL` right after `EXPIRE` returns -1 when the key
   has no expiry, and -2 when the key does not exist.
4. **Protocol error**: use a raw `TcpStream` to send `*1\r\n$4\r\nPINGXX`, assert
   you receive `-ERR Protocol error` and the connection is closed (the next read
   returns 0 bytes).
5. **Concurrency test**: spawn 10 threads, each running `INCR counter` 100 times,
   assert the final result is 1000. This is an important test proving `Mutex`
   works.
6. **Glob table**: write a test table (pattern, text, expected) and loop with a
   `for`; add `[abc]` cases if you implemented them in chapter 4.
7. **Refactor the test client**: move `Client`/`Reply` to `tests/common/mod.rs` for
   reuse when adding new test files.

Next: [Chapter 8 — Exercises & roadmap](./08-exercises-and-roadmap.md).
