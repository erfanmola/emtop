mod config;
mod hub;
mod metrics;
mod server;
mod ui;

use std::process::ExitCode;

use config::{Config, DEFAULT_PORT};

/// Invented data instead of this machine's: screenshot builds and tests only.
pub const DEMO: bool = cfg!(any(test, feature = "demo"));

const HELP: &str = "\
emtop - system monitor with a network API

USAGE:
  emtop [OPTIONS]            open the TUI
  emtop serve [OPTIONS]      headless: only the API (for companion apps)
  emtop snapshot             print one JSON snapshot and exit
  emtop token                print the API token

OPTIONS:
  -l, --listen [ADDR]        serve the API; ADDR is ip:port, a port, or omitted
                             for 0.0.0.0:9420 (serve listens by default)
      --no-auth              serve without a token (anyone on the network can read)
  -i, --interval <MS>        refresh interval, 250-10000 (default 1000)
      --theme <NAME>         midnight, gruvbox, nord, terminal
      --color <MODE>         auto, truecolor, 256
  -h, --help
  -V, --version
";

struct Args {
    command: String,
    listen: Option<String>,
    no_auth: bool,
    interval: Option<u64>,
    theme: Option<String>,
    color: Option<String>,
}

fn parse() -> Result<Args, String> {
    let mut args = Args {
        command: String::new(),
        listen: None,
        no_auth: false,
        interval: None,
        theme: None,
        color: None,
    };
    let mut it = std::env::args().skip(1).peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => args.command = "help".into(),
            "-V" | "--version" => args.command = "version".into(),
            "serve" | "snapshot" | "token" if args.command.is_empty() => args.command = a,
            "--no-auth" => args.no_auth = true,
            "-l" | "--listen" => {
                let value =
                    it.next_if(|v| !v.starts_with('-') && v.chars().any(|c| c.is_ascii_digit()));
                args.listen = Some(address(value)?);
            }
            "-i" | "--interval" => {
                let v = it.next().ok_or("--interval needs a value")?;
                let ms: u64 = v.parse().map_err(|_| format!("bad interval: {v}"))?;
                args.interval = Some(ms.clamp(250, 10_000));
            }
            "--theme" => args.theme = Some(it.next().ok_or("--theme needs a value")?),
            "--color" => args.color = Some(it.next().ok_or("--color needs a value")?),
            _ => return Err(format!("unknown argument: {a}")),
        }
    }
    Ok(args)
}

/// Accepts "ip:port", a bare port, or nothing.
fn address(value: Option<String>) -> Result<String, String> {
    let Some(v) = value else {
        return Ok(format!("0.0.0.0:{DEFAULT_PORT}"));
    };
    if let Ok(port) = v.parse::<u16>() {
        return Ok(format!("0.0.0.0:{port}"));
    }
    v.parse::<std::net::SocketAddr>()
        .map(|a| a.to_string())
        .map_err(|_| format!("bad listen address: {v} (expected ip:port)"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("emtop: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = parse()?;
    let saved = Config::load();
    let mut cfg = saved.clone();
    if let Some(v) = args.interval {
        cfg.interval_ms = v;
    }
    cfg.interval_ms = cfg.interval_ms.clamp(250, 10_000);
    if let Some(v) = args.theme {
        cfg.theme = v;
    }
    if let Some(v) = args.color {
        cfg.color = v;
    }
    let token = || config::token().map_err(|e| format!("cannot create token: {e}"));

    match args.command.as_str() {
        "help" => print!("{HELP}"),
        "version" => println!("emtop {}", env!("CARGO_PKG_VERSION")),
        "token" => println!("{}", token()?),
        "snapshot" => {
            let hub = hub::Hub::start(cfg.interval_ms, false, || {});
            if !hub.wait_newer(0, std::time::Duration::from_secs(10)) {
                return Err("timed out while sampling".into());
            }
            let text = serde_json::to_string_pretty(&*hub.snapshot()).map_err(|e| e.to_string())?;
            println!("{text}");
        }
        "serve" => {
            let listen = match args.listen {
                Some(a) => a,
                None if !cfg.listen.is_empty() => cfg.listen.clone(),
                None => address(None)?,
            };
            let auth = if args.no_auth { None } else { Some(token()?) };
            let hub = hub::Hub::start(cfg.interval_ms, false, || {});
            let server = server::start(hub, &listen, auth)
                .map_err(|e| format!("cannot listen on {listen}: {e}"))?;
            println!("emtop: serving http://{}", server.addr);
            if args.no_auth {
                println!("emtop: WARNING: no authentication");
            } else {
                println!("emtop: clients send 'Authorization: Bearer <token>' (see `emtop token`)");
            }
            loop {
                std::thread::park();
            }
        }
        _ => {
            let listen = args
                .listen
                .or_else(|| (!cfg.listen.is_empty()).then(|| cfg.listen.clone()));
            let auth = match &listen {
                Some(_) if !args.no_auth => Some(token()?),
                _ => None,
            };
            ui::run(cfg, saved, listen, auth).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
