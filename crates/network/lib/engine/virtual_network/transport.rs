//! One authenticated, nonblocking frame port per independently launched VM.
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::frame::{self, Route};
use super::registry::{Lease, NetworkDefinition, NetworkStore, Peer};
use crate::shared::SharedState;

const MAX_FRAME: usize = 9216;
const TOKEN: usize = 32;

pub struct PeerPort {
    definition: NetworkDefinition,
    lease: Lease,
    socket: UdpSocket,
    peers: Arc<RwLock<Vec<Peer>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl PeerPort {
    /// Bind an ephemeral host-only carrier. The guest sees only Ethernet/IP;
    /// the carrier is not a published application port or TCP proxy.
    pub fn open(
        store: NetworkStore,
        network: &str,
        sandbox: &str,
        ip: Option<Ipv4Addr>,
        mac: [u8; 6],
        shared: Arc<SharedState>,
    ) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let SocketAddr::V4(addr) = socket.local_addr()? else {
            unreachable!()
        };
        let mut token = [0; TOKEN];
        rustls::crypto::ring::default_provider()
            .secure_random
            .fill(&mut token)
            .map_err(|_| io::Error::other("cannot generate virtual network token"))?;
        let (definition, lease) = store.register(network, sandbox, ip, mac, addr, token)?;
        socket.set_read_timeout(Some(Duration::from_millis(30)))?;
        socket.set_write_timeout(Some(Duration::from_millis(1)))?;
        let rx = socket.try_clone()?;
        let initial = store.peers(&definition)?;
        update_dns(&shared, &initial);
        let peers = Arc::new(RwLock::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let peers = peers.clone();
            let stop = stop.clone();
            let def = definition.clone();
            let local = lease.peer.clone();
            std::thread::Builder::new()
                .name("virtual-network-rx".into())
                .spawn(move || {
                    let mut buf = [0; MAX_FRAME + TOKEN + 1];
                    let mut refresh = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        if refresh.elapsed() >= Duration::from_millis(100) {
                            // Fail closed if catalog access fails. A subsequent refresh
                            // can recover automatically once storage is available.
                            let current = store.peers(&def).unwrap_or_default();
                            update_dns(&shared, &current);
                            *peers.write().unwrap() = current;
                            refresh = Instant::now();
                        }
                        match rx.recv_from(&mut buf) {
                            Ok((n, source)) if (TOKEN + 14..=TOKEN + MAX_FRAME).contains(&n) => {
                                let frame = &buf[TOKEN..n];
                                let valid = peers.read().unwrap().iter().any(|peer| {
                                    SocketAddr::V4(peer.socket) == source
                                        && peer.token == buf[..TOKEN]
                                        && frame::addressed_to(frame, local.member.mac)
                                        && frame::classify(
                                            frame,
                                            peer.member.mac,
                                            peer.member.ip,
                                            def.gateway(),
                                        ) == Route::Peer(local.member.ip)
                                });
                                if valid {
                                    shared.push_rx_frame_and_wake(frame.to_vec());
                                }
                            }
                            Ok(_) => {}
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    io::ErrorKind::WouldBlock
                                        | io::ErrorKind::TimedOut
                                        | io::ErrorKind::Interrupted
                                ) => {}
                            Err(_) => break,
                        }
                    }
                })?
        };
        Ok(Self {
            definition,
            lease,
            socket,
            peers,
            stop,
            worker: Some(worker),
        })
    }

    pub fn ip(&self) -> Ipv4Addr {
        self.lease.peer.member.ip
    }
    pub fn gateway(&self) -> Ipv4Addr {
        self.definition.gateway()
    }

    /// Returns true if the frame belongs to the named network (even if dropped).
    /// False lets the original gateway handle the frame without changes.
    pub fn send(&self, frame: &[u8]) -> bool {
        if frame.len() > MAX_FRAME {
            return true;
        }
        match frame::classify(frame, self.lease.peer.member.mac, self.ip(), self.gateway()) {
            Route::External => false,
            Route::Drop => true,
            Route::Peer(ip) => {
                if let Some(peer) = self
                    .peers
                    .read()
                    .unwrap()
                    .iter()
                    .find(|p| p.member.ip == ip)
                {
                    if frame::addressed_to(frame, peer.member.mac) {
                        let mut data = Vec::with_capacity(TOKEN + frame.len());
                        data.extend_from_slice(&self.lease.peer.token);
                        data.extend_from_slice(frame);
                        let _ = self.socket.send_to(&data, peer.socket);
                    }
                }
                true
            }
        }
    }
}

