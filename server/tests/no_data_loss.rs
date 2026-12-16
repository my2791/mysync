//! Many devices, random edits, random network failures, against the real
//! store. Whatever happens, every line anyone ever typed must still be there
//! at the end, and all devices must end up with the same notes.

use mysync_core::protocol::{Change, RegisterRequest, SyncRequest};
use mysync_core::replica::PushLimit;
use mysync_core::Replica;
use mysync_server::store::{Page, Registration, Store};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const KEY: [u8; 32] = [3; 32];

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn account(store: &Store) -> i64 {
    let kdf = mysync_core::crypto::KdfParams::with_salt(b"0123456789abcdef");
    let auth_key = mysync_core::crypto::encode(&[1; 32]);
    let request =
        RegisterRequest { username: "u".into(), kdf, auth_key: auth_key.clone(), wrapped_master_key: "w".into() };
    store.register(&request).unwrap();
    let login = store
        .login(&mysync_core::protocol::LoginRequest {
            username: "u".into(),
            auth_key,
            totp: None,
            device: String::new(),
        })
        .unwrap();
    store.authenticate(&login.token).unwrap()
}

fn text(s: &str) -> Map<String, Value> {
    json!({ "text": s }).as_object().unwrap().clone()
}

fn snapshot(replica: &Replica) -> BTreeMap<String, String> {
    replica.list().into_iter().map(|i| (i.id, i.content.fields["text"].as_str().unwrap().to_string())).collect()
}

/// One sync, as the apps do it: again at once while there is more to send
/// or to fetch. With `lose_response` the server applies the first request
/// but the device never hears back.
fn sync(replica: &mut Replica, store: &Store, user: i64, lose_response: bool) {
    loop {
        let request = replica.begin_sync().unwrap();
        let response = store.sync(user, &request).unwrap();
        if lose_response {
            return replica.abort_sync();
        }
        if !replica.finish_sync(&response).unwrap().more {
            return;
        }
    }
}

/// With `paged`, a request and an answer carry two items at most, so that
/// nearly every sync takes several.
fn device(paged: bool) -> Replica {
    let mut replica = Replica::new(KEY);
    if paged {
        replica.set_push_limit(PushLimit { changes: 2, bytes: usize::MAX });
    }
    replica
}

fn run(seed: u64, with_deletes: bool, paged: bool) {
    let page = if paged { Page { items: 2, bytes: usize::MAX } } else { Page::default() };
    let store = Store::in_memory(Registration::First).unwrap().with_page(page);
    let user = account(&store);
    let mut random = Random(seed);
    let mut devices: Vec<Replica> = (0..3).map(|_| device(paged)).collect();
    let mut typed: Vec<String> = Vec::new();
    let mut clock = 0;

    for step in 0..400 {
        clock += 1;
        let d = random.below(devices.len());
        let device = &mut devices[d];
        let notes = device.list();
        match random.below(10) {
            0 => {
                let line = format!("line-{seed}-{step}");
                device.create("note", text(&format!("{line}\n")), clock).unwrap();
                typed.push(line);
            }
            1..=5 if !notes.is_empty() => {
                // Add a line somewhere in an existing note.
                let note = &notes[random.below(notes.len())];
                let mut lines: Vec<String> =
                    note.content.fields["text"].as_str().unwrap().lines().map(String::from).collect();
                let line = format!("line-{seed}-{step}");
                lines.insert(random.below(lines.len() + 1), line.clone());
                device.update(&note.id, text(&(lines.join("\n") + "\n")), clock).unwrap();
                typed.push(line);
            }
            6 if with_deletes && !notes.is_empty() => {
                device.delete(&notes[random.below(notes.len())].id, clock).unwrap();
            }
            _ => sync(device, &store, user, random.chance(20)),
        }
    }

    // The network comes back; everyone syncs until nothing moves.
    for _ in 0..20 {
        for device in &mut devices {
            sync(device, &store, user, false);
        }
        let settled = devices.iter().all(|d| d.unsent() == 0);
        if settled && devices.iter().all(|d| snapshot(d) == snapshot(&devices[0])) {
            break;
        }
    }
    let first = snapshot(&devices[0]);
    for device in &devices {
        assert_eq!(device.unsent(), 0, "seed {seed}: everything was sent");
        assert_eq!(snapshot(device), first, "seed {seed}: devices agree");
    }
    // A device signing in fresh sees the same.
    let mut fresh = device(paged);
    sync(&mut fresh, &store, user, false);
    assert_eq!(snapshot(&fresh), first, "seed {seed}: a new device agrees");

    if !with_deletes {
        let everything: String = first.values().cloned().collect();
        for line in &typed {
            assert!(everything.contains(&format!("{line}\n")), "seed {seed}: lost {line}");
        }
    }
}

#[test]
fn no_typed_line_is_ever_lost() {
    for seed in 1..=60 {
        run(seed, false, false);
    }
}

#[test]
fn devices_agree_even_with_deletions() {
    for seed in 100..=160 {
        run(seed, true, false);
    }
}

