//! SSH keys, as the vault keeps them: making a new pair, reading the public
//! half out of a private key, and saying how to reach a server.
//!
//! The vault keeps keys; it does not serve them to an SSH program the way an
//! agent does. What it can do for "connect" is name the server, as an
//! `ssh://` address an SSH app opens and as a command for a terminal, and
//! hand the key to the SSH client an app has built in (`signing_key`).

use crate::{crypto, Error, Result};
use ssh_key::private::{EcdsaKeypair, Ed25519Keypair, KeypairData};
use ssh_key::{LineEnding, PrivateKey};

/// A pair of keys, each as OpenSSH writes it to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPair {
    /// The whole `-----BEGIN OPENSSH PRIVATE KEY-----` block, not protected by a passphrase.
    pub private_key: String,
    /// The one line a server's `authorized_keys` takes.
    pub public_key: String,
}

/// A new Ed25519 pair. The comment is what the public key says it is for.
pub fn generate_key(comment: &str) -> Result<KeyPair> {
    let seed = zeroize::Zeroizing::new(crypto::random_bytes::<32>()?);
    let comment: String = comment.split_whitespace().collect::<Vec<_>>().join(" ");
    let failed = |error: ssh_key::Error| Error::Invalid(format!("the key could not be made: {error}"));
    let key = PrivateKey::new(KeypairData::from(Ed25519Keypair::from_seed(&seed)), comment).map_err(failed)?;
    Ok(KeyPair {
        private_key: key.to_openssh(LineEnding::LF).map_err(failed)?.to_string(),
        public_key: key.public_key().to_openssh().map_err(failed)?,
    })
}

/// The public key that goes with a private key in OpenSSH's own format, which
/// carries it in the clear even when a passphrase protects the rest. Nothing
/// for a key in another format (such as PuTTY's, or an older `RSA PRIVATE KEY`).
pub fn public_key_of(private_key: &str) -> Option<String> {
    PrivateKey::from_openssh(tidy_private_key(private_key)).ok()?.public_key().to_openssh().ok()
}

/// A private key as it is stored: with plain line ends and one at the very
/// end, without which `ssh` refuses the file it is pasted into.
pub fn tidy_private_key(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim();
    if text.is_empty() {
        String::new()
    } else {
        format!("{text}\n")
    }
}

/// The private half of a pair, bare: what a program that speaks SSH itself
/// signs in with.
pub struct SigningKey {
    /// `ed25519`, `p256` or `p384`.
    pub algorithm: &'static str,
    /// An Ed25519 key's 32-byte seed, or an ECDSA key's number.
    pub secret: zeroize::Zeroizing<Vec<u8>>,
}

/// Whether a passphrase protects this private key. Not for a key that is not
/// in OpenSSH's format: nothing here reads those.
pub fn needs_passphrase(private_key: &str) -> bool {
    PrivateKey::from_openssh(tidy_private_key(private_key)).is_ok_and(|key| key.is_encrypted())
}

/// The key to sign in with, out of a private key in OpenSSH's format; the
/// passphrase is for a key that is protected by one. Says in words why not:
/// another format, a wrong passphrase, or a kind of key (RSA, DSA) that the
/// apps' SSH client does not sign with.
pub fn signing_key(private_key: &str, passphrase: &str) -> Result<SigningKey> {
    let refused = |why: &str| Error::Refused(why.to_string());
    let text = tidy_private_key(private_key);
    if text.is_empty() {
        return Err(refused("This entry has no private key."));
    }
    let mut key = PrivateKey::from_openssh(&text).map_err(|_| {
        refused("The private key is not in OpenSSH's format (it begins with -----BEGIN OPENSSH PRIVATE KEY-----).")
    })?;
    if key.is_encrypted() {
        if passphrase.is_empty() {
            return Err(refused("The private key is protected by a passphrase."));
        }
        key = key.decrypt(passphrase).map_err(|_| refused("That is not the key's passphrase."))?;
    }
    let (algorithm, secret) = match key.key_data() {
        KeypairData::Ed25519(pair) => ("ed25519", pair.private.to_bytes().to_vec()),
        KeypairData::Ecdsa(EcdsaKeypair::NistP256 { private, .. }) => ("p256", private.as_slice().to_vec()),
        KeypairData::Ecdsa(EcdsaKeypair::NistP384 { private, .. }) => ("p384", private.as_slice().to_vec()),
        _ => {
            return Err(refused(
                "This kind of key cannot be used here: the built-in SSH client signs with Ed25519 and ECDSA (P-256, P-384) keys only.",
            ))
        }
    };
    Ok(SigningKey { algorithm, secret: zeroize::Zeroizing::new(secret) })
}

