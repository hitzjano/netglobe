//! Plain text output, for terminals and for testing without a window.

use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::ipfilter::Scope;
use crate::model::Connection;
use crate::{timing, worker};

pub fn run(demo: bool, once: bool) -> Result<(), String> {
    let (sender, receiver) = mpsc::channel();
    let shared = worker::start(demo, move || {
        let _ = sender.send(());
    });
    loop {
        receiver.recv_timeout(Duration::from_secs(30)).map_err(|_| "Capturing takes too long")?;
        let connections = worker::lock(&shared.connections).clone()?;
        let text = table(&connections, Instant::now());
        // A closed pipe, as in `netglobe --console | head`, is a normal end.
        if writeln!(std::io::stdout(), "{text}").is_err() || once {
            return Ok(());
        }
    }
}

fn table(connections: &[Connection], now: Instant) -> String {
    let mut text = format!(
        "{:<22} {:>7} {:<5} {:<10} {:<46} {:>5} {:<8} {:>7} {:<8} {:<8} {}\n",
        "PROGRAM", "PID", "PROTO", "KIND", "REMOTE", "AGE", "SCOPE", "TRAVEL", "SEEN", "SENT", "PLACE"
    );
    let mut hidden = 0;
    for c in connections.iter().filter(|c| c.ended.is_none() && c.scope != Scope::Loopback) {
        let Some((ip, port)) = c.key.remote else {
            hidden += 1;
            continue;
        };
        let remote = std::net::SocketAddr::new(ip, port).to_string();
        let place = c.geo.place.as_ref().map(|p| p.name()).unwrap_or_default();
        let network = c.geo.network.as_deref().map(|n| format!(" ({n})")).unwrap_or_default();
        text += &format!(
            "{:<22} {:>7} {:<5} {:<10} {}{:<45} {:>4}s {:<8} {:>7} {:<8} {:<8} {place}{network}\n",
            c.program(),
            c.pid.map_or("-".into(), |p| p.to_string()),
            c.key.transport.label(),
            c.kind.label(),
            if c.incoming { "<" } else { ">" },
            remote,
            c.age(now).as_secs(),
            format!("{:?}", c.scope),
            c.round_trip().map_or("-".into(), timing::milliseconds),
            timing::clock(c.noticed),
            c.traffic.and_then(|t| t.last_sent).map_or("-".into(), timing::clock),
        );
    }
    text + &format!("{hidden} UDP sockets without a visible destination\n")
}
