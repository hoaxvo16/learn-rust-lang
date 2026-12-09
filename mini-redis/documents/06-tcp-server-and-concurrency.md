# Chapter 6 — TCP server & concurrency

> Goal: understand the lifecycle of a TCP connection, how the project uses
> thread-per-client, how `Arc`/`Mutex` share data, and the trade-offs compared with
> a thread pool or an async runtime.

## Table of Contents

1. [Network types in std](#1-network-types-in-std)
2. [Starting the server](#2-starting-the-server)
3. [Accept loop and thread-per-client](#3-accept-loop-and-thread-per-client)
4. [`handle_client` step by step](#4-handle_client-step-by-step)
5. [Why `try_clone` is needed](#5-why-try_clone-is-needed)
6. [BufReader, BufWriter, and flush](#6-bufreader-bufwriter-and-flush)
7. [Connection lifecycle & error handling](#7-connection-lifecycle--error-handling)
8. [Concurrency models](#8-concurrency-models)
9. [Current limitations](#9-current-limitations)
10. [Exercises](#10-exercises)

## 1. Network types in std

| Type | Role | Java analogue |
|------|------|---------------|
| `TcpListener` | Listen on a port | `ServerSocket` |
| `TcpStream` | A bidirectional connection | `Socket` |
| `SocketAddr` | IP address + port | `InetSocketAddress` |
| `BufReader<TcpStream>` | Buffered reads | `BufferedReader` |
| `BufWriter<TcpStream>` | Buffered writes | `BufferedWriter` |
| `io::Read` / `io::Write` | Read/write traits | `InputStream` / `OutputStream` |
| `thread::spawn` | Create a thread | `new Thread(...).start()` |
| `Arc<T>` | Shared ownership | shared reference + refcount |
| `Mutex<T>` | Synchronization | `synchronized` / `ReentrantLock` |

## 2. Starting the server

```rust
// src/main.rs
let shared = Arc::new(Shared::new(config.databases));
let listener = TcpListener::bind((config.bind.as_str(), config.port))
    .map_err(|error| format!("failed to bind {}:{}: {error}", config.bind, config.port))?;

println!("listening on {}:{}", config.bind, config.port);

server::serve(listener, shared).map_err(|error| format!("server error: {error}"))
```

- `TcpListener::bind` accepts a `(host, port)` tuple thanks to the `ToSocketAddrs`
  trait.
- A bind failure (port busy, insufficient permissions) returns `io::Error`; `main`
  prints it and exits with code 1.
- `Arc::new(Shared::new(...))` creates the shared state **before** accepting.

For tests, bind port `0` so the OS picks a free port:

```rust
// tests/integration.rs
let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
let port = listener.local_addr().unwrap().port();
```

📌 This is the standard trick for testing servers in parallel without port clashes.

## 3. Accept loop and thread-per-client

```rust
// src/server.rs
pub fn serve(listener: TcpListener, shared: Arc<Shared>) -> io::Result<()> {
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let shared = Arc::clone(&shared);
                thread::spawn(move || {
                    shared.connected_clients.fetch_add(1, Ordering::Relaxed);
                    if let Err(error) = handle_client(&shared, stream) {
                        // ... log if the error is not "benign"
                    }
                    shared.connected_clients.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Err(error) => {
                eprintln!("accept failed: {error}");
            }
        }
    }
    Ok(())
}
```

```mermaid
flowchart TD
    A["listener.incoming()"] --> B{"Any connection?"}
    B -- Yes --> C["Arc::clone(&shared)"]
    C --> D["thread::spawn(move)"]
    D --> E["handle_client(shared, stream)"]
    E --> F["thread ends"]
    B -- "accept error" --> G["eprintln, continue the loop"]
    G --> A
    F --> A
```

Important points:

1. `for incoming in listener.incoming()` — a blocking iterator that waits for a
   client.
2. `Arc::clone(&shared)` **before** `move`, so the closure owns a handle.
3. The `move` closure takes `shared` and `stream` by ownership.
4. An accept error does not `return` — the server keeps serving.

### Java comparison

```java
// Java 21
try (ServerSocket server = new ServerSocket(6379)) {
    while (true) {
        Socket socket = server.accept();
        Thread.ofVirtual().start(() -> handle(socket));  // or a platform thread
    }
}
```

Rust's `thread::spawn` is similar to `Thread.start()`. The difference is that the
`move` closure makes it clear which data is transferred into the thread, and the
compiler prevents using a local variable after it has been moved.

⚠️ **Trap**: if you do not `Arc::clone` and instead use `move || shared` in the
loop, `shared` is moved on the first iteration → it cannot be used afterwards. The
compiler will report it. The standard fix is to clone **each iteration**.

## 4. `handle_client` step by step

```rust
// src/server.rs
fn handle_client(shared: &Shared, stream: TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;

    let read_half = stream.try_clone()?;
    let mut reader = BufReader::new(read_half);
    let mut writer = BufWriter::new(stream);
    let mut db_index = 0usize;

    loop {
        let args = match resp::read_command(&mut reader) {
            Ok(Some(args)) => args,
            Ok(None) => return Ok(()),                          // EOF
            Err(ReadError::Io(error)) => return Err(error),
            Err(ReadError::Protocol(message)) => {
                let reply = Value::error(format!("ERR Protocol error: {message}"));
                let _ = writer.write_all(&reply.encode());
                let _ = writer.flush();
                return Ok(());                                  // close the connection
            }
        };

        if args.is_empty() { continue; }

        if args[0].eq_ignore_ascii_case(b"quit") {
            writer.write_all(&Value::ok().encode())?;
            writer.flush()?;
            return Ok(());
        }

        shared.commands_processed.fetch_add(1, Ordering::Relaxed);
        let reply = command::execute(shared, &mut db_index, &args);
        writer.write_all(&reply.encode())?;
        writer.flush()?;
    }
}
```

Flow:

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant H as handle_client
    participant R as resp
    participant D as command

    C->>H: TCP connection
    H->>H: set_nodelay, create reader/writer
    loop every request
        C->>H: bytes
        H->>R: read_command
        alt valid
            R-->>H: args
            H->>H: check QUIT
            H->>D: execute
            D-->>H: Value
            H->>C: encode + write + flush
        else EOF
            R-->>H: None
            H-->>C: close
        else protocol error
            R-->>H: Err(Protocol)
            H->>C: -ERR Protocol error
            H-->>C: close
        end
    end
```

`set_nodelay(true)` disables the Nagle algorithm, reducing latency for small
request-response traffic. Real Redis also enables TCP_NODELAY.

## 5. Why `try_clone` is needed

`TcpStream` does not implement `Clone`, but it has `try_clone()`:

```rust
let read_half = stream.try_clone()?;
let mut reader = BufReader::new(read_half);
let mut writer = BufWriter::new(stream);
```

- `try_clone` duplicates the **handle** to the same socket (like `dup()` in POSIX).
- One handle reads, the other writes — no need to share a single variable.
- Physically it is still the same TCP connection.

```mermaid
flowchart LR
    S["Original TcpStream<br/>(1 handle)"] -->|try_clone| R["Cloned TcpStream"]
    S --> W["Original TcpStream"]
    R --> BR["BufReader<br/>reads requests"]
    W --> BW["BufWriter<br/>writes replies"]
    BR -.->|"same physical socket"| BW
```

Why not use a single `TcpStream` for both? Because `read_command(&mut reader)` needs
`&mut`, and writing also needs `&mut`. Rust does not allow two `&mut` at the same
time. Splitting the handle solves this legally.

⚠️ In Java you could use `socket.getInputStream()` and `getOutputStream()` directly.
In Rust, splitting with `try_clone` is the equivalent pattern.

## 6. BufReader, BufWriter, and flush

### BufReader

- Reads in blocks (8KB by default), reducing syscalls.
- `read_until(b'\n')` and `read_exact()` use the internal buffer.
- Calling `TcpStream::read` byte by byte would be very slow.

### BufWriter

- Accumulates data before writing to the socket.
- **You must `flush()`** after each reply, otherwise the client may wait forever.

```rust
writer.write_all(&reply.encode())?;
writer.flush()?;
```

Why flush every reply instead of batching multiple replies?

- Redis is a request-response protocol; the client waits for the reply before
  sending the next request.
- Batching replies would only add latency.

With pipelining (a client sends many requests without waiting), you could flush less
often — that is an advanced exercise.

### What does `?` do here?

```rust
writer.write_all(&reply.encode())?;
```

If writing fails (the client disconnected), `?` returns `Err(io::Error)` out of
`handle_client`, the thread ends, and `connected_clients` is decremented in the
closure. No panic, no leak.

## 7. Connection lifecycle & error handling

```mermaid
stateDiagram-v2
    [*] --> Waiting: accept
    Waiting --> Reading: data available
    Reading --> Dispatching: command parsed
    Dispatching --> Writing: Value ready
    Writing --> Waiting: flush complete
    Reading --> Closed: EOF (client closed)
    Reading --> ErrorReply: protocol error
    ErrorReply --> Closed
    Waiting --> Closed: QUIT
    Reading --> Closed: IO error
    Closed --> [*]
```

Error classification in `serve`:

```rust
let benign = matches!(
    error.kind(),
    io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
);
if !benign {
    eprintln!("client error: {error}");
}
```

- `ConnectionReset`, `BrokenPipe`, and `UnexpectedEof` are normal when a client
  disconnects — do not log them noisily.
- Other errors are logged for debugging.

Java comparison: like catching `IOException` when a socket closes and ignoring it
if it is a "connection reset". Rust forces you to classify with `match` instead of a
catch-all.

## 8. Concurrency models

```mermaid
flowchart TB
    subgraph A["Thread-per-client (current project)"]
        A1["1 connection = 1 OS thread"]
        A2["Simple, sequential code"]
        A3["RAM/thread cost with many connections"]
    end
    subgraph B["Thread pool"]
        B1["N fixed threads + queue"]
        B2["Bounded resources"]
        B3["Idle connections still occupy a thread"]
    end
    subgraph C["Async runtime (Tokio)"]
        C1["Many connections / few threads"]
        C2["Requires async/await, a different mindset"]
        C3["Similar to Netty / WebFlux"]
    end
```

| Model | Pros | Cons | Java analogue |
|-------|------|------|---------------|
| Thread-per-client | Simple, easy to debug | 10k connections = 10k threads | `Thread` / virtual threads |
| Thread pool | Bounded resources | Idle connections occupy a worker | `ExecutorService` |
| Async (Tokio) | Scales well, few threads | Complex, its own ecosystem | Netty, WebFlux, virtual threads |

For learning, thread-per-client is the right choice: it does not hide the logic
behind async macros and makes it easy to see how `Arc`/`Mutex` work.

📌 Java 21 virtual threads make thread-per-client scale much better — the same idea,
but Rust std does not have virtual threads yet; the ecosystem uses async instead.

## 9. Current limitations

The project intentionally lacks:

| Missing | Consequence | How to add it |
|---------|-------------|---------------|
| Client limit | May run out of threads | Count with `AtomicUsize`, reject over the limit |
| Idle timeout | A stuck connection holds a thread | `set_read_timeout` |
| Graceful shutdown | Ctrl+C cuts through | `AtomicBool` + close the listener |
| Backpressure | A client sends faster than we process | Bounded buffer, pipelining |
| TLS | No encryption | `rustls` crate |

All of these are good exercises in chapter 08.

## 10. Exercises

1. **Connection logging**: print `peer_addr()` on accept and on close. Use
   `stream.peer_addr().ok()`.
2. **Client limit**: add `--maxclients`, reject connections over the limit by
   writing `-ERR max number of clients reached` and closing.
3. **Read timeout**: set `stream.set_read_timeout(Some(Duration::from_secs(300)))`
   and close idle connections.
4. **Graceful shutdown**: add a `Ctrl+C` handler (the `ctrlc` crate or signals)
   that sets an `AtomicBool`; the accept loop checks it and stops. It does not need
   to be perfect.
5. **Read the code**: explain why `Arc::clone` must come **before** `move`.
6. **Compare**: write 5 lines describing how you would build this server with Java
   21 virtual threads and the main differences.

Next: [Chapter 7 — Testing](./07-testing.md).
