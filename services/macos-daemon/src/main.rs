//! `vpnflow-daemon run` — started by launchd as root.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("vpnflow-daemon only runs on macOS");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() {
    use std::path::Path;
    use std::sync::Arc;

    use tokio::signal::unix::{SignalKind, signal};
    use tokio_util::sync::CancellationToken;
    use vpnflow_daemon::handler::Daemon;
    use vpnflow_daemon::server::{Server, console_user_policy};
    use vpnflow_daemon::store::ConfigStore;

    if std::env::args().nth(1).as_deref() != Some("run") {
        eprintln!("usage: vpnflow-daemon run");
        std::process::exit(2);
    }
    tracing_subscriber::fmt().with_target(false).init();

    let store = match ConfigStore::production() {
        Ok(s) => Arc::new(s),
        Err(e) => {
            tracing::error!("cannot open the profile store: {e}");
            std::process::exit(1);
        }
    };
    // Undo DNS left behind by a crash of a previous run.
    vpnflow_daemon::tunnel::TunnelManager::restore_dns().await;
    // And a tailnet resolver file left behind the same way.
    if let Err(e) = vpnflow_daemon::resolver::apply(
        std::path::Path::new(vpnflow_daemon::resolver::RESOLVER_DIR),
        None,
    ) {
        tracing::warn!("could not remove the tailnet resolver file: {e}");
    }

    let server = match Server::bind(Path::new(aegis_macos::SOCKET_PATH), console_user_policy) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("cannot bind {}: {e}", aegis_macos::SOCKET_PATH);
            std::process::exit(1);
        }
    };
    let daemon = Arc::new(Daemon::new(store));
    let stop = CancellationToken::new();
    let run = tokio::spawn(server.run(Arc::clone(&daemon), stop.clone()));

    let refresh = tokio::spawn({
        let daemon = Arc::clone(&daemon);
        async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                daemon.tunnel().refresh_bypass().await;
            }
        }
    });

    let mut term = signal(SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    refresh.abort();
    stop.cancel();
    let _ = run.await;
    daemon.tunnel().shutdown().await; // the kill switch deliberately stays
}
