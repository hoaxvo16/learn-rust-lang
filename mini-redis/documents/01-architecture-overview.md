# Chapter 1 — Architecture overview

> Goal: understand the big picture before diving into details. By the end of this
> chapter you will know what each file is responsible for, which steps a request
> goes through, and why the project is designed this way.

## Table of Contents

1. [Architecture block diagram](#1-architecture-block-diagram)
2. [Dependencies between modules](#2-dependencies-between-modules)
3. [Lifecycle of a request](#3-lifecycle-of-a-request)
4. [Threading model & data sharing](#4-threading-model--data-sharing)
5. [Ownership flow of data](#5-ownership-flow-of-data)
6. [Why this design? (a Java perspective)](#6-why-this-design-a-java-perspective)
7. [In what order to read the code](#7-in-what-order-to-read-the-code)
8. [Exercises](#8-exercises)

## 1. Architecture block diagram

mini-redis has 4 clear layers:

```mermaid
flowchart TB
    subgraph L1["Communication layer - src/server.rs"]
        A["TcpListener::bind"]
        B["accept loop"]
        C["handle_client (1 thread / client)"]
        D["BufReader / BufWriter"]
    end

    subgraph L2["Protocol layer - src/resp.rs"]
        E["read_command: bytes -> Vec<Vec<u8>>"]
        F["Value::encode: Value -> bytes"]
    end

    subgraph L3["Business layer - src/command.rs"]
        G["execute / dispatch"]
        H["match on command name"]
        I["parse options, validate types"]
    end

    subgraph L4["Data layer - src/store.rs"]
        J["Shared: Vec<Mutex<Database>>"]
        K["Database: HashMap<Vec<u8>, Entry>"]
        L["Entry: value + expires_at"]
        M["TTL / glob matching"]
    end

    A --> B --> C
    C <--> D
    C --> E
    E --> G
    G --> H --> I
    I --> J
    J --> K --> L
    K --> M
    G --> F
    F --> C
```

Principle: **upper layers do not know the details of lower layers**.

- `server.rs` does not know which commands exist; it just reads bytes, calls
  `command::execute`, and writes the returned bytes.
- `command.rs` does not know about TCP; it receives `&[Vec<u8>]` and returns a
  `Value`.
- `store.rs` knows neither the protocol nor command names; it only exposes a data
  API.

This is the same separation you know from Java: controller / service / repository.
Here `server` ~ controller, `command` ~ service, `store` ~ repository.

### Role of each file

| File | Role | Java analogue |
|------|------|---------------|
| `src/main.rs` | CLI, bind port, start server | `public static void main` |
| `src/lib.rs` | Declare public modules | Package exports |
| `src/server.rs` | TCP, threads, read/write loop | Controller + socket server |
| `src/resp.rs` | Parse/encode the RESP protocol | Serializer/Deserializer |
| `src/command.rs` | Handle each command | Service layer |
| `src/store.rs` | In-memory storage + expiry | Repository + cache |

## 2. Dependencies between modules

```mermaid
flowchart LR
    MAIN["main.rs"] --> SERVER["server.rs"]
    MAIN --> STORE["store.rs"]
    LIB["lib.rs"] --> RESP["resp.rs"]
    LIB --> STORE
    LIB --> COMMAND["command.rs"]
    LIB --> SERVER

    SERVER --> RESP
    SERVER --> COMMAND
    SERVER --> STORE

    COMMAND --> RESP
    COMMAND --> STORE
```

Observations:

- `resp.rs` and `store.rs` **do not depend** on any other module — they are leaves.
  This makes them easy to unit test independently (see chapter 7).
- `command.rs` depends on both `resp` (to build replies) and `store` (to read/write).
- `server.rs` is where everything is "assembled": it is manual dependency
  injection.

In Rust, the library (`lib`) and the binary (`main`) are two separate crates.
`main.rs` uses the `mini_redis` crate via `use mini_redis::...`. That is why
`lib.rs` exists.

## 3. Lifecycle of a request

For example, a client sends `SET greeting "hello world"`:

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant S as server::handle_client
    participant R as resp
    participant D as command
    participant M as store::Database

    C->>S: bytes: array SET greeting "hello world"
    S->>R: read_command(&mut reader)
    R->>R: sees '*' -> parse multibulk
    R-->>S: Ok(Some(vec![SET, greeting, hello world]))
    S->>S: increment commands_processed
    S->>D: execute(&shared, &mut db_index, &args)
    D->>D: match "SET" -> set()
    D->>D: parse NX/XX/EX/PX options...
    D->>M: lock_db(0)
    D->>M: exists(key) / set(key, value, ttl)
    M-->>D: ()
    D-->>S: Value::Simple("OK")
    S->>R: value.encode()
    R-->>S: "+OK" + CRLF
    S-->>C: write_all + flush
```

Points to remember:

1. **Reads and writes use two halves of the same socket** (`try_clone`), so one
   thread can read a request and write a response without synchronization.
2. **The reply is always encoded and written once** (`write_all`), then `flush`.
3. If parsing fails, the server writes the error and then **closes the connection** —
   just like real Redis.

## 4. Threading model & data sharing

```mermaid
flowchart TB
    subgraph P["mini-redis process"]
        L["TcpListener :6379"]

        subgraph TH1["Client A thread"]
            H1["handle_client"]
            DB1["db_index = 0"]
        end

        subgraph TH2["Client B thread"]
            H2["handle_client"]
            DB2["db_index = 0"]
        end

        subgraph THN["Client N thread"]
            HN["handle_client"]
            DBN["db_index = 0"]
        end

        SH["Arc<Shared>"]
        D0["Mutex<Database 0>"]
        D1["Mutex<Database 1>"]
        DN["Mutex<Database 15>"]

        L -->|accept| H1
        L -->|accept| H2
        L -->|accept| HN

        H1 --> SH
        H2 --> SH
        HN --> SH

        SH --> D0
        SH --> D1
        SH --> DN
    end
```

- `Shared` is wrapped in an `Arc` (Atomic Reference Counted) so many threads can
  own it. `Arc::clone` only increments the reference count; it **does not copy
  data**.
- Each database is a `Mutex<Database>`. Any thread that wants to read or write must
  lock it.
- `db_index` is a **per-connection local variable** — so `SELECT 1` only affects
  that client, exactly like real Redis.

Compared with Java: `Arc<Mutex<T>>` is close to holding a `T` and using
`synchronized`/`ReentrantLock`, but the lock is **attached to the data** rather
than to an arbitrary object. You cannot forget to lock if you want to touch the
data, because only `Mutex::lock` gives you access.

## 5. Ownership flow of data

```mermaid
flowchart LR
    A["TCP socket bytes"] -->|BufReader| B["Vec<u8> in read_command"]
    B -->|move into Vec<Vec<u8>>| C["args: Vec<Vec<u8>>"]
    C -->|borrow &[Vec<u8>]| D["command::execute"]
    D -->|key.clone() when storing| E["HashMap key: Vec<u8>"]
    E -->|borrow &[u8]| F["Value::Bulk(Some(Vec<u8>))"]
    F -->|encode| G["bytes written to socket"]
```

At each step, data is either **moved** (ownership is transferred) or **borrowed**
(temporarily lent). There is no implicit copy when passing an object reference as
in Java. Chapter 2 explains this in detail; for now, just follow the flow.

## 6. Why this design? (a Java perspective)

| Decision | Reason | Java comparison |
|----------|--------|-----------------|
| RESP instead of JSON | Redis uses RESP, compatible with existing clients | Like choosing the right protocol buffer |
| Thread-per-client | Simple, no async runtime needed | Like `new Thread(socketHandler).start()` |
| `Mutex` around each DB | Multiple clients write concurrently | Like `synchronized` on a repository |
| Lazy expiry | No timer thread needed, simple | Like a cache that checks expiry on `get` |
| `Vec<u8>` for key/value | Binary-safe, no UTF-8 required | Like `byte[]` instead of `String` |
| No external dependencies | Easy to build and read, focused on learning | Like a Java project using only the JDK |

⚠️ **Java trap**: do not think of `Arc<Mutex<T>>` as a "shared mutable object" in
the Java sense. In Rust you cannot have two `&mut T` at the same time; `Mutex` is
the legal way to mutate shared data. The compiler forces you to lock correctly.

## 7. In what order to read the code

Suggested checklist (tick items off as you go):

- [ ] `src/main.rs` — look at `parse_args`, `Shared::new`, `TcpListener::bind`.
- [ ] `src/server.rs` — look at `serve` and `handle_client`.
- [ ] `src/resp.rs` — look at `Value`, `read_command`, `parse_array`, `parse_inline`.
- [ ] `src/command.rs` — look at `execute`, `dispatch`, the `match` arms.
- [ ] `src/store.rs` — look at `Entry`, `Database`, `Shared`, `glob_match`.
- [ ] `tests/integration.rs` — see how end-to-end tests work.
- [ ] Return to `src/main.rs` — now you understand the whole thing.

As you read, ask yourself 3 questions:

1. What does this function **take and return**? (signature)
2. Who **owns** the data, and who merely **borrows** it?
3. How is an error represented — `Option`, `Result`, or `io::Error`?

## 8. Exercises

1. **Redraw the diagram**: without looking at this document, redraw the flow of
   `GET foo` from the client to `store` and back. Compare with section 3.
2. **Count the locks**: in `command.rs`, which command locks a database the most
   times? Is there any place that holds a lock longer than necessary?
3. **Read closely**: open `server.rs` and explain why `stream.try_clone()` is
   needed instead of using `stream` for both reading and writing.
4. **Map the concepts**: list 3 ways this design *differs* from an equivalent
   Spring Boot application (hint: DI, exceptions, lifecycle).

Next: [Chapter 2 — Rust for Java developers](./02-rust-for-java-developers.md).
