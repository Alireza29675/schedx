//! The web dashboard: a small HTTP server with a JSON API on top of `ops`,
//! and a user interface that is compiled in.
//!
//! Whoever can use the API can run commands as this user. Therefore it
//! listens on this computer only unless told otherwise, and every request
//! needs a token.

mod activity;
mod api;
mod auth;
mod browser;
mod history_cache;
mod http;
mod server;

use std::time::Duration;

use anyhow::Result;

use crate::cli::DashboardArgs;
use crate::engine::process::{catch_stop_signals, sleep_unless_stopped};
use crate::fail;
use crate::store::paths;
use server::{Options, Server};

/// Serve the dashboard until stopped.
pub fn run(args: &DashboardArgs) -> Result<()> {
    paths::ensure_dirs()?;
    let options = Options {
        host: args.host.clone(),
        port: args.port,
        read_only: args.read_only,
    };
    let server = match Server::start(options) {
        Ok(server) => server,
        Err(e) => {
            // Perhaps it is just open already, for example in the daemon.
            let Some(running) = browser::running_dashboard(&args.host, args.port) else {
                return Err(e);
            };
            if args.read_only && !running.read_only {
                fail!(
                    Usage,
                    "A dashboard that allows changes is already running here. \
                     Stop it, or choose another --port."
                );
            }
            eprintln!("The dashboard is already running.");
            announce(
                &running.url_with_token,
                &running.url_for_browser,
                args.no_open,
            );
            return Ok(());
        }
    };
    catch_stop_signals();
    if !server.is_local() {
        eprintln!(
            "Warning: anyone who can reach this address and has the token can run commands as you.\n\
             The connection is not encrypted. Safer: ssh -L {port}:127.0.0.1:{port} <this computer>",
            port = args.port
        );
    }
    announce(
        &server.url_with_token(),
        &server.url_for_browser(),
        args.no_open,
    );
    eprintln!("Press Ctrl-C to stop it.");
    while sleep_unless_stopped(Duration::from_secs(3_600)) {}
    Ok(())
}

fn announce(url_with_token: &str, url_for_browser: &str, no_open: bool) {
    println!("Dashboard: {url_with_token}");
    if !no_open {
        browser::open(url_for_browser);
    }
}

/// Serve the dashboard next to the daemon.
pub fn serve_in_background(port: u16) -> Result<()> {
    let server = Server::start(Options {
        host: "127.0.0.1".to_string(),
        port,
        read_only: false,
    })?;
    eprintln!("Dashboard: {}", server.url_with_token());
    Ok(())
}
