//! Command dispatch: turn a list of arguments into a RESP reply.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::resp::Value;
use crate::store::{Shared, Ttl};

/// Execute one command against the shared store.
///
/// `db_index` is per connection, so `SELECT` only affects the client that
/// issued it, just like real Redis.
pub fn execute(shared: &Shared, db_index: &mut usize, args: &[Vec<u8>]) -> Value {
    match dispatch(shared, db_index, args) {
        Ok(value) => value,
        Err(message) => Value::error(message),
    }
}

fn dispatch(shared: &Shared, db_index: &mut usize, args: &[Vec<u8>]) -> Result<Value, String> {
    let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
    let rest = &args[1..];

    match name.as_str() {
        "PING" => match rest.len() {
            0 => Ok(Value::pong()),
            1 => Ok(Value::bulk(rest[0].clone())),
            _ => Err(wrong_args("ping")),
        },

        "ECHO" => Ok(Value::bulk(one_arg(rest, "echo")?.to_vec())),

        "GET" => {
            let key = one_arg(rest, "get")?;
            let mut db = shared.lock_db(*db_index);
            Ok(match db.get(key) {
                Some(value) => Value::bulk(value.to_vec()),
                None => Value::null_bulk(),
            })
        }

        "SET" => set(shared, *db_index, rest),

        "SETNX" => {
            if rest.len() != 2 {
                return Err(wrong_args("setnx"));
            }
            let mut db = shared.lock_db(*db_index);
            if db.exists(&rest[0]) {
                Ok(Value::Integer(0))
            } else {
                db.set(rest[0].clone(), rest[1].clone(), None);
                Ok(Value::Integer(1))
            }
        }

        "GETSET" => {
            if rest.len() != 2 {
                return Err(wrong_args("getset"));
            }
            let key = rest[0].clone();
            let mut db = shared.lock_db(*db_index);
            let previous = db.get(&key).map(|value| value.to_vec());
            db.set(key, rest[1].clone(), None);
            Ok(match previous {
                Some(value) => Value::bulk(value),
                None => Value::null_bulk(),
            })
        }

        "MGET" => {
            if rest.is_empty() {
                return Err(wrong_args("mget"));
            }
            let mut db = shared.lock_db(*db_index);
            let values = rest
                .iter()
                .map(|key| match db.get(key) {
                    Some(value) => Value::bulk(value.to_vec()),
                    None => Value::null_bulk(),
                })
                .collect();
            Ok(Value::Array(Some(values)))
        }

        "MSET" => {
            if rest.is_empty() || rest.len() % 2 != 0 {
                return Err(wrong_args("mset"));
            }
            let mut db = shared.lock_db(*db_index);
            for pair in rest.chunks(2) {
                db.set(pair[0].clone(), pair[1].clone(), None);
            }
            Ok(Value::ok())
        }

        "DEL" | "UNLINK" => {
            if rest.is_empty() {
                return Err(wrong_args(&name));
            }
            let mut db = shared.lock_db(*db_index);
            let mut removed = 0;
            for key in rest {
                if db.del(key) {
                    removed += 1;
                }
            }
            Ok(Value::Integer(removed))
        }

        "EXISTS" => {
            if rest.is_empty() {
                return Err(wrong_args("exists"));
            }
            let mut db = shared.lock_db(*db_index);
            let mut found = 0;
            for key in rest {
                if db.exists(key) {
                    found += 1;
                }
            }
            Ok(Value::Integer(found))
        }

        "INCR" | "DECR" | "INCRBY" | "DECRBY" => increment(&name, rest, shared, *db_index),

        "APPEND" => {
            if rest.len() != 2 {
                return Err(wrong_args("append"));
            }
            let key = rest[0].clone();
            let mut db = shared.lock_db(*db_index);
            let mut value = db.get(&key).map(|value| value.to_vec()).unwrap_or_default();
            value.extend_from_slice(&rest[1]);
            let length = value.len();
            db.set_keep_ttl(key, value);
            Ok(Value::Integer(length as i64))
        }

        "STRLEN" => {
            let key = one_arg(rest, "strlen")?;
            let mut db = shared.lock_db(*db_index);
            Ok(Value::Integer(
                db.get(key).map(|value| value.len() as i64).unwrap_or(0),
            ))
        }

        "KEYS" => {
            let pattern = one_arg(rest, "keys")?;
            let mut db = shared.lock_db(*db_index);
            let keys = db.keys(pattern);
            Ok(Value::Array(Some(
                keys.into_iter().map(Value::bulk).collect(),
            )))
        }

        "TTL" | "PTTL" => {
            let key = one_arg(rest, &name)?;
            let mut db = shared.lock_db(*db_index);
            let remaining = match db.ttl(key) {
                Ttl::Missing => -2,
                Ttl::Persistent => -1,
                Ttl::Milliseconds(ms) => {
                    if name == "TTL" {
                        (ms / 1000) as i64
                    } else {
                        ms as i64
                    }
                }
            };
            Ok(Value::Integer(remaining))
        }

        "EXPIRE" | "PEXPIRE" => {
            if rest.len() != 2 {
                return Err(wrong_args(&name));
            }
            let key = &rest[0];
            let amount = parse_i64(&rest[1])
                .map_err(|_| "ERR value is not an integer or out of range".to_string())?;
            let mut db = shared.lock_db(*db_index);

            if amount <= 0 {
                return Ok(Value::Integer(if db.del(key) { 1 } else { 0 }));
            }

            let duration = if name == "EXPIRE" {
                Duration::from_secs(amount as u64)
            } else {
                Duration::from_millis(amount as u64)
            };
            let deadline = Instant::now()
                .checked_add(duration)
                .ok_or_else(|| "ERR invalid expire time".to_string())?;

            Ok(Value::Integer(if db.set_expire(key, Some(deadline)) {
                1
            } else {
                0
            }))
        }

        "PERSIST" => {
            let key = one_arg(rest, "persist")?;
            let mut db = shared.lock_db(*db_index);
            Ok(Value::Integer(if db.persist(key) { 1 } else { 0 }))
        }

        "TYPE" => {
            let key = one_arg(rest, "type")?;
            let mut db = shared.lock_db(*db_index);
            let kind = if db.exists(key) { "string" } else { "none" };
            Ok(Value::Simple(kind.to_string()))
        }

        "DBSIZE" => {
            let mut db = shared.lock_db(*db_index);
            Ok(Value::Integer(db.len() as i64))
        }

        "FLUSHDB" => {
            shared.lock_db(*db_index).clear();
            Ok(Value::ok())
        }

        "FLUSHALL" => {
            for index in 0..shared.databases.len() {
                shared.lock_db(index).clear();
            }
            Ok(Value::ok())
        }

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

        "INFO" => Ok(Value::bulk(info(shared))),

        // Handshake / introspection commands that tools such as redis-cli send.
        "HELLO" => {
            let protocol = match rest.first() {
                Some(version) => parse_i64(version)
                    .map_err(|_| "NOPROTO unsupported protocol version".to_string())?,
                None => 2,
            };
            if !(2..=2).contains(&protocol) {
                return Err("NOPROTO unsupported protocol version".to_string());
            }
            Ok(Value::Array(Some(vec![
                Value::bulk("server"),
                Value::bulk("mini-redis"),
                Value::bulk("version"),
                Value::bulk(env!("CARGO_PKG_VERSION")),
                Value::bulk("proto"),
                Value::Integer(2),
                Value::bulk("mode"),
                Value::bulk("standalone"),
                Value::bulk("role"),
                Value::bulk("master"),
                Value::bulk("modules"),
                Value::Array(Some(vec![])),
            ])))
        }
        "CLIENT" => Ok(Value::ok()),
        "COMMAND" => Ok(Value::Array(Some(vec![]))),
        "CONFIG" => Ok(Value::Array(Some(vec![]))),
        "RESET" => Ok(Value::Simple("RESET".to_string())),

        _ => Err(format!(
            "ERR unknown command '{}'",
            String::from_utf8_lossy(&args[0])
        )),
    }
}