/// How to reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// `ssh://ann@example.org:2222`: what an SSH app opens.
    pub link: String,
    /// `ssh -p 2222 ann@example.org`: what a terminal takes.
    pub command: String,
}

/// Only what a host name, an address or a user name is made of: the command
/// is pasted into a terminal, where anything else could mean something.
fn plain(text: &str, also: &[char]) -> bool {
    !text.starts_with('-') && text.chars().all(|c| c.is_alphanumeric() || also.contains(&c))
}

/// How to reach `host`; nothing when there is no host, or when the host, the
/// port or the user name is not one. An empty port is the usual one, 22.
pub fn connection(host: &str, port: &str, user: &str) -> Option<Connection> {
    let (host, port, user) = (host.trim(), port.trim(), user.trim());
    // An IPv6 address may have been typed in its brackets.
    let host = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(host);
    if host.is_empty() || !plain(host, &['.', '-', '_', ':']) || !plain(user, &['.', '-', '_']) {
        return None;
    }
    let port: u16 = if port.is_empty() { 22 } else { port.parse().ok().filter(|port| *port != 0)? };
    let at = if user.is_empty() { String::new() } else { format!("{user}@") };
    let in_link = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let (link_port, flag) =
        if port == 22 { (String::new(), String::new()) } else { (format!(":{port}"), format!("-p {port} ")) };
    Some(Connection { link: format!("ssh://{at}{in_link}{link_port}"), command: format!("ssh {flag}{at}{host}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pair_reads_back() {
        let pair = generate_key("  ann's  laptop ").unwrap();
        assert!(pair.private_key.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----\n"));
        assert!(pair.private_key.ends_with("-----END OPENSSH PRIVATE KEY-----\n"));
        assert!(pair.public_key.starts_with("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5"));
        assert!(pair.public_key.ends_with(" ann's laptop"));
        assert_eq!(public_key_of(&pair.private_key).as_deref(), Some(pair.public_key.as_str()));
        // As a browser's text box hands it back.
        let pasted = pair.private_key.trim().replace('\n', "\r\n");
        assert_eq!(tidy_private_key(&pasted), pair.private_key);
        assert_eq!(public_key_of(&pasted), Some(pair.public_key));
        assert_ne!(generate_key("").unwrap().private_key, generate_key("").unwrap().private_key);
        assert!(!generate_key("").unwrap().public_key.ends_with(' '));
    }

    #[test]
    fn keys_of_other_kinds_are_read() {
        // Throwaway keys in OpenSSH's format. The first is protected by a
        // passphrase: its public half is not encrypted.
        let protected = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABBm
EmLgbE2xk9Q1M/PwI4uEAAAAEAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIKuP
GpFJGVP/NjNrL4jy/t6dpVmhWjecgsRLi6TQoP+LAAAAkEk9wHpqFhG+PGWUklWl
UDYldO/EuFcMrHCCKxcWG7YZvYfcsP2mCKWhn0FlcIJsbj4p9vhwMSIfGFQb/Pse
bQ2yCzxXuy5oUVgMv4fi4zi6w8cevPYJ2lT/+s4OgbrmHGrt25066eRSZa3GUCIa
nZnXbhrSHjVbiGmZkgu0GALlHb3XEh+lluUgo0tqSydJdw==
-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(
            public_key_of(protected).as_deref(),
            Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKuPGpFJGVP/NjNrL4jy/t6dpVmhWjecgsRLi6TQoP+L")
        );
        let ecdsa = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAaAAAABNl
Y2RzYS1zaGEyLW5pc3RwMjU2AAAACG5pc3RwMjU2AAAAQQRoqJ8lBJxwJS2XpuB2
wjuGu8oWCCwHWi7+4/TfRxbMFo/RFFlALrFLaFIXpm8JG13i0CJCwdd9772HEAcU
Y1m/AAAAoBTZRksU2UZLAAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAy
NTYAAABBBGionyUEnHAlLZem4HbCO4a7yhYILAdaLv7j9N9HFswWj9EUWUAusUto
UhembwkbXeLQIkLB133vvYcQBxRjWb8AAAAgezBwoA7OYK/75KQinTTn0zGtieg3
u6rHuEGLCDT27N0AAAAAAQIDBAUGBwg=
-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(
            public_key_of(ecdsa).as_deref(),
            Some("ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBGionyUEnHAlLZem4HbCO4a7yhYILAdaLv7j9N9HFswWj9EUWUAusUtoUhembwkbXeLQIkLB133vvYcQBxRjWb8=")
        );
        assert_eq!(public_key_of("-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----"), None);
        assert_eq!(public_key_of(""), None);
    }

    #[test]
    fn the_key_to_sign_in_with_is_read() {
        let why = |key: &str, passphrase: &str| signing_key(key, passphrase).err().map(|error| error.to_string());
        // A key the vault made: its seed, from which the same public key comes.
        let pair = generate_key("ann").unwrap();
        let key = signing_key(&pair.private_key.replace('\n', "\r\n"), "").unwrap();
        assert_eq!((key.algorithm, key.secret.len()), ("ed25519", 32));
        let again = PrivateKey::new(
            KeypairData::from(Ed25519Keypair::from_seed(key.secret.as_slice().try_into().unwrap())),
            "ann",
        );
        assert_eq!(again.unwrap().public_key().to_openssh().unwrap(), pair.public_key);
        assert!(!needs_passphrase(&pair.private_key));

        // The same key behind a passphrase.
        let protected = PrivateKey::from_openssh(&pair.private_key).unwrap();
        let kdf = ssh_key::Kdf::Bcrypt { salt: vec![7; 16], rounds: 16 };
        let protected = protected.encrypt_with(ssh_key::Cipher::Aes256Ctr, kdf, 1234, "open sesame").unwrap();
        let protected = protected.to_openssh(LineEnding::LF).unwrap().to_string();
        assert!(needs_passphrase(&protected));
        assert_eq!(why(&protected, "").unwrap(), "The private key is protected by a passphrase.");
        assert_eq!(why(&protected, "sesame").unwrap(), "That is not the key's passphrase.");
        assert_eq!(signing_key(&protected, "open sesame").unwrap().secret, key.secret);

        let ecdsa = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAaAAAABNl
Y2RzYS1zaGEyLW5pc3RwMjU2AAAACG5pc3RwMjU2AAAAQQRoqJ8lBJxwJS2XpuB2
wjuGu8oWCCwHWi7+4/TfRxbMFo/RFFlALrFLaFIXpm8JG13i0CJCwdd9772HEAcU
Y1m/AAAAoBTZRksU2UZLAAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAy
NTYAAABBBGionyUEnHAlLZem4HbCO4a7yhYILAdaLv7j9N9HFswWj9EUWUAusUto
UhembwkbXeLQIkLB133vvYcQBxRjWb8AAAAgezBwoA7OYK/75KQinTTn0zGtieg3
u6rHuEGLCDT27N0AAAAAAQIDBAUGBwg=
-----END OPENSSH PRIVATE KEY-----";
        let key = signing_key(ecdsa, "").unwrap();
        assert_eq!((key.algorithm, key.secret.len()), ("p256", 32));

        assert_eq!(why("", "").unwrap(), "This entry has no private key.");
        assert!(why("-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----", "")
            .unwrap()
            .contains("OpenSSH's format"));
        assert!(!needs_passphrase("-----BEGIN RSA PRIVATE KEY-----"));
    }

    #[test]
    fn a_server_is_reached_by_link_and_by_command() {
        let reach = |host, port, user| connection(host, port, user).map(|c| (c.link, c.command));
        let both = |link: &str, command: &str| Some((link.to_string(), command.to_string()));
        assert_eq!(reach(" example.org ", "", " ann "), both("ssh://ann@example.org", "ssh ann@example.org"));
        assert_eq!(reach("10.0.0.7", "2222", "root"), both("ssh://root@10.0.0.7:2222", "ssh -p 2222 root@10.0.0.7"));
        assert_eq!(reach("example.org", "22", ""), both("ssh://example.org", "ssh example.org"));
        assert_eq!(reach("[fe80::1]", "2022", "ann"), both("ssh://ann@[fe80::1]:2022", "ssh -p 2022 ann@fe80::1"));
        // Nothing that a terminal would take for more than a name.
        for (host, port, user) in [
            ("", "", "ann"),
            ("example.org; rm -rf ~", "", ""),
            ("-oProxyCommand=x", "", ""),
            ("example.org", "", "ann$(id)"),
            ("example.org", "", "-l"),
            ("example.org", "0", ""),
            ("example.org", "70000", ""),
            ("example.org", "22 -o x", ""),
        ] {
            assert_eq!(reach(host, port, user), None, "{host} {port} {user}");
        }
    }
}
