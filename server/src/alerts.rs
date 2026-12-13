//! Emails about what happens to the server and its accounts: a sign-in, a
//! new password, two-step sign-in turned on or off, a run of wrong
//! passwords, a backup that failed.
//!
//! They go out through Resend (resend.com) and say only what the server
//! knows: names, addresses, times. It cannot read what it stores. Without
//! the settings below nothing is sent.
//!
//! The request is made by `curl`, which every machine the server runs on has,
//! so the server needs no TLS of its own.

use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A run of wrong passwords is reported once in this long, however long it lasts.
const BETWEEN_BURSTS: Duration = Duration::from_secs(60 * 60);
/// Repeated sign-ins to one account are represented by one alert in this long.
const BETWEEN_SIGN_INS: Duration = Duration::from_secs(15 * 60);
/// Alert delivery has one worker and no more than this many waiting messages.
const ALERT_QUEUE: usize = 16;
/// The most automatic provider requests allowed during one budget window.
const ALERT_BUDGET: usize = 30;
const ALERT_BUDGET_WINDOW: Duration = Duration::from_secs(60 * 60);

struct Alert {
    subject: String,
    text: String,
}

#[derive(Clone)]
struct Delivery {
    token: String,
    from: String,
    to: String,
    url: String,
}

#[derive(Default)]
struct Budget {
    recent: VecDeque<Instant>,
}

impl Budget {
    fn take(&mut self, now: Instant) -> bool {
        while self.recent.front().is_some_and(|at| now.duration_since(*at) >= ALERT_BUDGET_WINDOW) {
            self.recent.pop_front();
        }
        if self.recent.len() >= ALERT_BUDGET {
            return false;
        }
        self.recent.push_back(now);
        true
    }
}

pub struct Alerts {
    delivery: Delivery,
    queue: SyncSender<Alert>,
    budget: Mutex<Budget>,
    last_burst: Mutex<Option<Instant>>,
    last_sign_in: Mutex<HashMap<String, Instant>>,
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
        let delivery = Delivery { token: token.into(), from: from.into(), to: to.into(), url: url.into() };
        let worker = delivery.clone();
        let (queue, pending) = mpsc::sync_channel::<Alert>(ALERT_QUEUE);
        std::thread::spawn(move || {
            while let Ok(alert) = pending.recv() {
                if let Err(e) = worker.send(&alert.subject, &alert.text) {
                    eprintln!("alert email {:?} not sent: {e}", alert.subject);
                }
            }
        });
        Arc::new(Self {
            delivery,
            queue,
            budget: Mutex::default(),
            last_burst: Mutex::default(),
            last_sign_in: Mutex::default(),
        })
    }

    /// Sends an explicitly requested command-line email and waits for Resend.
    /// Automatic server alerts use the bounded `notify` path instead.
    pub fn send(&self, subject: &str, text: &str) -> Result<(), String> {
        self.delivery.send(subject, text)
    }

    /// Enqueues an automatic email without making a request wait. The fixed
    /// queue, single worker and hourly budget bound threads, child processes,
    /// descriptors and provider requests even during a sustained burst.
    pub fn notify(&self, subject: String, text: String) {
        let mut budget = self.budget.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !budget.take(Instant::now()) {
            eprintln!("alert email {subject:?} dropped: hourly alert budget is full");
            return;
        }
        match self.queue.try_send(Alert { subject, text }) {
            Ok(()) => {}
            Err(TrySendError::Full(alert)) => {
                eprintln!("alert email {:?} dropped: alert queue is full", alert.subject);
            }
            Err(TrySendError::Disconnected(alert)) => {
                eprintln!("alert email {:?} dropped: alert worker stopped", alert.subject);
            }
        }
    }

    /// Whether a successful sign-in should produce an email. Account names
    /// are normalized so aliases cannot bypass aggregation.
    pub(crate) fn sign_in_due(&self, account: &str, now: Instant) -> bool {
        let account = account.trim().to_lowercase();
        let mut recent = self.last_sign_in.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        recent.retain(|_, at| now.duration_since(*at) < BETWEEN_SIGN_INS);
        if recent.contains_key(&account) {
            return false;
        }
        recent.insert(account, now);
        true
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

impl Delivery {
    /// Sends an email and waits for Resend's answer.
    fn send(&self, subject: &str, text: &str) -> Result<(), String> {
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

    #[test]
    fn repeated_sign_ins_are_aggregated_by_account() {
        let alerts = Alerts::new("t", "f", "t", "u");
        let start = Instant::now();
        assert!(alerts.sign_in_due(" Ada ", start));
        assert!(!alerts.sign_in_due("ada", start + Duration::from_secs(14 * 60)));
        assert!(alerts.sign_in_due("grace", start + Duration::from_secs(14 * 60)));
        assert!(alerts.sign_in_due("ADA", start + Duration::from_secs(16 * 60)));
    }

    #[test]
    fn automatic_alerts_have_an_hourly_budget() {
        let mut budget = Budget::default();
        let start = Instant::now();
        for _ in 0..ALERT_BUDGET {
            assert!(budget.take(start));
        }
        assert!(!budget.take(start));
        assert!(budget.take(start + ALERT_BUDGET_WINDOW));
    }
}
