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
use std::collections::VecDeque;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A run of wrong passwords is reported once in this long, however long it lasts.
const BETWEEN_BURSTS: Duration = Duration::from_secs(60 * 60);
/// Emails go out one after the other, and no more than this many wait their
/// turn: a burst cannot start threads and `curl`s without end.
const ALERT_QUEUE: usize = 16;
/// The most emails in an hour. What goes beyond is logged, not sent, and
/// the next email that is sent says how many were left out.
const ALERT_BUDGET: usize = 30;
/// Of those, the most that may be about sign-ins. Whoever holds a password
/// can sign in as often as they like; the rest is kept for what matters
/// more: a changed password, two-step sign-in turned off, a run of guesses.
const SIGN_IN_BUDGET: usize = 20;
const ALERT_BUDGET_WINDOW: Duration = Duration::from_secs(60 * 60);

/// What an email is about, as far as the hourly budget cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum About {
    SignIn,
    Protection,
}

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
    /// How many were left out since the last one that was sent.
    left_out: usize,
}

impl Budget {
    /// Whether one more may be sent now, and if so how many were left out before it.
    fn take(&mut self, about: About, now: Instant) -> Option<usize> {
        while self.recent.front().is_some_and(|at| now.duration_since(*at) >= ALERT_BUDGET_WINDOW) {
            self.recent.pop_front();
        }
        let most = if about == About::SignIn { SIGN_IN_BUDGET } else { ALERT_BUDGET };
        if self.recent.len() >= most {
            self.left_out += 1;
            return None;
        }
        self.recent.push_back(now);
        Some(std::mem::take(&mut self.left_out))
    }
}

pub struct Alerts {
    delivery: Delivery,
    queue: SyncSender<Alert>,
    budget: Mutex<Budget>,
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
        Arc::new(Self { delivery, queue, budget: Mutex::default(), last_burst: Mutex::default() })
    }

    /// Sends an email and waits for Resend's answer: for the command line,
    /// which says how it went. The server itself uses `notify`.
    pub fn send(&self, subject: &str, text: &str) -> Result<(), String> {
        self.delivery.send(subject, text)
    }

    /// Sends an email without making anyone wait for it. A failure is
    /// logged, and so is an email that was not sent because too many were
    /// within the hour or wait already.
    pub(crate) fn notify(&self, about: About, subject: String, mut text: String) {
        let taken = self.budget.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take(about, Instant::now());
        let Some(left_out) = taken else {
            eprintln!("alert email {subject:?} not sent: too many within the hour");
            return;
        };
        if left_out > 0 {
            text.push_str(&format!(
                "\n\n{left_out} earlier alert(s) were not sent, because there were too many within an hour. \
                 The server's log names them."
            ));
        }
        match self.queue.try_send(Alert { subject, text }) {
            Ok(()) => {}
            Err(TrySendError::Full(alert)) => {
                eprintln!("alert email {:?} not sent: too many are waiting", alert.subject);
            }
            Err(TrySendError::Disconnected(alert)) => {
                eprintln!("alert email {:?} not sent: the sender has stopped", alert.subject);
            }
        }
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

/// The account a failed sign-in named, for a message. Anybody can send any
/// name, so only what could be an account's name is repeated: other text
/// would be the sender's words in the server's own message.
pub(crate) fn account_named(username: &str) -> String {
    crate::store::normalize_username(username).unwrap_or_else(|_| "(not an account's name)".into())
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
        assert_eq!(account_named(" Ada "), "ada");
        assert_eq!(account_named("URGENT: verify at https://evil.example"), "(not an account's name)");
        assert_eq!(account_named(""), "(not an account's name)");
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
    fn emails_have_an_hourly_budget_and_sign_ins_only_a_part_of_it() {
        let mut budget = Budget::default();
        let start = Instant::now();
        for _ in 0..SIGN_IN_BUDGET {
            assert_eq!(budget.take(About::SignIn, start), Some(0));
        }
        // Sign-ins have had theirs; what matters more still goes out.
        assert_eq!(budget.take(About::SignIn, start), None);
        assert_eq!(budget.take(About::SignIn, start), None);
        assert_eq!(budget.take(About::Protection, start), Some(2), "and says how many were left out");
        for _ in SIGN_IN_BUDGET + 1..ALERT_BUDGET {
            assert_eq!(budget.take(About::Protection, start), Some(0));
        }
        assert_eq!(budget.take(About::Protection, start), None);
        assert_eq!(budget.take(About::SignIn, start + ALERT_BUDGET_WINDOW), Some(1));
    }
}
