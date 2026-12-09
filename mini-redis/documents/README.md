# Learning Rust through mini-redis

This document series is for **Java developers** who want to learn Rust by reading
and understanding a real project: a mini version of Redis written in Rust using
only the standard library.

The goal is not to teach everything about Rust, but to:

1. Explain the **architecture** of mini-redis so you grasp the big picture.
2. Map Rust concepts onto Java concepts you already know.
3. Walk through **real code** in the project, file by file, function by function.
4. Provide **exercises** so you can modify the code and extend the project yourself.

> All code in these documents is taken from the `mini-redis` project in the same
> directory. As you read, open the corresponding file in `src/` to compare.

## Table of Contents

| # | Document | What you will learn | Suggested time |
|---|----------|---------------------|----------------|
| 0 | [README (this file)](./README.md) | Orientation, learning path, architecture overview | 15 min |
| 1 | [Architecture overview](./01-architecture-overview.md) | Modules, request flow, threading model | 30 min |
| 2 | [Rust for Java developers](./02-rust-for-java-developers.md) | Ownership, borrow, `Option`/`Result`, traits, closures | 60–90 min |
| 3 | [RESP protocol](./03-resp-protocol.md) | Redis protocol, parser, enums, binary safety | 45 min |
| 4 | [Store & expiry](./04-store-and-expiry.md) | `HashMap`, lazy expiry, `Mutex`, glob matching | 45 min |
| 5 | [Command dispatch](./05-command-dispatch.md) | `match`, `Result`, option parsing, adding a new command | 45 min |
| 6 | [TCP server & concurrency](./06-tcp-server-and-concurrency.md) | `TcpListener`, thread-per-client, `Arc`, `Mutex` | 45 min |
| 7 | [Testing](./07-testing.md) | Unit tests, integration tests, a hand-written test client | 30 min |
| 8 | [Exercises & roadmap](./08-exercises-and-roadmap.md) | A path from beginner to advanced | Self-paced |
| 9 | [Java ↔ Rust cheatsheet](./09-java-rust-cheatsheet.md) | Quick reference, common compiler errors | Reference |

## Reading path

```mermaid
flowchart TD
    A["README - Orientation"] --> B["01 - Architecture overview"]
    B --> C["02 - Rust for Java devs"]
    C --> D["03 - RESP protocol"]
    D --> E["04 - Store & expiry"]
    E --> F["05 - Command dispatch"]
    F --> G["06 - TCP & concurrency"]
    G --> H["07 - Testing"]
    H --> I["08 - Exercises & roadmap"]
    I --> J["09 - Cheatsheet (reference)"]
```

Tip: read 01 → 02 first. If you already know basic Rust, jump straight to 03 and
come back to 02 whenever you hit an unfamiliar concept.

## Run the project before reading

```bash
cd mini-redis

cargo build            # build the debug version
cargo test             # run all tests (23 tests)
cargo run              # run the server on 127.0.0.1:6379
cargo run -- --port 6380
```

Try it with `redis-cli` if you have it, or with nothing extra installed:

```bash
printf 'PING\r\nSET name rust\r\nGET name\r\nQUIT\r\n' | nc 127.0.0.1 6379
```

Output:

```text
+PONG
+OK
$4
rust
+OK
```

## Architecture overview

```mermaid
flowchart LR
    subgraph Clients["Clients"]
        CLI["redis-cli"]
        APP["Java / Python app"]
        NC["nc / telnet"]
    end

    subgraph Process["mini-redis process"]
        S["server.rs<br/>TcpListener + accept loop"]
        T1["Thread 1<br/>handle_client"]
        T2["Thread 2<br/>handle_client"]
        TN["Thread N<br/>handle_client"]
        P["resp.rs<br/>decode / encode"]
        C["command.rs<br/>dispatch"]
        ST["store.rs<br/>Shared: 16 Databases, each wrapped in a Mutex"]

        S --> T1
        S --> T2
        S --> TN

        T1 --> P
        T2 --> P
        TN --> P

        P --> C
        C --> ST
        C --> P
        P --> T1
    end

    CLI -->|TCP| S
    APP -->|TCP| S
    NC -->|TCP| S
```

The key idea: **one thread per client**, and all threads share a single `Shared`
value that holds the databases. Communication happens over TCP, and data is
encoded with RESP.

## Where does a request travel?

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant S as server.rs
    participant R as resp.rs
    participant D as command.rs
    participant M as store.rs

    C->>S: TCP bytes: array SET foo bar
    S->>R: read_command(&mut reader)
    R-->>S: Vec of Vec of u8: [SET, foo, bar]
    S->>D: execute(shared, &mut db_index, &args)
    D->>M: lock_db(0).set(foo, bar, None)
    M-->>D: ()
    D-->>S: Value::Simple("OK")
    S->>R: value.encode()
    R-->>S: "+OK" + CRLF
    S-->>C: TCP bytes: +OK
```

## Quick Java ↔ Rust mapping

| Java | Rust | Notes |
|------|------|-------|
| `class` + fields | `struct` + fields | Plain data; structs do not contain methods |
| `class` + methods | `impl` block | Methods are separated from the data declaration |
| `interface` | `trait` | Rust has no inheritance, only composition |
| `enum` (limited) | `enum` (full) | Rust enums can carry data, like sealed classes |
| `null` | `Option<T>` | There is no null in Rust |
| `try/catch` | `Result<T, E>` + `?` | Errors are values, not implicit control flow |
| `String` | `String` / `&str` | `String` is owned, `&str` is a borrowed view |
| GC | Ownership + borrow checker | Deterministic cleanup, no GC |
| `synchronized` | `Mutex<T>` | The lock is attached to the data, not to an arbitrary object |
| `AtomicLong` | `AtomicU64` | Nearly equivalent |
| `Thread` | `std::thread` | Thread-per-client, like classic Java |
| `ExecutorService` | (not in std) | Use a crate like Tokio, or a hand-written thread/queue |
| Maven/Gradle | Cargo | `Cargo.toml` ~ `pom.xml`/`build.gradle` |
| JUnit | `#[test]` + `cargo test` | Tests are plain functions, no class needed |
| `instanceof` + cast | `match` | Pattern matching checks the type and extracts data |
| Stream API | Iterator | `map/filter/collect` are nearly equivalent |

## Conventions in these documents

- **Boxed code** is real code (sometimes trimmed), with the file path included.
- `mermaid` blocks are diagrams; GitHub, GitLab, and VS Code (via extension) can render them.
- 📌 marks an important point; ⚠️ marks a common trap for Java developers.
- Each chapter ends with **Exercises**; suggested solutions are in chapter 08.

## Project structure

```text
mini-redis/
├── Cargo.toml
├── README.md
├── documents/              <- you are here
│   ├── README.md
│   ├── 01-architecture-overview.md
│   ├── 02-rust-for-java-developers.md
│   ├── 03-resp-protocol.md
│   ├── 04-store-and-expiry.md
│   ├── 05-command-dispatch.md
│   ├── 06-tcp-server-and-concurrency.md
│   ├── 07-testing.md
│   ├── 08-exercises-and-roadmap.md
│   └── 09-java-rust-cheatsheet.md
├── src/
│   ├── main.rs             CLI, startup
│   ├── lib.rs              module declarations
│   ├── resp.rs             protocol
│   ├── store.rs            data + expiry
│   ├── command.rs          command dispatch
│   └── server.rs           TCP server
└── tests/
    └── integration.rs      end-to-end tests
```

Start with [Chapter 1: Architecture overview](./01-architecture-overview.md).
