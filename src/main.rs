//! Windows launcher child and standalone loopback worker.

use anyhow::{Context, Result, bail};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::thread;
use streameast::{buffer::Http, server::Server, upgrade};

struct Options {
    bind: IpAddr,
    port: u16,
    mirror: String,
    public_url: Option<String>,
    catalog_refresh: u64,
    parent_pipe: bool,
}

fn mirror(raw: &str) -> String {
    raw.trim_end_matches('/').to_owned()
}

/// Environment variables set the defaults so container hosts can configure the
/// worker. An empty variable counts as unset, and a command-line flag wins.
fn options(
    mut args: impl Iterator<Item = String>,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<Options>> {
    let var = |key: &str| {
        var(key)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let mut o = Options {
        bind: Ipv4Addr::LOCALHOST.into(),
        port: 7000,
        mirror: var("STREAMEAST_MIRROR")
            .as_deref()
            .map(mirror)
            .unwrap_or_default(),
        public_url: var("STREAMEAST_PUBLIC_URL"),
        catalog_refresh: 0,
        parent_pipe: false,
    };
    if let Some(bind) = var("STREAMEAST_BIND") {
        o.bind = bind.parse().context("Invalid STREAMEAST_BIND address")?;
    }
    if let Some(seconds) = var("STREAMEAST_CATALOG_REFRESH") {
        o.catalog_refresh = seconds
            .parse()
            .context("Invalid STREAMEAST_CATALOG_REFRESH")?;
    }
    if let Some(port) = var("STREAMEAST_PORT") {
        o.port = port.parse().context("Invalid STREAMEAST_PORT")?;
    }
    while let Some(arg) = args.next() {
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
        let mut take_value = || {
            value
                .map(str::to_owned)
                .or_else(|| args.next())
                .context("Missing option value")
        };
        match flag {
            "--port" => o.port = take_value()?.parse::<u16>().context("Invalid local port")?,
            "--bind" => o.bind = take_value()?.parse().context("Invalid bind address")?,
            "--mirror" => o.mirror = mirror(&take_value()?),
            "--public-url" => o.public_url = Some(take_value()?),
            "--catalog-refresh" => {
                o.catalog_refresh = take_value()?
                    .parse()
                    .context("Invalid catalog refresh seconds")?
            }
            "--parent-pipe" if value.is_none() => o.parent_pipe = true,
            "--version" | "-V" => {
                println!("streameast {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--help" | "-h" => {
                println!(
                    "streameast [--port PORT] [--bind ADDRESS] [--public-url URL] [--catalog-refresh SECONDS] [--mirror LISTED_ORIGIN] [--parent-pipe]\n\
                    Use port 0 for a free local port. The default port is 7000.\n\
                    The default bind address is 127.0.0.1. Use 0.0.0.0 to serve other devices.\n\
                    Without --public-url, playback links use each request's Host and X-Forwarded-* headers.\n\
                    Variables STREAMEAST_PORT, STREAMEAST_BIND, STREAMEAST_PUBLIC_URL and STREAMEAST_MIRROR\n\
                    set the same options. Flags win over variables.\n\
                    --catalog-refresh reuses the schedule for that many seconds. The default 0 fetches it\n\
                    for every catalog request. STREAMEAST_CATALOG_REFRESH sets the same option.\n\
                    With --parent-pipe the worker exits when the launching process closes stdin."
                );
                return Ok(None);
            }
            _ => bail!("Unknown option. See --help for worker options."),
        }
    }
    Ok(Some(o))
}

fn main() -> Result<()> {
    if std::env::args().skip(1).eq(["--playback-worker"]) {
        return upgrade::serve_worker(std::sync::Arc::new(Http::new()?));
    }
    let Some(o) = options(std::env::args().skip(1), |key| std::env::var(key).ok())? else {
        return Ok(());
    };

    let mut server = Server::listen(o.bind, o.port, o.mirror)?
        .with_refresh_interval(std::time::Duration::from_secs(o.catalog_refresh));
    if let Some(url) = &o.public_url {
        server = server.with_public_url(url)?;
    }
    if o.parent_pipe {
        if let Some((root, release)) = upgrade::installed_release(&std::env::current_exe()?) {
            server = server.with_updates(root, release);
        }
        let child = server.clone();
        thread::Builder::new()
            .name("parent-pipe".into())
            .spawn(move || {
                let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
                child.shutdown();
            })?;
        println!("PORT {}", server.port());
    } else {
        let base = match (&o.public_url, server.address()) {
            (Some(url), _) => url.trim_end_matches('/').to_owned(),
            (None, ip) if ip.is_loopback() => format!("http://127.0.0.1:{}", server.port()),
            (None, _) => format!("http://<server-address>:{}", server.port()),
        };
        println!("Install in Stremio at {base}/manifest.json");
    }
    io::stdout().flush()?;
    server.serve()
}

#[cfg(test)]
mod tests {
    use super::{Options, options};
    use std::net::IpAddr;

    fn parse(args: &[&str], vars: &[(&str, &str)]) -> anyhow::Result<Options> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        options(args.iter().map(|a| a.to_string()), |key| {
            vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        })
        .map(|o| o.expect("not --help or --version"))
    }

    fn ip(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }

    #[test]
    fn defaults_match_upstream() {
        let o = parse(&[], &[]).unwrap();
        assert_eq!(o.bind, ip("127.0.0.1"));
        assert_eq!(o.port, 7000);
        assert_eq!(o.mirror, "");
        assert_eq!(o.public_url, None);
        assert!(!o.parent_pipe);
    }

    #[test]
    fn variables_apply() {
        let o = parse(
            &[],
            &[
                ("STREAMEAST_BIND", "0.0.0.0"),
                ("STREAMEAST_PORT", "7100"),
                ("STREAMEAST_PUBLIC_URL", "https://x.example.com"),
                ("STREAMEAST_MIRROR", "https://m.example.com/"),
            ],
        )
        .unwrap();
        assert_eq!(o.bind, ip("0.0.0.0"));
        assert_eq!(o.port, 7100);
        assert_eq!(o.public_url.as_deref(), Some("https://x.example.com"));
        assert_eq!(o.mirror, "https://m.example.com");
    }

    #[test]
    fn flags_win_over_variables() {
        let o = parse(
            &[
                "--port",
                "7200",
                "--bind=::",
                "--public-url",
                "https://f.example.com",
            ],
            &[
                ("STREAMEAST_PORT", "7100"),
                ("STREAMEAST_BIND", "0.0.0.0"),
                ("STREAMEAST_PUBLIC_URL", "https://v.example.com"),
            ],
        )
        .unwrap();
        assert_eq!(o.port, 7200);
        assert_eq!(o.bind, ip("::"));
        assert_eq!(o.public_url.as_deref(), Some("https://f.example.com"));
    }

    #[test]
    fn empty_variables_are_unset() {
        let o = parse(
            &[],
            &[
                ("STREAMEAST_BIND", ""),
                ("STREAMEAST_PORT", " "),
                ("STREAMEAST_PUBLIC_URL", ""),
                ("STREAMEAST_MIRROR", ""),
            ],
        )
        .unwrap();
        assert_eq!(o.bind, ip("127.0.0.1"));
        assert_eq!(o.port, 7000);
        assert_eq!(o.public_url, None);
        assert_eq!(o.mirror, "");
    }

    #[test]
    fn catalog_refresh_defaults_to_zero_and_is_configurable() {
        assert_eq!(parse(&[], &[]).unwrap().catalog_refresh, 0);
        assert_eq!(
            parse(&[], &[("STREAMEAST_CATALOG_REFRESH", "")])
                .unwrap()
                .catalog_refresh,
            0
        );
        assert_eq!(
            parse(&[], &[("STREAMEAST_CATALOG_REFRESH", "30")])
                .unwrap()
                .catalog_refresh,
            30
        );
        let flag = parse(
            &["--catalog-refresh", "45"],
            &[("STREAMEAST_CATALOG_REFRESH", "30")],
        );
        assert_eq!(flag.unwrap().catalog_refresh, 45);
        assert!(parse(&[], &[("STREAMEAST_CATALOG_REFRESH", "x")]).is_err());
    }

    #[test]
    fn bad_values_are_errors() {
        assert!(parse(&["--bind", "nope"], &[]).is_err());
        assert!(parse(&[], &[("STREAMEAST_PORT", "x")]).is_err());
        assert!(parse(&[], &[("STREAMEAST_BIND", "nope")]).is_err());
        assert!(parse(&["--public-url"], &[]).is_err());
        assert!(parse(&["--unknown"], &[]).is_err());
    }
}
