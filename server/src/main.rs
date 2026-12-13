use mysync_server::{alerts::Alerts, router_with_alerts, store::StorageLimits, store::Store, Registration};
use std::path::PathBuf;
use std::sync::Arc;

mod backup_tools;

const HELP: &str = "mysync server

  mysync                 run the server
  mysync backup FILE     write a consistent copy of the database to FILE
                         (works while the server is running)
  mysync install-backup-tools APP [ALPINE_ROOT]
                         install this release's backup scripts (used by update.sh)
  mysync two-step-off USERNAME
                         turn two-step sign-in off for an account whose
                         authenticator app is lost
  mysync test-alert      send a test email, to check the alert settings
  mysync --version

Settings (environment variables):
  MYSYNC_LISTEN        address to listen on            (default 127.0.0.1:8080)
  MYSYNC_DATA          path of the database file       (default ./mysync.sqlite)
  MYSYNC_OBJECTS       private file directory, or instead configure
  MYSYNC_OBJECTS_REMOTE  rclone remote such as hetzner:bucket/objects
  MYSYNC_ACCOUNT_STORAGE_BYTES  bytes one account may persist (default 10 GiB)
  MYSYNC_SERVER_STORAGE_BYTES   bytes all accounts may persist (default 100 GiB)
  MYSYNC_ACCOUNT_OBJECTS        objects one account may persist (default 100000)
  MYSYNC_SERVER_OBJECTS         objects all accounts may persist (default 1000000)
  MYSYNC_ACCOUNT_ITEMS          items one account may persist (default 100000)
  MYSYNC_SERVER_ITEMS           items all accounts may persist (default 1000000)
  MYSYNC_ACCOUNT_REVISIONS      revisions one account may persist (default 1000000)
  MYSYNC_SERVER_REVISIONS       revisions all accounts may persist (default 10000000)
  MYSYNC_REGISTRATION  who may create an account:
                         first   only while there is no account yet (default)
                         open    anyone who can reach the server
                         closed  nobody
  MYSYNC_ORIGINS       web origins allowed to use the API from a browser,
                       comma-separated, such as https://notes.example.org
                       (default: any)
  MYSYNC_RESEND_TOKEN  an API key of resend.com. With it and the two below,
                       the server emails about sign-ins, a changed password,
                       two-step sign-in turned on or off, many failed
                       sign-ins, and a backup that failed
  MYSYNC_ALERT_FROM    the sender, such as mysync@example.org
  MYSYNC_ALERT_TO      where the emails go

Put it behind a reverse proxy that provides HTTPS.";

