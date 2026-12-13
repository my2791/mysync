//! Emails about what happens to the server and its accounts: a sign-in, a
//! new password, two-step sign-in turned on or off, a run of wrong
//! passwords, a storage limit that was reached, a backup that failed.
//!
//! They go out through Resend (resend.com) and say only what the server
//! knows: names, addresses, times. It cannot read what it stores. Without
//! the settings below nothing is sent.
//!
//! The request is made by `curl`, which every machine the server runs on has,
//! so the server needs no TLS of its own.

use serde_json::json;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A run of wrong passwords is reported once in this long, however long it lasts.
const BETWEEN_BURSTS: Duration = Duration::from_secs(60 * 60);

pub struct Alerts {
    token: String,
    from: String,
    to: String,
    url: String,
    last_burst: Mutex<Option<Instant>>,
}

impl Alerts {
    /// From `MYSYNC_RESEND_TOKEN`, `MYSYNC_ALERT_FROM` and `MYSYNC_ALERT_TO`;
    /// `None` unless all three are set.
    pub fn from_env() -> Option<Arc<Self>> {
        let var = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let url = var("MYSYNC_RESEND_URL").unwrap_or_else(|| "https://api.resend.com/emails".into());
        Some(Self::new(&var("MYSYNC_RESEND_TOKEN")?, &var("MYSYNC_ALERT_FROM")?, &var("MYSYNC_ALERT_TO")?, &url))
    }

    pub fn new(token: &str, from: &str, to: &str, url: &str) -> Arc<Self> {
        Arc::new(Self {
            token: token.into(),
            from: from.into(),
            to: to.into(),
            url: url.into(),
            last_burst: Mutex::default(),
        })
    }

    /// Sends an email and waits for Resend's answer.
    pub fn send(&self, subject: &str, text: &str) -> Result<(), String> {
        let body = json!({ "from": self.from, "to": [self.to], "subject": subject, "text": text }).to_string();
        // Everything goes to curl on its standard input, as a configuration
        // file, so the token never shows in the list of processes.
        let config = format!(
            "url = {}\nheader = {}\nheader = \"Content-Type: application/json\"\ndata = {}\n",
            quoted(&self.url),
            quoted(&format!("Authorization: Bearer {}", self.token)),
            quoted(&body),
        );
        let mut curl = Command::new("curl")
            .args(["--silent", "--show-error", "--fail-with-body", "--max-time", "30", "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        let written = curl.stdin.take().map(|mut stdin| stdin.write_all(config.as_bytes()));
        let output = curl.wait_with_output().map_err(|e| format!("curl: {e}"))?;
        if let Some(Err(e)) = written {
            return Err(format!("curl: {e}"));
        }
        if output.status.success() {
            return Ok(());
        }
        let said = [output.stderr, output.stdout].concat();
        Err(String::from_utf8_lossy(&said).trim().chars().take(500).collect())
    }

    /// Sends an email without making anyone wait for it. A failure is logged.
    pub fn notify(self: &Arc<Self>, subject: String, text: String) {
        let alerts = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = alerts.send(&subject, &text) {
                eprintln!("alert email {subject:?} not sent: {e}");
            }
        });
    }

    /// Whether a run of wrong passwords is to be reported now: not if one
    /// was within the last hour.
    pub(crate) fn burst_due(&self, now: Instant) -> bool {
        let mut last = self.last_burst.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if last.is_some_and(|at| now.duration_since(at) < BETWEEN_BURSTS) {
            return false;
        }
        *last = Some(now);
        true
    }
}

/// A value of a curl configuration file.
fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' | '"' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Something a visitor sent (a name, a browser's description), made safe to
/// quote in an email: one line, not long.
pub(crate) fn plain(value: &str) -> String {
    let short: String = value.chars().filter(|c| !c.is_control()).take(120).collect();
    if short.is_empty() {
        "unknown".into()
    } else {
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_for_curl_are_quoted() {
        assert_eq!(quoted(r#"{"a":"b\n"}"#), r#""{\"a\":\"b\\n\"}""#);
        assert_eq!(quoted("a\nb"), r#""a\nb""#);
    }

    #[test]
    fn what_a_visitor_sent_is_one_short_line() {
        assert_eq!(plain("ada\r\nBcc: x"), "adaBcc: x");
        assert_eq!(plain(&"x".repeat(500)).len(), 120);
        assert_eq!(plain(""), "unknown");
    }

    #[test]
    fn a_run_of_wrong_passwords_is_reported_once_an_hour() {
        let alerts = Alerts::new("t", "f", "t", "u");
        let start = Instant::now();
        assert!(alerts.burst_due(start));
        assert!(!alerts.burst_due(start + Duration::from_secs(59 * 60)));
        assert!(alerts.burst_due(start + Duration::from_secs(61 * 60)));
    }
}
