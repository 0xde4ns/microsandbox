//! Private network catalog and process-held endpoint leases.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};

use microsandbox_utils::{private_file, process_lock};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkDefinition {
    pub name: String,
    /// Canonical RFC1918 /24 subnet, expressed as its network address.
    pub subnet: Ipv4Addr,
}

impl NetworkDefinition {
    pub fn gateway(&self) -> Ipv4Addr {
        self.address(1)
    }
    pub(super) fn address(&self, host: u8) -> Ipv4Addr {
        let [a, b, c, _] = self.subnet.octets();
        Ipv4Addr::new(a, b, c, host)
    }
    fn validate(&self) -> io::Result<()> {
        validate_name(&self.name)?;
        if !self.subnet.is_private() || self.subnet.octets()[3] != 0 {
            return Err(invalid("network must be a canonical RFC1918 /24 subnet"));
        }
        Ok(())
    }
}

/// Public endpoint metadata, deliberately excluding transport credentials.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkMember {
    pub name: String,
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Peer {
    pub member: NetworkMember,
    pub socket: SocketAddrV4,
    pub token: [u8; 32],
}

pub(super) struct Lease {
    pub peer: Peer,
    _lock: File,
}

/// Network metadata is separate from the legacy sandbox database.
pub struct NetworkStore {
    root: PathBuf,
}

