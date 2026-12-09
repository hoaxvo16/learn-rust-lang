//! RESP (REdis Serialization Protocol) support.
//!
//! Requests arrive either as RESP arrays of bulk strings (what real clients
//! send) or as simple inline text (handy for `telnet`/`nc` experiments).
//! Replies are encoded using the RESP2 types.

use std::fmt;
use std::io::{self, BufRead};

/// A RESP value that we can send back to a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<Value>>),
}

impl Value {
    pub fn ok() -> Self {
        Value::Simple("OK".to_string())
    }

    pub fn pong() -> Self {
        Value::Simple("PONG".to_string())
    }

    pub fn bulk(data: impl Into<Vec<u8>>) -> Self {
        Value::Bulk(Some(data.into()))
    }

    pub fn null_bulk() -> Self {
        Value::Bulk(None)
    }

    pub fn error(message: impl Into<String>) -> Self {
        // Errors are a single line, so strip any CR/LF that slipped in.
        let message = message.into().replace('\r', " ").replace('\n', " ");
        Value::Error(message)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Value::Simple(text) => {
                out.push(b'+');
                out.extend_from_slice(text.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            Value::Error(text) => {
                out.push(b'-');
                out.extend_from_slice(text.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            Value::Integer(number) => {
                out.push(b':');
                out.extend_from_slice(number.to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            Value::Bulk(None) => out.extend_from_slice(b"$-1\r\n"),
            Value::Bulk(Some(data)) => {
                out.push(b'$');
                out.extend_from_slice(data.len().to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
                out.extend_from_slice(data);
                out.extend_from_slice(b"\r\n");
            }
            Value::Array(None) => out.extend_from_slice(b"*-1\r\n"),
            Value::Array(Some(items)) => {
                out.push(b'*');
                out.extend_from_slice(items.len().to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
                for item in items {
                    item.encode_into(out);
                }
            }
        }
    }
}

/// Anything that can go wrong while reading a command from a connection.
#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    Protocol(String),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(error) => write!(f, "{error}"),
            ReadError::Protocol(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadError::Io(error) => Some(error),
            ReadError::Protocol(_) => None,
        }
    }
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        ReadError::Io(error)
    }
}

fn protocol(message: impl Into<String>) -> ReadError {
    ReadError::Protocol(message.into())
}

/// Read a single command from the stream.
///
/// Returns `Ok(None)` on a clean EOF and a [`ReadError`] when the stream is
/// malformed or the connection broke mid-command.
pub fn read_command<R: BufRead>(reader: &mut R) -> Result<Option<Vec<Vec<u8>>>, ReadError> {
    loop {
        let line = match read_line(reader)? {
            Some(line) => line,
            None => return Ok(None),
        };

        // Clients (and humans) sometimes send blank keep-alive lines.
        if line.is_empty() {
            continue;
        }

        if line[0] == b'*' {
            return parse_array(reader, &line).map(Some);
        }

        return Ok(Some(parse_inline(&line)));
    }
}

fn read_line<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>, ReadError> {
    let mut buffer = Vec::new();
    let bytes = reader.read_until(b'\n', &mut buffer)?;
    if bytes == 0 {
        return Ok(None);
    }
    if buffer.ends_with(b"\n") {
        buffer.pop();
    }
    if buffer.ends_with(b"\r") {
        buffer.pop();
    }
    Ok(Some(buffer))
}

fn parse_array<R: BufRead>(reader: &mut R, header: &[u8]) -> Result<Vec<Vec<u8>>, ReadError> {
    let count = parse_number(&header[1..])?;
    if count < 0 {
        // A null multiline request is treated as an empty command.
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
            // Null bulk argument; Redis clients rarely send these in requests.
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

fn parse_number(bytes: &[u8]) -> Result<i64, ReadError> {
    let text = std::str::from_utf8(bytes).map_err(|_| protocol("expected integer"))?;
    text.trim()
        .parse::<i64>()
        .map_err(|_| protocol(format!("expected integer, got '{text}'")))
}

/// Parse an inline command such as `SET greeting "hello world"`.
fn parse_inline(line: &[u8]) -> Vec<Vec<u8>> {
    let mut args = Vec::new();
    let mut index = 0;

    while index < line.len() {
        while index < line.len() && matches!(line[index], b' ' | b'\t') {
            index += 1;
        }
        if index >= line.len() {
            break;
        }

        let mut arg = Vec::new();

        if matches!(line[index], b'"' | b'\'') {
            let quote = line[index];
            index += 1;

            while index < line.len() {
                let byte = line[index];

                if byte == b'\\' && index + 1 < line.len() {
                    let next = line[index + 1];
                    let decoded = match (quote, next) {
                        (b'"', b'n') => Some(b'\n'),
                        (b'"', b'r') => Some(b'\r'),
                        (b'"', b't') => Some(b'\t'),
                        (b'"', b'"') => Some(b'"'),
                        (b'"', b'\\') => Some(b'\\'),
                        (b'\'', b'\'') => Some(b'\''),
                        (_, b'\\') => Some(b'\\'),
                        _ => None,
                    };
                    if let Some(decoded) = decoded {
                        arg.push(decoded);
                        index += 2;
                        continue;
                    }
                }

                if byte == quote {
                    index += 1;
                    break;
                }

                arg.push(byte);
                index += 1;
            }
        } else {
            while index < line.len() && !matches!(line[index], b' ' | b'\t') {
                arg.push(line[index]);
                index += 1;
            }
        }

        args.push(arg);
    }

    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn command(input: &[u8]) -> Vec<Vec<u8>> {
        let mut reader = Cursor::new(input);
        read_command(&mut reader).unwrap().unwrap()
    }

    #[test]
    fn parses_inline_command() {
        assert_eq!(
            command(b"SET foo bar\r\n"),
            vec![b"SET".to_vec(), b"foo".to_vec(), b"bar".to_vec()]
        );
    }

    #[test]
    fn parses_inline_quoted_arguments() {
        assert_eq!(
            command(b"SET greeting \"hello world\"\r\n"),
            vec![
                b"SET".to_vec(),
                b"greeting".to_vec(),
                b"hello world".to_vec()
            ]
        );
    }

    #[test]
    fn parses_multibulk_command() {
        let input = b"*2\r\n$4\r\nPING\r\n$5\r\nhello\r\n";
        assert_eq!(command(input), vec![b"PING".to_vec(), b"hello".to_vec()]);
    }

    #[test]
    fn parses_binary_safe_argument() {
        let input = b"*2\r\n$3\r\nSET\r\n$3\r\n\x00\x01\x02\r\n";
        let args = command(input);
        assert_eq!(args[0], b"SET");
        assert_eq!(args[1], b"\x00\x01\x02");
    }

    #[test]
    fn eof_returns_none() {
        let mut reader = Cursor::new(b"");
        assert!(read_command(&mut reader).unwrap().is_none());
    }

    #[test]
    fn rejects_broken_bulk() {
        let mut reader = Cursor::new(b"*1\r\n$4\r\nPINGXX");
        assert!(matches!(
            read_command(&mut reader),
            Err(ReadError::Protocol(_))
        ));
    }

    #[test]
    fn encodes_bulk_string() {
        assert_eq!(Value::bulk("hi").encode(), b"$2\r\nhi\r\n");
    }

    #[test]
    fn encodes_null_and_array() {
        assert_eq!(Value::null_bulk().encode(), b"$-1\r\n");
        assert_eq!(
            Value::Array(Some(vec![Value::Integer(1), Value::ok()])).encode(),
            b"*2\r\n:1\r\n+OK\r\n"
        );
    }
}
