# Chapter 3 — RESP protocol

> Goal: understand how clients and the server "talk", how the project parses
> requests and encodes replies, and the design decisions around enums and binary
> safety.

## Table of Contents

1. [What is RESP?](#1-what-is-resp)
2. [RESP2 data types](#2-resp2-data-types)
3. [Two request styles: multibulk and inline](#3-two-request-styles-multibulk-and-inline)
4. [Parser diagram](#4-parser-diagram)
5. [Representing data with the `Value` enum](#5-representing-data-with-the-value-enum)
6. [Parsing multibulk in detail](#6-parsing-multibulk-in-detail)
7. [Parsing inline commands and quotes](#7-parsing-inline-commands-and-quotes)
8. [Null, limits, and protocol errors](#8-null-limits-and-protocol-errors)
9. [Binary safety](#9-binary-safety)
10. [Exercises](#10-exercises)

## 1. What is RESP?

**RESP** = REdis Serialization Protocol. It is a (mostly) simple text protocol,
designed to be:

- Easy for machines to parse.
- Readable by humans.
- Capable of carrying binary data (thanks to explicit lengths).

Every message ends with `\r\n`. The first byte determines the data type.

Example session:

```text
Client sends:  *2\r\n$4\r\nPING\r\n$5\r\nhello\r\n
Server replies: $5\r\nhello\r\n
```

## 2. RESP2 data types

| Prefix | Name | Meaning | Wire example |
|--------|------|---------|--------------|
| `+` | Simple String | Error-free string | `+OK\r\n` |
| `-` | Error | Error, interpreted as an exception by clients | `-ERR unknown command\r\n` |
| `:` | Integer | 64-bit number | `:42\r\n` |
| `$` | Bulk String | Length-prefixed binary string | `$5\r\nhello\r\n` |
| `*` | Array | Array of values | `*2\r\n:1\r\n$2\r\nhi\r\n` |

Special null values:

- Null bulk string: `$-1\r\n`
- Null array: `*-1\r\n`

### Mapping in code

```rust
// src/resp.rs
pub enum Value {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<Value>>),
}
```

- `Bulk(None)` = `$-1` (null).
- `Array(None)` = `*-1`.
- When encoded, `Error` automatically strips `\r\n` so the protocol is not broken
  (see `Value::error`).

In Java, this is close to:

```java
sealed interface Value permits Simple, Error, Integer, Bulk, Array {}
```

A Rust enum makes **encoding** a single exhaustive `match` — you cannot forget a
new type when you add one (the compiler catches it).

## 3. Two request styles: multibulk and inline

### Multibulk (used by real clients)

```text
*3\r\n
$3\r\nSET\r\n
$3\r\nfoo\r\n
$3\r\nbar\r\n
```

This means: an array of 3 elements, each a bulk string of length 3.

### Inline (typed by a human)

```text
SET foo bar\r\n
```

Or with quotes:

```text
SET greeting "hello world"\r\n
```

Real Redis accepts inline commands to make debugging with `telnet`/`nc` easier.
mini-redis does too.

### Branching

```rust
// src/resp.rs — read_command
if line[0] == b'*' {
    return parse_array(reader, &line).map(Some);
}
return Ok(Some(parse_inline(&line)));
```

Just look at the first byte of the line to decide which branch to take.

## 4. Parser diagram

```mermaid
stateDiagram-v2
    [*] --> ReadingLine
    ReadingLine --> ReadingLine: empty line (skip)
    ReadingLine --> Multibulk: starts with '*'
    ReadingLine --> Inline: any other character
    Multibulk --> ReadHeader: parse element count
    ReadHeader --> ReadArgs: read each bulk string
    ReadArgs --> ReadArgs: more elements
    ReadArgs --> Done: count reached
    Inline --> Done: split + handle quotes
    Done --> [*]: Vec<Vec<u8>>
```

```mermaid
sequenceDiagram
    autonumber
    participant B as BufReader
    participant R as read_command
    participant A as parse_array
    participant I as parse_inline

    B->>R: read_until('\n')
    alt line starts with '*'
        R->>A: parse_array(header)
        loop count times
            A->>B: read_line -> $len
            A->>B: read_exact(len + 2)
            A->>A: check CRLF
        end
        A-->>R: Vec<Vec<u8>>
    else inline
        R->>I: parse_inline(line)
        I-->>R: Vec<Vec<u8>>
    end
    R-->>B: Ok(Some(args))
```

## 5. Representing data with the `Value` enum

Encoding:

```rust
// src/resp.rs (trimmed)
fn encode_into(&self, out: &mut Vec<u8>) {
    match self {
        Value::Simple(text) => {
            out.push(b'+');
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        Value::Integer(number) => {
            out.push(b':');
            out.extend_from_slice(number.to_string().as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        Value::Bulk(Some(data)) => {
            out.push(b'$');
            out.extend_from_slice(data.len().to_string().as_bytes());
            out.extend_from_slice(b"\r\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\r\n");
        }
        // ...
    }
}
```

Design observations:

- Encoding writes into an existing `Vec<u8>` (no new allocation per call) → efficient.
- `out.push(b'+')` writes one byte; the `b'...'` syntax is a byte literal.
- `extend_from_slice` appends a byte slice (like `System.arraycopy` but safe).
- No `format!` for bulk strings because the data may be binary.

📌 For Java developers: `Vec<u8>` + `extend_from_slice` ~ `ByteArrayOutputStream`.

## 6. Parsing multibulk in detail

```rust
// src/resp.rs
fn parse_array<R: BufRead>(reader: &mut R, header: &[u8]) -> Result<Vec<Vec<u8>>, ReadError> {
    let count = parse_number(&header[1..])?;
    if count < 0 {
        return Ok(Vec::new());
    }
    if count > 1_048_576 {
        return Err(protocol("invalid multibulk length"));
    }

    let mut args = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let line = read_line(reader)?.ok_or_else(|| protocol("unexpected end of input"))?;
        if line.first() != Some(&b'$') {
            return Err(protocol("expected '$', got something else"));
        }

        let length = parse_number(&line[1..])?;
        if length < 0 {
            args.push(Vec::new());
            continue;
        }
        if length > 512 * 1024 * 1024 {
            return Err(protocol("invalid bulk length"));
        }

        let mut data = vec![0u8; length as usize];
        reader.read_exact(&mut data)?;

        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf)?;
        if &crlf != b"\r\n" {
            return Err(protocol("expected CRLF after bulk string"));
        }

        args.push(data);
    }

    Ok(args)
}
```

Why all these checks?

| Check | Purpose |
|-------|---------|
| `count > 1_048_576` | Prevent a client from sending a huge array and exhausting RAM |
| `length > 512MB` | Matches the Redis limit; avoids huge allocations |
| `read_exact` | Ensure all bytes are read, never a short read |
| CRLF check | Detect clients that violate the protocol |
| `Vec::with_capacity` | Pre-allocate, avoiding reallocation |

Java comparison:

```java
if (count > 1_048_576) throw new ProtocolException("invalid multibulk length");
byte[] data = new byte[length];
in.readFully(data);
```

Rust is safer in that: `read_exact` cannot return fewer bytes without reporting an
error; there is no null; and every error must be handled.

## 7. Parsing inline commands and quotes

The inline parser must understand:

```text
SET greeting "hello world"
SET name 'it\'s rust'
```

Rules:

- Split on spaces/tabs.
- If an argument starts with `"` or `'`, read until the closing quote.
- Inside double quotes, support escapes `\n`, `\r`, `\t`, `\"`, `\\`.
- Mixing is allowed: `SET k "a b" c`.

```rust
// src/resp.rs (trimmed)
if matches!(line[index], b'"' | b'\'') {
    let quote = line[index];
    index += 1;
    while index < line.len() {
        let byte = line[index];
        if byte == b'\\' && index + 1 < line.len() {
            // decode the escape if present
        }
        if byte == quote {
            index += 1;
            break;
        }
        arg.push(byte);
        index += 1;
    }
}
```

⚠️ **Trap**: do not use a naive `line.split(' ')` — it breaks quoted strings with
spaces. The hand-written parser here handles it correctly.

## 8. Null, limits, and protocol errors

### Null

- Clients rarely send a null bulk, but the protocol allows `$-1`. The project
  treats it as an empty argument.
- The reply for a missing key is `$-1` — encoded from `Value::null_bulk()`.

```rust
// src/command.rs
match db.get(key) {
    Some(value) => Value::bulk(value.to_vec()),
    None => Value::null_bulk(),
}
```

### Protocol errors

When the parser detects bad data, the server sends an error and then **closes the
connection**:

```rust
// src/server.rs
Err(ReadError::Protocol(message)) => {
    let reply = Value::error(format!("ERR Protocol error: {message}"));
    let _ = writer.write_all(&reply.encode());
    let _ = writer.flush();
    return Ok(());
}
```

Why close? Once the protocol stream is out of sync, there is no way to know where
the next message boundary is — continuing to read will only make it worse. Real
Redis does the same.

### Error classification

```mermaid
flowchart TD
    A["read_command returns ReadError"] --> B{"Error type"}
    B -->|"Io (connection lost)"| C["Close the thread, treat as normal"]
    B -->|"Protocol (bad syntax)"| D["Write -ERR Protocol error"]
    D --> E["Close the connection"]
```

## 9. Binary safety

Redis allows keys and values to be **any byte**, including `\0`, `\r`, and `\n`.
That is why:

- Keys/values are stored as `Vec<u8>`, not `String`.
- Bulk strings have an explicit length, so newlines in the data do not break the
  message.
- Command names are read as temporary text, but the data stays as raw bytes.

An example test in the project:

```rust
// src/resp.rs
#[test]
fn parses_binary_safe_argument() {
    let input = b"*2\r\n$3\r\nSET\r\n$3\r\n\x00\x01\x02\r\n";
    let args = command(input);
    assert_eq!(args[1], b"\x00\x01\x02");
}
```

⚠️ If you have ever used `BufferedReader.readLine()` in Java to read a protocol, it
will corrupt binary data. Here we read **exactly the right number of bytes** with
`read_exact`.

## 10. Exercises

1. **Encode by hand**: write down the reply bytes for `MGET a b` when `a = "1"` and
   `b` does not exist.
2. **Parser**: add a test for an inline command with escapes: `SET k "a\nb"`.
   Expect the value to contain a real newline.
3. **RESP3**: read about RESP3 and list 3 new types (map, set, double). No
   implementation needed.
4. **Limits**: try sending `*999999999\r\n` with `nc`, observe the error and the
   server closing the connection.
5. **Refactor**: split `parse_array` into `read_expected_line(prefix: u8)` to make
   it easier to read. Run `cargo test` after the change.

Next: [Chapter 4 — Store & expiry](./04-store-and-expiry.md).
