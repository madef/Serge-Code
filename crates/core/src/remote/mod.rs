//! Remote access: another machine reaches this service through a channel
//! encrypted from end to end by Serge Code itself. Whatever carries the
//! bytes in between (a tunnel, a reverse proxy) sees only ciphertext.
//!
//! The protocol is documented for other implementers in `docs/remote-protocol.md`.

pub mod channel;
pub mod client;
pub mod host;

use crate::config::Paths;
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Mixed into every handshake: two ends that disagree on it cannot talk.
pub const PROLOGUE: &[u8] = b"serge-code/remote/1";
/// First contact, authenticated by the pairing token.
pub const PAIR_PATTERN: &str = "Noise_XXpsk3_25519_ChaChaPoly_SHA256";
/// Every later contact, authenticated by the keys exchanged at pairing.
pub const CONNECT_PATTERN: &str = "Noise_IK_25519_ChaChaPoly_SHA256";

pub const FRAME_PAIR: u8 = 0x01;
pub const FRAME_CONNECT: u8 = 0x02;
pub const FRAME_DATA: u8 = 0x10;
pub const FRAME_ERROR: u8 = 0x7f;

/// Bytes of a pairing token: 160 bits, far beyond guessing.
pub const TOKEN_BYTES: usize = 20;

fn random(bytes: &mut [u8]) -> Result<()> {
    std::fs::File::open("/dev/urandom")?.read_exact(bytes).context("no random source")
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(text.trim()).context("invalid key")
}

/// The files of remote access hold keys: their folder is closed to others,
/// and each is created private and replaced whole.
fn write_private(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).with_context(|| format!("cannot close {} to other users", parent.display()))?;
    }
    crate::config::write_whole(path, text.as_bytes(), true)
}

/// A stored list: no file means an empty list, but a file that cannot be
/// read or understood is an error, never an empty list that would then be
/// written over the real one.
fn read_list<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("{} cannot be understood", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// The long-term key pair of this installation, used on both sides: as a
/// host that accepts devices, and as a device that connects to hosts.
#[derive(Clone)]
pub struct Identity {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct IdentityFile {
    private_key: String,
    public_key: String,
}

impl Identity {
    pub fn load_or_create(paths: &Paths) -> Result<Self> {
        let file = paths.remote_dir().join("identity.toml");
        match std::fs::read_to_string(&file) {
            Ok(text) => {
                let stored: IdentityFile = toml::from_str(&text).context("unreadable identity file")?;
                return Ok(Self { private: unb64(&stored.private_key)?, public: unb64(&stored.public_key)? });
            }
            // Only a missing file means a new installation: any other failure
            // must not replace the key every paired device relies on.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
        }
        let pair = snow::Builder::new(CONNECT_PATTERN.parse()?).generate_keypair()?;
        let stored = IdentityFile { private_key: b64(&pair.private), public_key: b64(&pair.public) };
        write_private(&file, &toml::to_string(&stored)?)?;
        Ok(Self { private: pair.private, public: pair.public })
    }
}

/// A short name for a public key, to show and compare: the first 8 bytes of
/// its SHA-256, in hexadecimal.
pub fn fingerprint(public: &[u8]) -> String {
    let digest = Sha256::digest(public);
    let hex: Vec<String> = digest[..8].chunks(2).map(|pair| format!("{:02x}{:02x}", pair[0], pair[1])).collect();
    hex.join("-")
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn new_token() -> Result<[u8; TOKEN_BYTES]> {
    let mut token = [0u8; TOKEN_BYTES];
    random(&mut token)?;
    Ok(token)
}

/// A token as shown to the user: base32, in groups of four.
pub fn format_token(token: &[u8]) -> String {
    let mut bits = 0u32;
    let mut count = 0;
    let mut text = String::new();
    for byte in token {
        bits = (bits << 8) | *byte as u32;
        count += 8;
        while count >= 5 {
            count -= 5;
            text.push(BASE32[((bits >> count) & 31) as usize] as char);
        }
    }
    if count > 0 {
        text.push(BASE32[((bits << (5 - count)) & 31) as usize] as char);
    }
    text.as_bytes().chunks(4).map(|group| String::from_utf8_lossy(group).to_string()).collect::<Vec<_>>().join("-")
}

/// Reads a token as typed: case, dashes and spaces do not matter.
pub fn parse_token(text: &str) -> Result<Vec<u8>> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut token = Vec::new();
    for character in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let value = BASE32.iter().position(|b| *b as char == character.to_ascii_uppercase()).context("the token has a character that cannot be in a token")?;
        bits = (bits << 5) | value as u32;
        count += 5;
        if count >= 8 {
            count -= 8;
            token.push((bits >> count) as u8);
        }
    }
    if token.len() != TOKEN_BYTES {
        bail!("the token is incomplete");
    }
    Ok(token)
}

/// The pre-shared key of the pairing handshake, derived from the token.
pub fn token_psk(token: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"serge-code/pair/1");
    hasher.update(token);
    hasher.finalize().into()
}