#[test]
fn every_accepted_version_stays_in_the_history() {
    let store = Store::in_memory(Registration::First).unwrap().with_page(Page { items: 2, bytes: usize::MAX });
    let user = account(&store);
    let mut device = Replica::new(KEY);
    let id = device.create("note", text("v1"), 1).unwrap();
    sync(&mut device, &store, user, false);
    device.update(&id, text("v2"), 2).unwrap();
    sync(&mut device, &store, user, false);
    device.delete(&id, 3).unwrap();
    sync(&mut device, &store, user, false);

    let first = store.revisions(user, &id, None).unwrap();
    assert_eq!((first.revisions.len(), first.before, first.more), (2, first.revisions[1].rev, true));
    let second = store.revisions(user, &id, Some(first.before)).unwrap();
    assert_eq!((second.revisions.len(), second.more), (1, false));
    let history: Vec<_> = first.revisions.into_iter().chain(second.revisions).collect();
    assert_eq!(history.len(), 3);
    assert!(history[0].deleted);
    let texts: Vec<String> = history[1..]
        .iter()
        .map(|r| device.decrypt(&id, &r.blob).unwrap().fields["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(texts, ["v2", "v1"]);
}

#[test]
fn conflicts_share_the_response_item_and_byte_budgets() {
    let stale_conflicts = |page| {
        let store = Store::in_memory(Registration::First).unwrap().with_page(page);
        let user = account(&store);
        let change = |id: &str, byte: u8| Change {
            id: id.into(),
            base_rev: 0,
            deleted: false,
            blob: mysync_core::crypto::encode(&[byte; 9]),
        };
        let seeded = store
            .sync(user, &SyncRequest { since: 0, changes: vec![change("a", 1), change("b", 1), change("c", 1)] })
            .unwrap();
        assert_eq!(seeded.accepted.len(), 3);
        let stale = SyncRequest { since: seeded.cursor, changes: vec![change("a", 2), change("b", 2), change("c", 2)] };
        store.sync(user, &stale).unwrap()
    };

    let item_limited = stale_conflicts(Page { items: 2, bytes: usize::MAX });
    assert_eq!(item_limited.conflicts.len(), 2);
    assert!(item_limited.more);

    let byte_limited = stale_conflicts(Page { items: 10, bytes: 20 });
    assert_eq!(byte_limited.conflicts.len(), 1);
    assert!(byte_limited.more);
    assert_eq!(byte_limited.conflicts[0].blob.len(), 12);
}

/// A device that was away comes back with edits to notes that all changed
/// meanwhile. The server answers a few at a time; what it did not get to is
/// neither accepted nor refused, and must go out again, not be forgotten.
#[test]
fn a_request_sent_again_as_it_was_is_taken_once() {
    let store = Store::in_memory(Registration::First).unwrap();
    let user = account(&store);
    let mut phone = Replica::new(KEY);
    let id = phone.create("note", text("hello\n"), 1).unwrap();
    sync(&mut phone, &store, user, false);
    phone.update(&id, text("hello world\n"), 2).unwrap();
    sync(&mut phone, &store, user, true);

    // Nothing was typed since, so the same request goes out again. The
    // server knows it, and neither side takes the other for having gone back.
    let request = phone.begin_sync().unwrap();
    let response = store.sync(user, &request).unwrap();
    assert_eq!((response.accepted.len(), response.conflicts.len()), (1, 0));
    let outcome = phone.finish_sync(&response).unwrap();
    assert!(!outcome.server_rolled_back && outcome.conflicts.is_empty() && !outcome.more);
    assert_eq!(phone.unsent(), 0);
    assert_eq!(store.revisions(user, &id, None).unwrap().revisions.len(), 2);
}

#[test]
fn edits_the_server_did_not_get_to_are_sent_again() {
    let store = Store::in_memory(Registration::First).unwrap().with_page(Page { items: 2, bytes: usize::MAX });
    let user = account(&store);
    let (mut home, mut away) = (Replica::new(KEY), Replica::new(KEY));
    let ids: Vec<String> = (0..7).map(|n| home.create("note", text(&format!("note {n}\n")), 1).unwrap()).collect();
    sync(&mut home, &store, user, false);
    sync(&mut away, &store, user, false);
    for (n, id) in ids.iter().enumerate() {
        home.update(id, text(&format!("note {n}\nfrom home {n}\n")), 2).unwrap();
        away.update(id, text(&format!("from away {n}\nnote {n}\n")), 3).unwrap();
    }
    sync(&mut home, &store, user, false);

    // One answer names two of the seven and says there is more.
    let request = away.begin_sync().unwrap();
    assert_eq!(request.changes.len(), 7);
    let response = store.sync(user, &request).unwrap();
    assert!(response.accepted.is_empty() && response.more);
    assert_eq!(response.items.len() + response.conflicts.len(), 2);
    assert!(away.finish_sync(&response).unwrap().more);
    assert!(away.unsent() >= 5);

    sync(&mut away, &store, user, false);
    sync(&mut home, &store, user, false);
    assert_eq!((away.unsent(), home.unsent()), (0, 0));
    assert_eq!(snapshot(&home), snapshot(&away));
    let all: String = snapshot(&home).into_values().collect();
    for n in 0..7 {
        assert!(all.contains(&format!("from home {n}")) && all.contains(&format!("from away {n}")), "{all}");
    }
}

#[test]
fn nothing_is_lost_when_every_sync_comes_in_pages() {
    for seed in 200..=240 {
        run(seed, false, true);
        run(seed, true, true);
    }
}