impl Drop for PeerPort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn update_dns(shared: &SharedState, peers: &[Peer]) {
    shared.set_virtual_network_names(
        peers
            .iter()
            .map(|p| (p.member.name.to_ascii_lowercase(), p.member.ip))
            .collect(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: [u8; 6] = [2, 0, 0, 0, 0, 2];
    const B: [u8; 6] = [2, 0, 0, 0, 0, 3];
    const C: [u8; 6] = [2, 0, 0, 0, 0, 4];

    fn arp(src: [u8; 6], ip: Ipv4Addr, dst: Ipv4Addr) -> Vec<u8> {
        let mut f = vec![0; 42];
        f[..6].fill(255);
        f[6..12].copy_from_slice(&src);
        f[12..22].copy_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
        f[22..28].copy_from_slice(&src);
        f[28..32].copy_from_slice(&ip.octets());
        f[38..42].copy_from_slice(&dst.octets());
        f
    }

    #[test]
    fn direct_delivery_isolation_and_lease_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let sandboxes = temp.path().join("sandboxes");
        let store = || NetworkStore::for_sandboxes(&sandboxes).unwrap();
        store().create("blue", None).unwrap();
        store().create("red", None).unwrap();
        let sa = Arc::new(SharedState::new(16));
        let sb = Arc::new(SharedState::new(16));
        let sc = Arc::new(SharedState::new(16));
        let a = PeerPort::open(store(), "blue", "a", None, A, sa.clone()).unwrap();
        let b = PeerPort::open(store(), "blue", "b", None, B, sb.clone()).unwrap();
        let c = PeerPort::open(store(), "red", "c", None, C, sc.clone()).unwrap();
        assert_ne!(a.ip(), b.ip());
        assert!(PeerPort::open(store(), "blue", "duplicate", Some(a.ip()), C, sc.clone()).is_err());
        assert!(store().remove("blue").is_err());
        let frame = arp(A, a.ip(), b.ip());
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(a.send(&frame));
            if let Some(actual) = sb.rx_ring.pop() {
                assert_eq!(actual, frame);
                break;
            }
            assert!(Instant::now() < deadline, "no peer frame delivered");
            std::thread::sleep(Duration::from_millis(25));
        }
        // Ethernet IPv4 unicast is delivered unchanged in both directions.
        for (source, destination, source_mac, destination_mac, queue) in
            [(&a, &b, A, B, &sb.rx_ring), (&b, &a, B, A, &sa.rx_ring)]
        {
            while queue.pop().is_some() {}
            let mut packet = vec![0; 34];
            packet[..6].copy_from_slice(&destination_mac);
            packet[6..12].copy_from_slice(&source_mac);
            packet[12..14].copy_from_slice(&[8, 0]);
            packet[14] = 0x45;
            packet[16..18].copy_from_slice(&20u16.to_be_bytes());
            packet[26..30].copy_from_slice(&source.ip().octets());
            packet[30..34].copy_from_slice(&destination.ip().octets());
            assert!(source.send(&packet));
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(actual) = queue.pop() {
                    // Earlier ARP retries may still be in flight.
                    if actual == frame {
                        continue;
                    }
                    assert_eq!(actual, packet);
                    break;
                }
                assert!(Instant::now() < deadline, "IPv4 frame did not arrive");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert_eq!(sa.virtual_network_name("b.msb"), Some(Some(b.ip())));
        assert_eq!(sa.virtual_network_name("c.msb"), Some(None));
        assert!(sc.rx_ring.is_empty());
        let attacker = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut bogus = vec![0; TOKEN];
        bogus.extend_from_slice(&frame);
        while sb.rx_ring.pop().is_some() {}
        attacker
            .send_to(&bogus, b.socket.local_addr().unwrap())
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(sb.rx_ring.is_empty());
        drop(a);
        drop(b);
        assert!(store().inspect("blue").unwrap().1.is_empty());
        store().remove("blue").unwrap();
        drop(c);
        store().remove("red").unwrap();
    }
}
