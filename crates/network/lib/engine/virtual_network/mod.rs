//! Host-local named IPv4 Ethernet networks. Frames go directly between member
//! runtimes over authenticated loopback datagrams; no guest service ports are published.

mod frame;
mod registry;
mod transport;

pub use registry::{NetworkDefinition, NetworkMember, NetworkStore};
pub use transport::PeerPort;
