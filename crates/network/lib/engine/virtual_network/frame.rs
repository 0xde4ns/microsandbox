//! Classify IPv4 and ARP frames before they reach the ordinary gateway.
use std::net::Ipv4Addr;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    External,
    Peer(Ipv4Addr),
    Drop,
}

/// Only permit a member to originate its assigned MAC and IPv4 address.
/// Unknown protocols remain with the existing isolated gateway (e.g. IPv6).
pub(super) fn classify(frame: &[u8], mac: [u8; 6], ip: Ipv4Addr, gateway: Ipv4Addr) -> Route {
    if frame.len() < 14 || frame[6..12] != mac {
        return Route::Drop;
    }
    let peer = match u16::from_be_bytes([frame[12], frame[13]]) {
        0x0800 => {
            if frame.len() < 34 || frame[14] >> 4 != 4 || frame[14] & 15 < 5 {
                return Route::Drop;
            }
            let header = usize::from(frame[14] & 15) * 4;
            let total = usize::from(u16::from_be_bytes([frame[16], frame[17]]));
            if total < header || 14 + total > frame.len() || frame[26..30] != ip.octets() {
                return Route::Drop;
            }
            Ipv4Addr::new(frame[30], frame[31], frame[32], frame[33])
        }
        0x0806 => {
            if frame.len() < 42
                || frame[14..20] != [0, 1, 8, 0, 6, 4]
                || !matches!(&frame[20..22], [0, 1] | [0, 2])
                || frame[22..28] != mac
            {
                return Route::Drop;
            }
            // ARP probes with an unspecified sender are permitted, but cannot
            // assert ownership of another address.
            if frame[28..32] != ip.octets() && frame[28..32] != [0; 4] {
                return Route::Drop;
            }
            Ipv4Addr::new(frame[38], frame[39], frame[40], frame[41])
        }
        // Prevent tagged Ethernet frames from bypassing classification.
        0x8100 | 0x88a8 => return Route::Drop,
        _ => return Route::External,
    };
    if peer == gateway || peer.octets()[..3] != ip.octets()[..3] {
        Route::External
    } else if peer == ip || matches!(peer.octets()[3], 0 | 255) {
        Route::Drop
    } else {
        Route::Peer(peer)
    }
}

pub(super) fn addressed_to(frame: &[u8], mac: [u8; 6]) -> bool {
    frame.len() >= 14 && (frame[..6] == mac || (frame[..6] == [255; 6] && frame[12..14] == [8, 6]))
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 2];
    const IP: Ipv4Addr = Ipv4Addr::new(10, 100, 1, 2);
    const GW: Ipv4Addr = Ipv4Addr::new(10, 100, 1, 1);

    fn ipv4(dst: Ipv4Addr, source: Ipv4Addr) -> Vec<u8> {
        let mut f = vec![0; 34];
        f[6..12].copy_from_slice(&MAC);
        f[12..14].copy_from_slice(&[8, 0]);
        f[14] = 0x45;
        f[16..18].copy_from_slice(&20u16.to_be_bytes());
        f[26..30].copy_from_slice(&source.octets());
        f[30..34].copy_from_slice(&dst.octets());
        f
    }

    #[test]
    fn only_local_unicast_goes_to_peer() {
        let peer = Ipv4Addr::new(10, 100, 1, 3);
        assert_eq!(classify(&ipv4(peer, IP), MAC, IP, GW), Route::Peer(peer));
        assert_eq!(classify(&ipv4(GW, IP), MAC, IP, GW), Route::External);
        assert_eq!(
            classify(&ipv4(Ipv4Addr::new(8, 8, 8, 8), IP), MAC, IP, GW),
            Route::External
        );
        assert_eq!(classify(&ipv4(peer, GW), MAC, IP, GW), Route::Drop);
        assert_eq!(
            classify(&ipv4(Ipv4Addr::new(10, 100, 1, 255), IP), MAC, IP, GW),
            Route::Drop
        );
    }

    #[test]
    fn arp_and_spoofed_frames() {
        let peer = Ipv4Addr::new(10, 100, 1, 3);
        let mut f = vec![0; 42];
        f[..6].fill(255);
        f[6..12].copy_from_slice(&MAC);
        f[12..22].copy_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
        f[22..28].copy_from_slice(&MAC);
        f[28..32].copy_from_slice(&IP.octets());
        f[38..42].copy_from_slice(&peer.octets());
        assert_eq!(classify(&f, MAC, IP, GW), Route::Peer(peer));
        assert!(addressed_to(&f, [2, 0, 0, 0, 0, 3]));
        f[28..32].copy_from_slice(&GW.octets());
        assert_eq!(classify(&f, MAC, IP, GW), Route::Drop);
        assert_eq!(classify(&f[..12], MAC, IP, GW), Route::Drop);
    }
}
