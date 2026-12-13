//! Staged application imports. Only the preview leaves the Rust core.
use crate::{crypto, import::Summary, passkeys, Content, Error, Replica, Result};
use std::collections::{BTreeMap, HashSet};
use zeroize::Zeroizing;

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub struct AppFile(pub(crate) BTreeMap<String, Content>);

// Version 1 fixes the KDF parameters. The salt and the application-specific
// magic are authenticated together with the entire payload.
fn format(app: &str) -> Result<(&'static [u8], &'static str)> {
    match app {
        "vault" => Ok((b"mysync-vault-v1\0", "login")),
        "repos" => Ok((b"mysync-repos-v1\0", "repo-account")),
        _ => Err(Error::Import("Unknown application.".into())),
    }
}

fn keys(password: &str, salt: &[u8]) -> Result<crypto::PasswordKeys> {
    let mut kdf = crypto::KdfParams::with_salt(salt);
    kdf.memory_kib = 65536;
    kdf.iterations = 3;
    kdf.parallelism = 1;
    crypto::derive_password_keys(password, &kdf)
}

impl Replica {
    pub fn export_protected(&self, app: &str, password: &str, repeat: &str) -> Result<Vec<u8>> {
        if let Some(reason) = crate::client::new_password_problem(password, repeat) {
            return Err(Error::Refused(reason));
        }
        let (magic, kind) = format(app)?;
        let items: Vec<_> = self
            .list()
            .into_iter()
            .filter(|item| item.content.kind == kind && !item.content.fields.contains_key(crate::merge::TRASHED))
            .map(|item| (item.id, item.content))
            .collect();
        let plain =
            Zeroizing::new(serde_json::to_vec(&items).map_err(|_| Error::Invalid("Cannot encode export.".into()))?);
        let salt = crypto::random_bytes::<16>()?;
        let keys = keys(password, &salt)?;
        let mut file = magic.to_vec();
        file.extend(salt);
        let sealed = crypto::seal(&keys.wrap_key, &file, &plain)?;
        file.extend(sealed);
        Ok(file)
    }
}

pub fn read_app_file(app: &str, file: &[u8], password: &str, now: i64) -> Result<AppFile> {
    if app == "tasks" {
        return crate::tasks::read_tasks(file, now);
    }
    let (magic, kind) = format(app)?;
    let invalid = || Error::Import(format!("Invalid or unsupported mysync {app} file."));
    let salt = file.strip_prefix(magic).and_then(|bytes| bytes.get(..16)).ok_or_else(invalid)?;
    let (header, body) = file.split_at(magic.len() + 16);
    let keys = keys(password, salt)?;
    let plain = Zeroizing::new(crypto::open(&keys.wrap_key, header, body)?);
    let records: Vec<(String, Content)> = serde_json::from_slice(&plain).map_err(|_| invalid())?;
    let mut items = BTreeMap::new();
    for (id, item) in records {
        if !valid_id(&id)
            || item.kind != kind
            || items.contains_key(&id)
            || item.fields.contains_key(crate::merge::TRASHED)
            || item.version == u64::MAX
        {
            return Err(invalid());
        }
        if kind == "login" && passkeys::is_one(&item.fields) {
            passkeys::check_import(&item.fields)?;
        }
        if kind == "repo-account" {
            let field = |name: &str| {
                item.fields.get(name).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).ok_or_else(invalid)
            };
            let provider = field("provider")?;
            if !matches!(provider, "github" | "gitlab")
                || crate::repos::host(field("host")?, provider)? != field("host")?
            {
                return Err(invalid());
            }
            field("name")?;
            field("token")?;
        }
        items.insert(id, item);
    }
    Ok(AppFile(items))
}

fn credential(item: &Content) -> Option<String> {
    if item.kind != "login" || !passkeys::is_one(&item.fields) {
        return None;
    }
    item.fields.get(passkeys::CREDENTIAL_ID)?.as_str().map(String::from)
}

