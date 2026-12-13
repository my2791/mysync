use mysync_core::{client, protocol::RegisterRequest};
use mysync_server::store::{Store, StoreError};
use mysync_server::{alerts::Alerts, router_with_alerts, Registration};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;

mod backup_tools;

const HELP: &str = "mysync server

  mysync                 run the server
  mysync create-account USERNAME
                         create an account here on the server's machine: asks
                         for its password, or reads it from standard input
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
  MYSYNC_REGISTRATION  who may create an account:
                         first   only while there is no account yet
                         open    anyone who can reach the server
                         closed  nobody (default)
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
        ["create-account", username] => {
            let (password, repeat) = passwords().unwrap_or_else(|e| exit(&format!("cannot read the password: {e}")));
            let request = account_request(username, &password, &repeat).unwrap_or_else(|e| exit(&e));
            // Whoever can run this can write the database: no registration
            // setting applies. It works while the server is running too.
            let created = Store::open(&data, Registration::Open).and_then(|store| store.register(&request));
            return match created {
                Ok(()) => println!("account created for {} in {}", request.username, data.display()),
                Err(StoreError::UsernameTaken) => exit("account not created: this username is taken"),
                Err(StoreError::Invalid(what)) => exit(&format!("account not created: {what}")),
                Err(e) => exit(&format!("account not created: {e:?}")),
            };
        }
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
    let registration = registration(std::env::var("MYSYNC_REGISTRATION")).unwrap_or_else(|e| exit(&e));

    let origins: Vec<String> = std::env::var("MYSYNC_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(|o| o.trim().trim_end_matches('/').to_string())
        .filter(|o| !o.is_empty())
        .collect();

    let store = Store::open(&data, registration)
        .unwrap_or_else(|e| exit(&format!("cannot open the database {}: {e:?}", data.display())));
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

fn registration(value: Result<String, std::env::VarError>) -> Result<Registration, String> {
    match value.as_deref() {
        Ok("open") => Ok(Registration::Open),
        Ok("closed") => Ok(Registration::Closed),
        Ok("first") => Ok(Registration::First),
        Err(std::env::VarError::NotPresent) => Ok(Registration::Closed),
        Err(std::env::VarError::NotUnicode(_)) => Err("MYSYNC_REGISTRATION must be valid UTF-8".into()),
        Ok(other) => Err(format!("MYSYNC_REGISTRATION must be first, open or closed, not {other:?}")),
    }
}

/// The password for a new account, and its repetition. At a terminal both
/// are asked for, unseen; otherwise the first line of standard input is it.
fn passwords() -> std::io::Result<(String, String)> {
    let stdin = std::io::stdin();
    let line = || {
        let mut line = String::new();
        stdin.lock().read_line(&mut line)?;
        Ok::<_, std::io::Error>(line.trim_end_matches(['\r', '\n']).to_string())
    };
    if !stdin.is_terminal() {
        let password = line()?;
        return Ok((password.clone(), password));
    }
    let echo = |on: bool| std::process::Command::new("stty").arg(if on { "echo" } else { "-echo" }).status();
    let hidden = echo(false).is_ok_and(|status| status.success());
    let ask = |what: &str| {
        eprint!("{what}{}: ", if hidden { "" } else { " (it shows as you type)" });
        std::io::stderr().flush()?;
        let answer = line();
        if hidden {
            eprintln!();
        }
        answer
    };
    let answers = ask("Password").and_then(|password| Ok((password, ask("Repeat password")?)));
    if hidden {
        let _ = echo(true);
    }
    answers
}

fn account_request(username: &str, password: &str, repeat: &str) -> Result<RegisterRequest, String> {
    if let Some(problem) = client::new_password_problem(password, repeat) {
        return Err(problem);
    }
    let request = client::register_request("", username, password).map_err(|e| e.to_string())?;
    let body = request.body.ok_or_else(|| "account request has no body".to_string())?;
    serde_json::from_str(&body).map_err(|e| format!("cannot prepare the account: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mysync_core::crypto;
    use mysync_core::protocol::LoginRequest;

    #[test]
    fn registration_is_closed_when_not_configured() {
        assert_eq!(registration(Err(std::env::VarError::NotPresent)).unwrap(), Registration::Closed);
    }

    #[test]
    fn explicit_registration_modes_still_work() {
        for (value, expected) in
            [("open", Registration::Open), ("closed", Registration::Closed), ("first", Registration::First)]
        {
            assert_eq!(registration(Ok(value.into())).unwrap(), expected);
        }
    }

    #[test]
    fn local_account_uses_the_normal_client_keys() {
        let password = "correct horse battery staple";
        assert!(account_request("owner", password, "something else").is_err());
        assert!(account_request("owner", "short", "short").is_err());
        let request = account_request(" Owner ", password, password).unwrap();
        let store = Store::in_memory(Registration::First).unwrap();
        store.register(&request).unwrap();

        let kdf = store.kdf_params("owner").unwrap();
        let keys = crypto::derive_password_keys(password, &kdf).unwrap();
        let login = LoginRequest {
            username: "owner".into(),
            auth_key: crypto::encode(&keys.auth_key),
            totp: None,
            device: String::new(),
        };
        assert!(store.login(&login).is_ok());
        assert_eq!(store.register(&request), Err(mysync_server::store::StoreError::RegistrationClosed));
    }
}
