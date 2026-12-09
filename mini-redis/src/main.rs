use std::env;
use std::net::TcpListener;
use std::process;
use std::sync::Arc;

use mini_redis::server;
use mini_redis::store::Shared;

const HELP: &str = "\
mini-redis - a tiny Redis-compatible server written in Rust

Usage: mini-redis [OPTIONS]

Options:
  -p, --port <PORT>         Port to listen on            [default: 6379]
  -b, --bind <ADDRESS>      Address to bind to           [default: 127.0.0.1]
      --databases <COUNT>   Number of databases          [default: 16]
  -h, --help                Print this help message
  -v, --version             Print the version
";

struct Config {
    bind: String,
    port: u16,
    databases: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bind: "127.0.0.1".to_string(),
            port: 6379,
            databases: 16,
        }
    }
}

fn main() {
    if let Err(message) = run() {
        eprintln!("error: {message}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let config = parse_args(env::args().skip(1))?;

    let shared = Arc::new(Shared::new(config.databases));
    let listener = TcpListener::bind((config.bind.as_str(), config.port))
        .map_err(|error| format!("failed to bind {}:{}: {error}", config.bind, config.port))?;

    println!("mini-redis {}", env!("CARGO_PKG_VERSION"));
    println!("listening on {}:{}", config.bind, config.port);
    println!("ready to accept connections");

    server::serve(listener, shared).map_err(|error| format!("server error: {error}"))
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Config, String> {
    let mut config = Config::default();
    let mut args = args.peekable();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                process::exit(0);
            }
            "-v" | "--version" => {
                println!("mini-redis {}", env!("CARGO_PKG_VERSION"));
                process::exit(0);
            }
            "-p" | "--port" => {
                config.port = parse_next(&mut args, "port")?
                    .parse()
                    .map_err(|_| "port must be a number between 0 and 65535".to_string())?;
            }
            "-b" | "--bind" => {
                config.bind = parse_next(&mut args, "bind")?;
            }
            "--databases" => {
                config.databases = parse_next(&mut args, "databases")?
                    .parse()
                    .map_err(|_| "databases must be a positive number".to_string())?;
            }
            other => return Err(format!("unexpected argument '{other}' (try --help)")),
        }
    }

    Ok(config)
}

fn parse_next(args: &mut impl Iterator<Item = String>, name: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for --{name}"))
}