/// A device this host accepts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub public_key: String,
    pub paired_at: u64,
    #[serde(default)]
    pub last_seen: u64,
}

impl Device {
    pub fn fingerprint(&self) -> String {
        unb64(&self.public_key).map(|key| fingerprint(&key)).unwrap_or_default()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct DevicesFile {
    #[serde(default)]
    devices: Vec<Device>,
}

pub fn load_devices(paths: &Paths) -> Result<Vec<Device>> {
    Ok(read_list::<DevicesFile>(&paths.remote_dir().join("devices.toml"))?.devices)
}

pub fn save_devices(paths: &Paths, devices: &[Device]) -> Result<()> {
    write_private(&paths.remote_dir().join("devices.toml"), &toml::to_string(&DevicesFile { devices: devices.to_vec() })?)
}

/// A host this installation has been paired with.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnownHost {
    pub url: String,
    pub public_key: String,
}

#[derive(Default, Serialize, Deserialize)]
struct HostsFile {
    #[serde(default)]
    hosts: Vec<KnownHost>,
}

pub fn load_hosts(paths: &Paths) -> Result<Vec<KnownHost>> {
    Ok(read_list::<HostsFile>(&paths.remote_dir().join("hosts.toml"))?.hosts)
}

pub fn save_hosts(paths: &Paths, hosts: &[KnownHost]) -> Result<()> {
    write_private(&paths.remote_dir().join("hosts.toml"), &toml::to_string(&HostsFile { hosts: hosts.to_vec() })?)
}

/// The Git repositories under the authorized folders, a few levels deep.
pub fn projects(roots: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        if found.len() >= 500 {
            return;
        }
        if dir.join(".git").exists() {
            found.push(dir.to_path_buf());
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut folders: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && !p.is_symlink())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).map(|n| !n.starts_with('.') && n != "node_modules" && n != "target" && n != "vendor").unwrap_or(false))
            .collect();
        folders.sort();
        for folder in folders {
            walk(&folder, depth - 1, found);
        }
    }
    let mut found = Vec::new();
    for root in roots {
        walk(root, 3, &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_survives_being_typed_by_hand() {
        let token = new_token().unwrap();
        let shown = format_token(&token);
        assert_eq!(shown.len(), 32 + 7, "eight groups of four: {shown}");
        assert_eq!(parse_token(&shown).unwrap(), token);
        assert_eq!(parse_token(&shown.to_lowercase().replace('-', " ")).unwrap(), token);
        assert!(parse_token("ABCD-EFGH").is_err());
        assert!(parse_token(&shown.replace(&shown[..1], "1")).is_err());
        assert_ne!(token_psk(&token), token_psk(&new_token().unwrap()));
    }

    #[test]
    fn the_identity_is_created_once_and_kept_private() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let first = Identity::load_or_create(&paths).unwrap();
        let again = Identity::load_or_create(&paths).unwrap();
        assert_eq!(first.public, again.public);
        assert_eq!(first.public.len(), 32);
        let mode = std::fs::metadata(paths.remote_dir().join("identity.toml")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(fingerprint(&first.public).len(), 19);
    }

    #[test]
    fn projects_are_the_git_repositories_under_the_roots() {
        let dir = tempfile::tempdir().unwrap();
        for path in ["a/.git", "group/b/.git", "group/b/sub/.git", "plain/src", "node_modules/x/.git"] {
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        let found = projects(&[dir.path().to_path_buf()]);
        assert_eq!(found, [dir.path().join("a"), dir.path().join("group/b")]);
    }
}