fn set(shared: &Shared, db_index: usize, rest: &[Vec<u8>]) -> Result<Value, String> {
    if rest.len() < 2 {
        return Err(wrong_args("set"));
    }

    let key = rest[0].clone();
    let value = rest[1].clone();

    let mut ttl: Option<Duration> = None;
    let mut nx = false;
    let mut xx = false;
    let mut keep_ttl = false;

    let mut index = 2;
    while index < rest.len() {
        let option = String::from_utf8_lossy(&rest[index]).to_ascii_uppercase();
        match option.as_str() {
            "NX" => {
                nx = true;
                index += 1;
            }
            "XX" => {
                xx = true;
                index += 1;
            }
            "KEEPTTL" => {
                keep_ttl = true;
                index += 1;
            }
            "EX" | "PX" => {
                let argument = rest
                    .get(index + 1)
                    .ok_or_else(|| "ERR syntax error".to_string())?;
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
}

fn increment(
    name: &str,
    rest: &[Vec<u8>],
    shared: &Shared,
    db_index: usize,
) -> Result<Value, String> {
    let is_by = name == "INCRBY" || name == "DECRBY";
    let expected = if is_by { 2 } else { 1 };
    if rest.len() != expected {
        return Err(wrong_args(name));
    }

    let amount = if is_by { parse_i64(&rest[1])? } else { 1 };
    let step = if name.starts_with("DECR") {
        amount
            .checked_neg()
            .ok_or_else(|| "ERR increment or decrement would overflow".to_string())?
    } else {
        amount
    };

    let key = &rest[0];
    let mut db = shared.lock_db(db_index);

    let current = match db.get(key) {
        Some(bytes) => parse_i64(bytes)?,
        None => 0,
    };
    let updated = current
        .checked_add(step)
        .ok_or_else(|| "ERR increment or decrement would overflow".to_string())?;

    db.set_keep_ttl(key.clone(), updated.to_string().into_bytes());
    Ok(Value::Integer(updated))
}

fn info(shared: &Shared) -> String {
    let mut text = String::new();

    text.push_str("# Server\r\n");
    text.push_str(&format!("redis_version:{}\r\n", env!("CARGO_PKG_VERSION")));
    text.push_str("mini_redis:true\r\n");
    text.push_str(&format!(
        "uptime_in_seconds:{}\r\n",
        shared.started_at.elapsed().as_secs()
    ));

    text.push_str("\r\n# Clients\r\n");
    text.push_str(&format!(
        "connected_clients:{}\r\n",
        shared.connected_clients.load(Ordering::Relaxed)
    ));

    text.push_str("\r\n# Stats\r\n");
    text.push_str(&format!(
        "total_commands_processed:{}\r\n",
        shared.commands_processed.load(Ordering::Relaxed)
    ));

    text.push_str("\r\n# Keyspace\r\n");
    for (index, database) in shared.databases.iter().enumerate() {
        let mut database = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let keys = database.len();
        if keys > 0 {
            text.push_str(&format!(
                "db{}:keys={},expires={},avg_ttl=0\r\n",
                index,
                keys,
                database.expires_count()
            ));
        }
    }

    text
}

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
