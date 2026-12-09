# mini-redis

A tiny Redis-compatible server written in Rust, using only the standard
library. It speaks the RESP2 protocol over TCP, so real clients (`redis-cli`,
`redis-py`, ...) can talk to it.

This is a learning project: small enough to read in one sitting, but complete
enough to use as a real key/value server for development.

## Learning path

A full Rust-for-Java-developers course built around this code lives in
[`documents/`](./documents/README.md), with architecture diagrams (Mermaid),
concept explanations, and graded exercises. Start at
[`documents/README.md`](./documents/README.md).

## Features

- RESP2 protocol: multibulk requests **and** inline commands (for `telnet`/`nc`)
- One thread per client, shared in-memory store behind a mutex
- Binary-safe keys and values
- Key expiry (`EX`, `PX`, `EXPIRE`, `PEXPIRE`, `TTL`, `PTTL`, `PERSIST`)
- 16 logical databases with per-connection `SELECT`
- Glob-style `KEYS` patterns (`*`, `?`, `\`)
- Graceful handling of protocol errors and disconnects

## Commands

| Category    | Commands                                                  |
| ----------- | --------------------------------------------------------- |
| Connection  | `PING`, `ECHO`, `QUIT`, `HELLO`, `RESET`                  |
| Strings     | `GET`, `SET`, `SETNX`, `GETSET`, `MSET`, `MGET`, `APPEND`, `STRLEN` |
| Counters    | `INCR`, `DECR`, `INCRBY`, `DECRBY`                        |
| Keys        | `DEL`, `EXISTS`, `TYPE`, `KEYS`, `DBSIZE`, `FLUSHDB`, `FLUSHALL` |
| Expiry      | `EXPIRE`, `PEXPIRE`, `TTL`, `PTTL`, `PERSIST`             |
| Server      | `SELECT`, `INFO`, `CLIENT`, `COMMAND`, `CONFIG`           |

`SET` supports the `EX`, `PX`, `NX`, `XX` and `KEEPTTL` options.

## Build and run

```bash
cargo build --release
cargo run --release
```

Options:

```text
-p, --port <PORT>         Port to listen on            [default: 6379]
-b, --bind <ADDRESS>      Address to bind to           [default: 127.0.0.1]
    --databases <COUNT>   Number of databases          [default: 16]
```

Example:

```bash
cargo run --release -- --port 6380
```

## Try it

With a real client:

```bash
redis-cli -p 6380
127.0.0.1:6380> SET greeting "hello world"
OK
127.0.0.1:6380> GET greeting
"hello world"
127.0.0.1:6380> SET session token EX 60
OK
127.0.0.1:6380> TTL session
(integer) 60
```

Or without any client tooling:

```bash
printf 'PING\r\nSET name rust\r\nGET name\r\n' | nc 127.0.0.1 6380
+PONG
+OK
$4
rust
```

## Tests

```bash
cargo test
```

The test suite includes RESP parser unit tests, store/expiry unit tests, and
end-to-end tests that start a server on an ephemeral port and speak the
protocol over TCP.

## Layout

```text
src/
  main.rs      CLI argument parsing and startup
  lib.rs       module wiring
  resp.rs      RESP parsing/encoding and inline command support
  store.rs     databases, expiry, glob matching
  command.rs   command dispatch
  server.rs    TCP accept loop, per-client handler
tests/
  integration.rs
```

## Not implemented (yet)

This is deliberately a *mini* Redis. Missing pieces you could add next:

- More data types: lists (`LPUSH`, `LRANGE`), hashes (`HSET`, `HGET`),
  sets, sorted sets, streams
- Pub/Sub
- Persistence (RDB snapshots / AOF log)
- Replication and clustering
- An async runtime (Tokio) instead of thread-per-client
- Keyspace notifications, `SCAN`, `EXPIRE` flags (`NX`, `XX`, `GT`, `LT`)
