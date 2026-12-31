//! Only the SDK's private launch protocol is dispatched here, never UI commands.
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use microsandbox_cli::machine_cmd::{self, MachineArgs};

#[derive(Parser)]
struct Worker {
    #[command(flatten)] logs: microsandbox_cli::log_args::LogArgs,
    #[command(subcommand)] command: Command,
}
#[derive(Subcommand)]
enum Command {
    Machine(Box<MachineArgs>),
    #[command(name = "__snapshot-editor")]
    SnapshotEditor { firmware: PathBuf, scratch: PathBuf, chain: PathBuf, lower: Option<PathBuf> },
    #[command(name = "__launch-protocol")]
    LaunchProtocol,
}

pub fn initialize() -> anyhow::Result<()> {
    microsandbox_desktop::link_firmware();
    microsandbox::setup::register_embedded_runtime()?;
    microsandbox::runtime::register_own_runtime(own_launch_capabilities)?;
    Ok(())
}

pub fn dispatch() -> anyhow::Result<bool> {
    let Some(arg) = std::env::args_os().nth(1) else { return Ok(false); };
    if arg == "--version" {
        println!("msb {}", microsandbox::setup::EMBEDDED_RUNTIME_VERSION);
        return Ok(true);
    }
    if !["machine", "__snapshot-editor", "__launch-protocol"].iter().any(|v| arg == *v) {
        anyhow::bail!("未知启动参数");
    }
    let worker = Worker::try_parse()?;
    let log_level = worker.logs.selected_level();
    match worker.command {
        Command::LaunchProtocol => println!("{}", serde_json::to_string(&own_launch_capabilities())?),
        Command::SnapshotEditor { firmware, scratch, chain, lower } => {
            microsandbox_runtime::vm::enter_snapshot_editor(&firmware, &scratch, &chain, lower.as_deref()).map_err(|e|anyhow::anyhow!("{e}"))?;
        }
        Command::Machine(mut args) => {
            args.log_level = args.log_level.or(log_level).or(Some(microsandbox_runtime::logging::LogLevel::Info));
            if args.require_storage_reader {
                anyhow::ensure!(microsandbox_filesystem::agentd::EMBEDDED_STORAGE_READER,
                    "embedded recovery reader is required");
                microsandbox_filesystem::agentd::initialize_embedded_reader()?;
            } else {
                microsandbox_filesystem::agentd::initialize_agentd_payload()?;
            }
            machine_cmd::run(*args);
        }
    }
    Ok(true)
}

fn own_launch_capabilities() -> microsandbox_runtime::launch::LaunchCapabilities {
    microsandbox_runtime::launch::LaunchCapabilities {
        storage_reader: microsandbox_filesystem::agentd::EMBEDDED_STORAGE_READER,
        protected_guest_state: true,
        header_fields: Some(true),
        protocols: vec![2, 1],
        required_restore_backing: true,
        tcp_accept_queue_size: true,
        tcp_nagle: true,
        virtual_network: true,
        max_inbound_tcp_connections: true,
        http_deny_message: true,
        http_deny_json: true,
        http_connect_proxy: true,
        http_connect_proxy_auth: true,
        guest_clock: true,
        fs_state_limit: true,
        configuration_retention: true,
        nested_virt: Some(microsandbox_runtime::nested_virt_supported().unwrap_or(false)),
        exec_limits: true,
        multi_tenant: true,
        deferred_command_bindings: true,
        restored_exec_limits: true,
        network_policy_events: cfg!(unix),
        label_recording_policy: true,
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_sdk_launch_flags() {
        let cli = Worker::try_parse_from(["msd.exe","machine","--debug","--name","dev","--sandbox-id","1","--vcpus","2","--memory-mib","512","--config-file","launch.json"]).unwrap();
        assert!(cli.logs.debug);
        assert!(matches!(cli.command,Command::Machine(_)));
    }
}