#[tokio::main]
async fn main() {
    let version = format!("{} ({})", env!("CARGO_PKG_VERSION"), option_env!("MYSYNC_COMMIT").unwrap_or("local build"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = PathBuf::from(std::env::var("MYSYNC_DATA").unwrap_or_else(|_| "mysync.sqlite".into()));
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {}
        ["--version"] => return println!("mysync {version}"),
        ["install-backup-tools", app, roots @ ..] if roots.len() <= 1 => {
            if let Err(e) = backup_tools::install(app.as_ref(), roots.first().map(|root| root.as_ref())) {
                exit(&format!("backup tool installation failed: {e}"));
            }
            return println!("backup tools installed");
        }
        ["backup", file] => {
            let result = if data.exists() {
                Store::open(&data, Registration::Closed)
                    .and_then(|store| store.backup(std::path::Path::new(file)))
                    .map_err(|e| format!("{e:?}"))
            } else {
                Err("there is no database".to_string())
            };
            if let Err(e) = result {
                let message = format!("backup of {} to {file} failed: {e}", data.display());
                if let Some(alerts) = Alerts::from_env() {
                    let text = format!("The backup of your mysync server's database failed.\n\n{message}");
                    if let Err(e) = alerts.send("mysync: backup failed", &text) {
                        eprintln!("alert email not sent: {e}");
                    }
                }
                exit(&message);
            }
            return println!("backup written to {file}");
        }
        ["test-alert"] => {
            let Some(alerts) = Alerts::from_env() else {
                exit("set MYSYNC_RESEND_TOKEN, MYSYNC_ALERT_FROM and MYSYNC_ALERT_TO first");
            };
            return match alerts.send("mysync: test", "Alert emails from your mysync server work.") {
                Ok(()) => println!("test email sent"),
                Err(e) => exit(&format!("test email not sent: {e}")),
            };
        }
        ["two-step-off", username] => {
            if !data.exists() {
                exit(&format!("no database at {}", data.display()));
            }
            let store = Store::open(&data, Registration::Closed).unwrap_or_else(|e| exit(&format!("{e:?}")));
            return match store.totp_reset(username) {
                Ok(true) => {
                    if let Some(alerts) = Alerts::from_env() {
                        let text = format!(
                            "Two-step sign-in was turned off for the account {username}, from the server's command line."
                        );
                        if let Err(e) = alerts.send("mysync: two-step sign-in turned off", &text) {
                            eprintln!("alert email not sent: {e}");
                        }
                    }
                    println!("two-step sign-in is now off for {username}")
                }
                Ok(false) => println!("two-step sign-in was not on for {username}, or there is no such account"),
                Err(e) => exit(&format!("{e:?}")),
            };
        }
        _ => return println!("{HELP}"),
    }
    let listen = std::env::var("MYSYNC_LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let registration = match std::env::var("MYSYNC_REGISTRATION").as_deref() {
        Ok("open") => Registration::Open,
        Ok("closed") => Registration::Closed,
        Ok("first") | Err(_) => Registration::First,
        Ok(other) => exit(&format!("MYSYNC_REGISTRATION must be first, open or closed, not {other:?}")),
    };

    let origins: Vec<String> = std::env::var("MYSYNC_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(|o| o.trim().trim_end_matches('/').to_string())
        .filter(|o| !o.is_empty())
        .collect();

    let limits = storage_limits();
    let store = Store::open(&data, registration)
        .unwrap_or_else(|e| exit(&format!("cannot open the database {}: {e:?}", data.display())))
        .with_storage_limits(limits);
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .unwrap_or_else(|e| exit(&format!("cannot listen on {listen}: {e}")));
    let alerts = Alerts::from_env();
    if alerts.is_some() {
        println!("alert emails are on");
    }
    println!("mysync {version} listening on http://{listen}, data in {}", data.display());

    // Finish the requests under way, then stop, on Ctrl-C or `kill`.
    #[cfg(not(unix))]
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let shutdown = async {
        let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signals");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    };
    if let Err(e) = axum::serve(
        listener,
        router_with_alerts(Arc::new(store), &origins, alerts)
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    {
        exit(&format!("server stopped: {e}"));
    }
}

fn exit(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}

fn storage_limits() -> StorageLimits {
    let defaults = StorageLimits::default();
    StorageLimits {
        account_bytes: limit("MYSYNC_ACCOUNT_STORAGE_BYTES", defaults.account_bytes),
        server_bytes: limit("MYSYNC_SERVER_STORAGE_BYTES", defaults.server_bytes),
        account_objects: limit("MYSYNC_ACCOUNT_OBJECTS", defaults.account_objects),
        server_objects: limit("MYSYNC_SERVER_OBJECTS", defaults.server_objects),
        account_items: limit("MYSYNC_ACCOUNT_ITEMS", defaults.account_items),
        server_items: limit("MYSYNC_SERVER_ITEMS", defaults.server_items),
        account_revisions: limit("MYSYNC_ACCOUNT_REVISIONS", defaults.account_revisions),
        server_revisions: limit("MYSYNC_SERVER_REVISIONS", defaults.server_revisions),
    }
}

fn limit(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Err(std::env::VarError::NotPresent) => default,
        Ok(value) => value
            .parse()
            .ok()
            .filter(|value| *value > 0)
            .unwrap_or_else(|| exit(&format!("{name} must be a whole number greater than zero"))),
        Err(std::env::VarError::NotUnicode(_)) => exit(&format!("{name} must be a whole number greater than zero")),
    }
}