impl NetworkStore {
    pub fn for_sandboxes(sandboxes_dir: &Path) -> io::Result<Self> {
        let parent = sandboxes_dir
            .parent()
            .ok_or_else(|| invalid("invalid sandboxes directory"))?;
        let mut name = sandboxes_dir
            .file_name()
            .ok_or_else(|| invalid("invalid sandboxes directory"))?
            .to_os_string();
        name.push(".networks-v1");
        let root = parent.join(name);
        private_file::create_private_dir_all(&root)?;
        private_file::harden_existing_directory(&root)?;
        Ok(Self { root })
    }
    fn locked(&self) -> io::Result<File> {
        let lock = process_lock::open_lock_file(&self.root.join("catalog.lock"))?;
        process_lock::lock_exclusive(&lock)?;
        Ok(lock)
    }
    fn dir(&self, name: &str) -> io::Result<PathBuf> {
        validate_name(name)?;
        Ok(self.root.join(format!("net-{name}")))
    }
    fn read_definition(&self, name: &str) -> io::Result<NetworkDefinition> {
        let def: NetworkDefinition = read_json(&self.dir(name)?.join("network.json"))?;
        def.validate()?;
        if def.name != name {
            return Err(invalid("network identity mismatch"));
        }
        Ok(def)
    }
    pub fn create(&self, name: &str, subnet: Option<Ipv4Addr>) -> io::Result<NetworkDefinition> {
        let _guard = self.locked()?;
        let dir = self.dir(name)?;
        if dir.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "network already exists",
            ));
        }
        let existing = self.list_unlocked()?;
        let subnet = subnet
            .or_else(|| {
                (1..=254)
                    .map(|n| Ipv4Addr::new(10, 100, n, 0))
                    .find(|ip| !existing.iter().any(|d| d.subnet == *ip))
            })
            .ok_or_else(|| invalid("no automatic network subnets remain"))?;
        let def = NetworkDefinition {
            name: name.into(),
            subnet,
        };
        def.validate()?;
        if existing.iter().any(|d| d.subnet == subnet) {
            return Err(invalid("subnet is already allocated"));
        }
        private_file::create_private_directory(&dir)?;
        if let Err(e) = write_json(&dir.join("network.json"), &def) {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        Ok(def)
    }
    fn list_unlocked(&self) -> io::Result<Vec<NetworkDefinition>> {
        let mut result = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(name) = name.to_str().and_then(|n| n.strip_prefix("net-")) {
                result.push(self.read_definition(name)?);
            }
        }
        result.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
    pub fn list(&self) -> io::Result<Vec<NetworkDefinition>> {
        let _guard = self.locked()?;
        self.list_unlocked()
    }
    pub fn inspect(&self, name: &str) -> io::Result<(NetworkDefinition, Vec<NetworkMember>)> {
        let _guard = self.locked()?;
        let def = self.read_definition(name)?;
        let members = self
            .peers_unlocked(&def)?
            .into_iter()
            .map(|p| p.member)
            .collect();
        Ok((def, members))
    }
    pub fn remove(&self, name: &str) -> io::Result<()> {
        let _guard = self.locked()?;
        let def = self.read_definition(name)?;
        if !self.peers_unlocked(&def)?.is_empty() {
            return Err(invalid("network has active members"));
        }
        fs::remove_dir_all(self.dir(name)?)
    }
    fn peer_paths(&self, name: &str, host: u8) -> io::Result<(PathBuf, PathBuf)> {
        let dir = self.dir(name)?;
        Ok((
            dir.join(format!("peer-{host}.lock")),
            dir.join(format!("peer-{host}.json")),
        ))
    }
    fn peers_unlocked(&self, def: &NetworkDefinition) -> io::Result<Vec<Peer>> {
        let mut result = Vec::new();
        for entry in fs::read_dir(self.dir(&def.name)?)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(host) = name
                .to_str()
                .and_then(|n| n.strip_prefix("peer-"))
                .and_then(|n| n.strip_suffix(".lock"))
                .and_then(|n| n.parse::<u8>().ok())
            else {
                continue;
            };
            if !(2..=254).contains(&host) {
                continue;
            }
            let (lock_path, peer_path) = self.peer_paths(&def.name, host)?;
            let lock = process_lock::open_existing_lock_file(&lock_path)?;
            if process_lock::try_lock_exclusive(&lock)? {
                continue;
            }
            let peer: Peer = read_json(&peer_path)?;
            if peer.member.ip != def.address(host)
                || !peer.socket.ip().is_loopback()
                || peer.socket.port() == 0
            {
                return Err(invalid("invalid network endpoint record"));
            }
            result.push(peer);
        }
        Ok(result)
    }
    pub(super) fn peers(&self, def: &NetworkDefinition) -> io::Result<Vec<Peer>> {
        let _guard = self.locked()?;
        if self.read_definition(&def.name)? != *def {
            return Err(invalid("network was replaced"));
        }
        self.peers_unlocked(def)
    }
    pub(super) fn register(
        &self,
        name: &str,
        sandbox: &str,
        requested: Option<Ipv4Addr>,
        mac: [u8; 6],
        socket: SocketAddrV4,
        token: [u8; 32],
    ) -> io::Result<(NetworkDefinition, Lease)> {
        let _guard = self.locked()?;
        let def = self.read_definition(name)?;
        let current = self.peers_unlocked(&def)?;
        if current
            .iter()
            .any(|p| p.member.name.eq_ignore_ascii_case(sandbox) || p.member.mac == mac)
        {
            return Err(invalid("sandbox name or MAC already in use"));
        }
        let choices: Vec<u8> = if let Some(ip) = requested {
            let host = ip.octets()[3];
            if !(2..=254).contains(&host) || def.address(host) != ip {
                return Err(invalid(
                    "static IP must be in the network's usable /24 range",
                ));
            }
            vec![host]
        } else {
            (2..=254).collect()
        };
        for host in choices {
            let (lock_path, peer_path) = self.peer_paths(name, host)?;
            let lock = process_lock::open_lock_file(&lock_path)?;
            if !process_lock::try_lock_exclusive(&lock)? {
                continue;
            }
            let peer = Peer {
                member: NetworkMember {
                    name: sandbox.into(),
                    ip: def.address(host),
                    mac,
                },
                socket,
                token,
            };
            if peer_path.exists() {
                fs::remove_file(&peer_path)?;
            }
            write_json(&peer_path, &peer)?;
            return Ok((def, Lease { peer, _lock: lock }));
        }
        Err(invalid(
            "requested IP is occupied or network has no free addresses",
        ))
    }
}

fn validate_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 63
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return Err(invalid(
            "network name must be 1–63 lowercase letters, digits or hyphens",
        ));
    }
    Ok(())
}
fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 8192 {
        return Err(invalid("invalid private network record"));
    }
    let mut data = Vec::new();
    File::open(path)?.take(8193).read_to_end(&mut data)?;
    if data.len() > 8192 {
        return Err(invalid("network record too large"));
    }
    serde_json::from_slice(&data).map_err(io::Error::other)
}
fn write_json(path: &Path, data: &impl Serialize) -> io::Result<()> {
    let mut file = private_file::create_new(path)?;
    file.write_all(&serde_json::to_vec(data).map_err(io::Error::other)?)?;
    file.sync_all()
}
