//! A simple TCP server: one thread per connection.

use std::io::{self, BufReader, BufWriter, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;

use crate::command;
use crate::resp::{self, ReadError, Value};
use crate::store::Shared;

/// Accept connections forever, handling each one on its own thread.
pub fn serve(listener: TcpListener, shared: Arc<Shared>) -> io::Result<()> {
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let shared = Arc::clone(&shared);
                thread::spawn(move || {
                    shared.connected_clients.fetch_add(1, Ordering::Relaxed);
                    if let Err(error) = handle_client(&shared, stream) {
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
                    }
                    shared.connected_clients.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Err(error) => {
                // A failed accept should not kill the server.
                eprintln!("accept failed: {error}");
            }
        }
    }
    Ok(())
}

fn handle_client(shared: &Shared, stream: TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;

    let read_half = stream.try_clone()?;
    let mut reader = BufReader::new(read_half);
    let mut writer = BufWriter::new(stream);
    let mut db_index = 0usize;

    loop {
        let args = match resp::read_command(&mut reader) {
            Ok(Some(args)) => args,
            Ok(None) => return Ok(()),
            Err(ReadError::Io(error)) => return Err(error),
            Err(ReadError::Protocol(message)) => {
                let reply = Value::error(format!("ERR Protocol error: {message}"));
                let _ = writer.write_all(&reply.encode());
                let _ = writer.flush();
                return Ok(());
            }
        };

        if args.is_empty() {
            continue;
        }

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