impl AppFile {
    fn plan(&self, replica: &Replica) -> (BTreeMap<String, Content>, usize) {
        let mut additions = BTreeMap::new();
        let mut differences = 0;
        let mut credentials: HashSet<_> = if self.0.values().any(|i| i.kind == "login") {
            replica.list().iter().filter_map(|i| credential(&i.content)).collect()
        } else {
            HashSet::new()
        };
        for (id, item) in &self.0 {
            if !replica.contains_id(id) {
                if credential(item).is_some_and(|key| !credentials.insert(key)) {
                    differences += 1;
                    continue;
                }
                additions.insert(id.clone(), item.clone());
            } else if !replica.get(id).is_some_and(|known| {
                let mut fields = known.content.fields;
                if item.kind == "task" && fields.get("after").is_some_and(|a| a == &serde_json::json!([])) {
                    fields.remove("after");
                }
                known.content.kind == item.kind && fields == item.fields
            }) {
                differences += 1;
            }
        }
        (additions, differences)
    }

    pub fn summary(&self, replica: &Replica) -> Result<Summary> {
        let (plan, differences) = self.plan(replica);
        let fresh = plan.len();
        let mut facts = vec![format!("Identical items skipped — {}.", self.0.len() - fresh - differences)];
        if differences > 0 {
            facts.push(format!("Different items sharing an ID or passkey will be skipped — {differences}. Existing versions stay unchanged."));
        }
        Ok(Summary {
            headline: format!("Items in this file — {}.", self.0.len()),
            facts,
            fresh,
            action: if fresh == 0 { "Nothing new to import".into() } else { format!("Import {fresh}") },
        })
    }

    pub fn apply(&self, replica: &mut Replica) -> Result<usize> {
        let (plan, _) = self.plan(replica);
        let count = plan.len();
        for (id, item) in plan {
            replica.insert_new(id, item);
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{repos, vault};

    const PASSWORD: &str = "a separate local file secret";

    #[test]
    fn encrypted_files_are_separate_and_restore_credentials() {
        let mut source = Replica::new(crypto::generate_key().unwrap());
        let key = source.create_passkey("example.org", "Ada", b"user", true, 1).unwrap();
        let login = source
            .save_login(
                None,
                &vault::Typed { name: "Test".into(), password: "example-password".into(), ..Default::default() },
                2,
            )
            .unwrap();
        let gone = source.save_login(None, &vault::Typed { name: "Excluded".into(), ..Default::default() }, 3).unwrap();
        source.trash_login(&gone, 4).unwrap();
        let account = source
            .save_repo_account(
                None,
                &repos::Typed {
                    provider: "github".into(),
                    name: "Repos".into(),
                    host: String::new(),
                    token: "example-token".into(),
                },
                5,
            )
            .unwrap();
        let mut dest = Replica::new(crypto::generate_key().unwrap());
        assert!(source.export_protected("vault", PASSWORD, "wrong").is_err());
        let mut vault = source.export_protected("vault", PASSWORD, PASSWORD).unwrap();
        assert!(!String::from_utf8_lossy(&vault).contains("example-password"));
        assert!(read_app_file("repos", &vault, PASSWORD, 1).is_err());
        assert!(read_app_file("vault", &vault, "incorrect", 1).is_err());
        let file = read_app_file("vault", &vault, PASSWORD, 1).unwrap();
        assert_eq!(file.apply(&mut dest).unwrap(), 2);
        assert_eq!(file.apply(&mut dest).unwrap(), 0);
        assert!(dest.get(&gone).is_none() && dest.get(&account).is_none());
        assert_eq!(dest.get(&key.id), source.get(&key.id));
        dest.passkey_assertion(&key.id, &[1; 32], true).unwrap();
        let mut other = Replica::new(crypto::generate_key().unwrap());
        other.create("login", source.get(&key.id).unwrap().content.fields, 33).unwrap();
        assert_eq!(file.apply(&mut other).unwrap(), 1);
        assert_eq!(other.passkeys().len(), 1);
        dest.save_login(
            Some(&login),
            &vault::Typed { name: "Test".into(), password: "changed".into(), ..Default::default() },
            8,
        )
        .unwrap();
        assert_eq!(file.apply(&mut dest).unwrap(), 0);
        assert_eq!(dest.login(&login).unwrap().password, "changed");
        *vault.last_mut().unwrap() ^= 1;
        assert!(read_app_file("vault", &vault, PASSWORD, 1).is_err());
        let repos = source.export_protected("repos", PASSWORD, PASSWORD).unwrap();
        assert!(!String::from_utf8_lossy(&repos).contains("example-token"));
        let file = read_app_file("repos", &repos, PASSWORD, 1).unwrap();
        assert_eq!(file.apply(&mut dest).unwrap(), 1);
        assert_eq!(dest.get(&account), source.get(&account));
    }
}
