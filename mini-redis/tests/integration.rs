//! End-to-end tests: start a real server on an ephemeral port and talk RESP
//! to it over TCP.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use mini_redis::server;
use mini_redis::store::Shared;

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(String),
    Null,
    Array(Vec<Reply>),
}

struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Client {
    fn connect(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream.set_nodelay(true).unwrap();
        Client {
            reader: BufReader::new(stream.try_clone().unwrap()),
            writer: stream,
        }
    }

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

fn read_line(reader: &mut BufReader<TcpStream>) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line.trim_end_matches(['\r', '\n']).to_string()
}

fn read_reply(reader: &mut BufReader<TcpStream>) -> Reply {
    let line = read_line(reader);
    let prefix = line.chars().next().expect("reply must not be empty");
    let rest = &line[prefix.len_utf8()..];

    match prefix {
        '+' => Reply::Simple(rest.to_string()),
        '-' => Reply::Error(rest.to_string()),
        ':' => Reply::Int(rest.parse().unwrap()),
        '$' => {
            let length: i64 = rest.parse().unwrap();
            if length < 0 {
                Reply::Null
            } else {
                let mut data = vec![0u8; length as usize + 2];
                reader.read_exact(&mut data).unwrap();
                data.truncate(length as usize);
                Reply::Bulk(String::from_utf8(data).unwrap())
            }
        }
        '*' => {
            let count: i64 = rest.parse().unwrap();
            if count < 0 {
                Reply::Null
            } else {
                Reply::Array((0..count).map(|_| read_reply(reader)).collect())
            }
        }
        other => panic!("unexpected reply prefix '{other}'"),
    }
}

fn start_server() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().unwrap().port();
    let shared = Arc::new(Shared::new(16));
    thread::spawn(move || {
        let _ = server::serve(listener, shared);
    });
    port
}

#[test]
fn ping_and_echo() {
    let mut client = Client::connect(start_server());
    assert_eq!(client.send(&["PING"]), Reply::Simple("PONG".into()));
    assert_eq!(client.send(&["PING", "hey"]), Reply::Bulk("hey".into()));
    assert_eq!(
        client.send(&["ECHO", "hello world"]),
        Reply::Bulk("hello world".into())
    );
}

#[test]
fn set_get_del() {
    let mut client = Client::connect(start_server());

    assert_eq!(client.send(&["GET", "missing"]), Reply::Null);
    assert_eq!(
        client.send(&["SET", "foo", "bar"]),
        Reply::Simple("OK".into())
    );
    assert_eq!(client.send(&["GET", "foo"]), Reply::Bulk("bar".into()));
    assert_eq!(client.send(&["EXISTS", "foo"]), Reply::Int(1));
    assert_eq!(client.send(&["DEL", "foo"]), Reply::Int(1));
    assert_eq!(client.send(&["GET", "foo"]), Reply::Null);
}

#[test]
fn counters() {
    let mut client = Client::connect(start_server());

    assert_eq!(client.send(&["INCR", "n"]), Reply::Int(1));
    assert_eq!(client.send(&["INCR", "n"]), Reply::Int(2));
    assert_eq!(client.send(&["INCRBY", "n", "10"]), Reply::Int(12));
    assert_eq!(client.send(&["DECR", "n"]), Reply::Int(11));
    assert_eq!(client.send(&["DECRBY", "n", "5"]), Reply::Int(6));
    assert_eq!(client.send(&["GET", "n"]), Reply::Bulk("6".into()));

    client.send(&["SET", "text", "abc"]);
    assert!(matches!(client.send(&["INCR", "text"]), Reply::Error(_)));
}

#[test]
fn expiry() {
    let mut client = Client::connect(start_server());

    client.send(&["SET", "ephemeral", "value", "PX", "40"]);
    assert_eq!(
        client.send(&["GET", "ephemeral"]),
        Reply::Bulk("value".into())
    );
    match client.send(&["PTTL", "ephemeral"]) {
        Reply::Int(ms) => assert!(ms > 0 && ms <= 40),
        other => panic!("unexpected PTTL reply: {other:?}"),
    }

    thread::sleep(Duration::from_millis(80));
    assert_eq!(client.send(&["GET", "ephemeral"]), Reply::Null);
    assert_eq!(client.send(&["TTL", "ephemeral"]), Reply::Int(-2));
}

#[test]
fn expire_and_persist() {
    let mut client = Client::connect(start_server());

    client.send(&["SET", "k", "v"]);
    assert_eq!(client.send(&["TTL", "k"]), Reply::Int(-1));
    assert_eq!(client.send(&["EXPIRE", "k", "100"]), Reply::Int(1));
    match client.send(&["TTL", "k"]) {
        Reply::Int(seconds) => assert!(seconds > 90 && seconds <= 100),
        other => panic!("unexpected TTL reply: {other:?}"),
    }
    assert_eq!(client.send(&["PERSIST", "k"]), Reply::Int(1));
    assert_eq!(client.send(&["TTL", "k"]), Reply::Int(-1));
}

#[test]
fn keys_pattern_and_dbsize() {
    let mut client = Client::connect(start_server());

    client.send(&["MSET", "user:1", "a", "user:2", "b", "post:1", "c"]);
    assert_eq!(client.send(&["DBSIZE"]), Reply::Int(3));

    let mut keys = match client.send(&["KEYS", "user:*"]) {
        Reply::Array(keys) => keys,
        other => panic!("unexpected KEYS reply: {other:?}"),
    };
    keys.sort_by_key(|key| format!("{key:?}"));

    assert_eq!(
        keys,
        vec![Reply::Bulk("user:1".into()), Reply::Bulk("user:2".into())]
    );
}

#[test]
fn mget_returns_nulls_for_missing_keys() {
    let mut client = Client::connect(start_server());

    client.send(&["MSET", "a", "1", "b", "2"]);
    assert_eq!(
        client.send(&["MGET", "a", "missing", "b"]),
        Reply::Array(vec![
            Reply::Bulk("1".into()),
            Reply::Null,
            Reply::Bulk("2".into())
        ])
    );
}

#[test]
fn select_isolates_databases() {
    let mut client = Client::connect(start_server());

    client.send(&["SET", "shared", "zero"]);
    assert_eq!(client.send(&["SELECT", "1"]), Reply::Simple("OK".into()));
    assert_eq!(client.send(&["GET", "shared"]), Reply::Null);
    client.send(&["SET", "shared", "one"]);
    assert_eq!(client.send(&["GET", "shared"]), Reply::Bulk("one".into()));
    assert!(matches!(client.send(&["SELECT", "99"]), Reply::Error(_)));
}

#[test]
fn append_and_strlen() {
    let mut client = Client::connect(start_server());

    assert_eq!(client.send(&["APPEND", "s", "foo"]), Reply::Int(3));
    assert_eq!(client.send(&["APPEND", "s", "bar"]), Reply::Int(6));
    assert_eq!(client.send(&["GET", "s"]), Reply::Bulk("foobar".into()));
    assert_eq!(client.send(&["STRLEN", "s"]), Reply::Int(6));
}

#[test]
fn unknown_command_is_an_error() {
    let mut client = Client::connect(start_server());
    match client.send(&["NOPE"]) {
        Reply::Error(message) => assert!(message.starts_with("ERR unknown command")),
        other => panic!("unexpected reply: {other:?}"),
    }
}
