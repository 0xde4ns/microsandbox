//! Management commands for local named virtual networks.
use clap::{Args, Subcommand};
use microsandbox_network::virtual_network::NetworkStore;
use std::net::Ipv4Addr;

/// Manage named virtual networks (local IPv4 preview).
#[derive(Debug, Args)]
pub struct NetworkArgs {
    /// Network operation.
    #[command(subcommand)]
    pub command: NetworkCommand,
}

/// Available network operations.
#[derive(Debug, Subcommand)]
pub enum NetworkCommand {
    /// Create a network with a private /24 subnet.
    Create {
        /// Unique network name.
        name: String,
        /// Canonical RFC1918 /24 (automatic allocation when omitted).
        #[arg(long)]
        subnet: Option<String>,
    },
    /// List local networks.
    #[command(visible_alias = "ls")]
    List,
    /// Inspect a network and its active endpoints.
    Inspect {
        /// Network name.
        name: String,
    },
    /// Remove a network with no running members.
    #[command(visible_alias = "rm")]
    Remove {
        /// Network name.
        name: String,
    },
}

/// Execute the selected management operation.
pub fn run(args: NetworkArgs) -> anyhow::Result<()> {
    let context = super::common::selected_context()?;
    let local = context
        .as_local()
        .ok_or_else(|| anyhow::anyhow!("named virtual networks are local-only"))?;
    let store = NetworkStore::for_sandboxes(&local.sandboxes_dir())?;
    match args.command {
        NetworkCommand::Create { name, subnet } => {
            let subnet = subnet
                .map(|s| -> anyhow::Result<Ipv4Addr> {
                    Ok(s.strip_suffix("/24")
                        .ok_or_else(|| anyhow::anyhow!("subnet must be /24"))?
                        .parse()?)
                })
                .transpose()?;
            let def = store.create(&name, subnet)?;
            println!("{}", def.name);
        }
        NetworkCommand::List => {
            println!("NAME\tSUBNET\tGATEWAY");
            for def in store.list()? {
                println!("{}\t{}/24\t{}", def.name, def.subnet, def.gateway());
            }
        }
        NetworkCommand::Inspect { name } => {
            let (def, members) = store.inspect(&name)?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"name": def.name, "subnet": format!("{}/24", def.subnet), "gateway": def.gateway(), "members": members})
                )?
            );
        }
        NetworkCommand::Remove { name } => {
            store.remove(&name)?;
            println!("{name}");
        }
    }
    Ok(())
}
