//! Local, in-process SDK adapter. JSON values are view models, never CLI output.
use anyhow::{Context as _, Result, ensure};
use futures::StreamExt;
use microsandbox::{Context, context::LocalContext, sandbox::{SandboxRecord, SandboxMetricsReport, SandboxMetricsState, RootfsSource, all_sandbox_metrics_reports_local}, image::{Image, ImageHandle}, logs::{LogOptions, LogSource, EventStreamOptions, EventStreamStart}};
use microsandbox_network::virtual_network::NetworkStore;
use serde_json::{Value, json};
use std::{path::{Path, PathBuf}, sync::{Arc, OnceLock}, future::Future};

static EXECUTOR: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
static LOCAL: OnceLock<Result<Arc<LocalContext>, String>> = OnceLock::new();

pub fn executor() -> Result<&'static tokio::runtime::Runtime> {
    EXECUTOR.get_or_init(|| tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string()))
        .as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}
pub fn block_on<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    executor()?.block_on(future)
}
pub fn local() -> Result<Arc<LocalContext>> {
    LOCAL.get_or_init(|| LocalContext::lazy().map(Arc::new).map_err(|e| e.to_string()))
        .as_ref().cloned().map_err(|e| anyhow::anyhow!("{e}"))
}
async fn record(local: &LocalContext, name: &str) -> Result<SandboxRecord> {
    Ok(local.sandbox_ops().get(local.clone_shared(), name).await?)
}
fn image_json(img: &ImageHandle) -> Value {
    json!({"reference": img.reference(), "digest": img.manifest_digest(),
        "size_bytes": img.size_bytes(), "architecture": img.architecture(),
        "os": img.os(), "layer_count": img.layer_count(), "created_at": img.created_at()})
}
fn volume_json(v: &microsandbox::Volume) -> Value {
    json!({"name":v.name(),"kind":v.kind().as_str(),"quota_mib":v.observation().quota_mib,
        "used_bytes":v.observation().used_bytes,"capacity_bytes":v.observation().capacity_bytes,
        "disk_format":v.disk_format(),"disk_fstype":v.disk_fstype(),"created_at":v.created_at()})
}
fn sandbox_json(s: &SandboxRecord) -> Value {
    let image = s.config().ok().map(|c| match c.spec.image {
        RootfsSource::Oci(oci) => oci.reference,
        RootfsSource::Bind { path, .. } | RootfsSource::DiskImage { path, .. } => path.display().to_string(),
    });
    json!({"name":s.name(),"status":format!("{:?}",s.status_snapshot()),"created_at":s.created_at(),"image":image})
}
async fn pull(local: &LocalContext, reference: &str) -> Result<()> {
    use microsandbox_image::{GlobalCache, Registry, Platform, Reference, PullOptions, PullPolicy, RootfsMaterialization};
    let cache = GlobalCache::new(&local.cache_dir())?.operation();
    let image_ref: Reference = reference.parse()?;
    let defaults = &local.config().sandbox_defaults.oci;
    let materialization = if matches!(defaults.root_disk, Some(microsandbox::sandbox::RootDisk::Flat { .. })) {
        RootfsMaterialization::Flat
    } else { RootfsMaterialization::Layered };
    let options = PullOptions { pull_policy: PullPolicy::Always, force: false, materialization };
    if let Some((_, metadata)) = Registry::pull_cached_async(&cache, &image_ref, &options).await? {
        Image::persist(local, reference, metadata).await?;
        return Ok(());
    }
    let config = local.registry_config(image_ref.registry(), Default::default()).await?;
    let registry = Registry::builder(Platform::host_linux(), cache)
        .auth(config.auth).extra_ca_certs(config.ca_certs)
        .add_insecure_registries(config.insecure_registries)
        .trusted_token_origins(image_ref.resolve_registry(), config.trusted_token_origins)
        .build()?;
    let (_, metadata) = registry.pull_with_metadata(&image_ref, &options, None).await?;
    Image::persist(local, reference, metadata).await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Runtime { path: PathBuf }
impl Runtime {
    pub fn discover() -> Self {
        Self { path: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("msd.exe")) }
    }
    pub fn path(&self) -> &Path { &self.path }
    pub fn list(&self, kind: Kind) -> Result<Vec<Value>> {
        block_on(async {
            let local = local()?;
            Ok(match kind {
                Kind::Sandboxes => {
                    let mut rows = Vec::new();
                    let mut cursor = None;
                    loop {
                        let mut query = microsandbox::SandboxListBuilder::default().limit(100);
                        if let Some(next) = cursor.take() { query = query.cursor(next); }
                        let page = local.sandbox_ops().list(local.clone_shared(), query).await?;
                        rows.extend(page.sandboxes.iter().map(sandbox_json));
                        cursor = page.next_cursor;
                        if cursor.is_none() { break; }
                    }
                    rows
                }
                Kind::Images => Image::list_local(&local).await?.iter().map(image_json).collect(),
                Kind::Volumes => local.volumes().list().await?.iter().map(volume_json).collect(),
                Kind::Networks => NetworkStore::for_sandboxes(&local.sandboxes_dir())?.list()?
                    .into_iter().map(|d| json!({"name":d.name,"subnet":format!("{}/24",d.subnet),"gateway":d.gateway()})).collect(),
                Kind::Snapshots => {
                    let mut rows = Vec::new();
                    for group in local.snapshots().list().await? {
                        let head = group.head().await?;
                        rows.push(json!({"name":group.name(),"head":head.as_ref().map(|c|c.id()),"count":group.checkpoints().await?.len()}));
                    }
                    rows
                }
            })
        })
    }
    pub fn inspect(&self, kind: Kind, name: &str) -> Result<Value> {
        target(name)?;
        block_on(async {
            let local = local()?;
            Ok(match kind {
                Kind::Sandboxes => {
                    let s = record(&local,name).await?;
                    let mut value = sandbox_json(&s);
                    value["config"] = serde_json::from_str(s.config_json())?;
                    value["active_config"] = s.active_config_json().map(serde_json::from_str).transpose()?.unwrap_or(Value::Null);
                    value["updated_at"] = json!(s.updated_at());
                    if matches!(s.status_snapshot(),microsandbox::sandbox::SandboxStatus::Running | microsandbox::sandbox::SandboxStatus::Paused) {
                        value["pause"] = json!(tokio::time::timeout(std::time::Duration::from_millis(250),s.pause_state()).await.ok().and_then(|result|result.ok()));
                    }
                    value["storage"] = match s.storage_usage().await { Ok(v) => serde_json::to_value(v)?, Err(e) => json!({"unavailable_reason":e.to_string()}) };
                    value
                }
                Kind::Images => {
                    let detail = Image::inspect_local(&local,name).await?;
                    let mut value = image_json(&detail.handle);
                    value["layers"] = json!(detail.layers.iter().map(|l|json!({"diff_id":l.diff_id,"blob_digest":l.blob_digest,"media_type":l.media_type,"compressed_size_bytes":l.compressed_size_bytes,"erofs_size_bytes":l.erofs_size_bytes,"position":l.position})).collect::<Vec<_>>());
                    value["config"] = json!(detail.config.as_ref().map(|c|json!({"digest":c.digest,"env":c.env,"cmd":c.cmd,"entrypoint":c.entrypoint,"working_dir":c.working_dir,"user":c.user,"labels":c.labels,"stop_signal":c.stop_signal})));
                    value
                }
                Kind::Volumes => volume_json(&local.volumes().get(name).await?),
                Kind::Networks => {
                    let (d,members) = NetworkStore::for_sandboxes(&local.sandboxes_dir())?.inspect(name)?;
                    json!({"name":d.name,"subnet":format!("{}/24",d.subnet),"gateway":d.gateway(),"members":members})
                }
                Kind::Snapshots => {
                    let group = local.snapshots().get(name).await?;
                    let head = group.head().await?;
                    let checkpoints = group.checkpoints().await?.iter().map(|s| json!({
                        "snapshot_id":s.id(),"digest":s.digest(),"name":s.name(),"group":s.group(),
                        "parent_digest":s.parent_digest(),"state_kind":s.state_kind().as_str(),
                        "image_ref":s.image_ref(),"size_bytes":s.size_bytes(),"created_at":s.created_at(),
                        "artifact_path":s.path().ok().map(|p|p.display().to_string())
                    })).collect::<Vec<_>>();
                    json!({"name":group.name(),"head":head.as_ref().map(|c|c.id()),"count":checkpoints.len(),"checkpoints":checkpoints})
                }
            })
        })
    }
    pub fn metrics(&self) -> Result<Vec<Value>> {
        block_on(async { let local = local()?; Ok(all_sandbox_metrics_reports_local(&local, false).await?.iter().map(metrics_json).collect()) })
    }
    pub fn logs(&self, name: &str) -> Result<String> {
        target(name)?;
        block_on(async {
            let local = local()?;
            let opts = LogOptions { tail:Some(500), sources:vec![LogSource::Stdout,LogSource::Stderr,LogSource::Output], ..Default::default() };
            let entries = record(&local,name).await?.logs(&opts).await?;
            Ok(entries.iter().map(|e|format!("{} {}\n",e.timestamp.to_rfc3339(),String::from_utf8_lossy(&e.data))).collect())
        })
    }
    pub fn events(&self) -> Result<Vec<Value>> {
        block_on(async {
            let local = local()?;
            let options = EventStreamOptions::new(EventStreamStart::Since(chrono::Utc::now()-chrono::Duration::hours(24)),None,false);
            let mut stream = local.sandboxes().event_stream(None,&options).await?;
            let mut rows = Vec::new();
            while let Some(event) = stream.next().await { rows.push(serde_json::to_value(event?)?); }
            Ok(rows)
        })
    }
    pub fn perform(&self, op: Operation) -> Result<String> {
        // Validate the typed request before entering the SDK.
        op.validate()?;
        block_on(async {
            let local = local()?;
            let boxes = local.sandboxes();
            use Operation::*;
            match op {
                Create {name,image,cpus,memory,network,ip,ports,volume,start} => {
                    let opts = microsandbox_cli::commands::common::SandboxOpts {
                        name:Some(name.clone()), cpus:Some(cpus), memory:Some(format!("{memory}M")),
                        port:split(&ports), mount_named:split(&volume),
                        no_net:network=="无网络",
                        network:(!matches!(network.as_str(),""|"默认隔离"|"无网络")).then_some(network),
                        ip:if ip.trim().is_empty(){None}else{Some(ip.parse()?)}, quiet:true,
                        ..Default::default()
                    };
                    let builder = microsandbox_cli::commands::common::apply_sandbox_opts(boxes.builder(&name).image(image),&opts)?;
                    let sandbox = builder.detached(true).create_detached().await?;
                    sandbox.detach().await?;
                    if !start { record(&local,&name).await?.stop().await?; }
                }
                Start(n) => { boxes.start_detached(&n).await?.detach().await?; }
                Stop(n) => { record(&local,&n).await?.stop().await?; }
                Pause(n) => { boxes.get_for_control(&n).await?.pause().await?; }
                Resume(n) => { boxes.get_for_control(&n).await?.resume().await?; }
                Restart(n) => { record(&local,&n).await?.restart().await?.detach().await?; }
                Remove(kind,n) => match kind {
                    Kind::Sandboxes => boxes.remove(&n).await?,
                    Kind::Images => { Image::remove_local(&local,&n,false).await?; }
                    Kind::Volumes => local.volumes().remove(&n).await?,
                    Kind::Networks => { NetworkStore::for_sandboxes(&local.sandboxes_dir())?.remove(&n)?; }
                    Kind::Snapshots => { local.snapshots().get(&n).await?.remove().await?; }
                },
                Fork{source,name} => { record(&local,&source).await?.fork(name).fork().await?.detach().await?; }
                Pull(n) => pull(&local,&n).await?,
                Volume{name,kind,size} => {
                    let builder = local.volumes().builder(name);
                    let builder = if kind=="disk" { builder.disk().size(microsandbox_cli::ui::parse_size_mib(&size).map_err(anyhow::Error::msg)?) } else { builder.directory() };
                    builder.create().await?;
                }
                Network{name,subnet} => {
                    let subnet = if subnet.trim().is_empty(){None}else{Some(subnet.trim_end_matches("/24").parse()?)};
                    NetworkStore::for_sandboxes(&local.sandboxes_dir())?.create(&name,subnet)?;
                }
                Snapshot{source,name,full} => { record(&local,&source).await?.snapshot_with(&name,|opts|if full{opts.full()}else{opts}).await?; }
                Restore{source,name} => { boxes.restore(source).name(name).restore().await?.detach().await?; }
            }
            Ok("操作成功".into())
        })
    }
}
fn split(s:&str)->Vec<String>{s.split(',').map(str::trim).filter(|v|!v.is_empty()).map(str::to_owned).collect()}
fn metrics_json(report: &SandboxMetricsReport) -> serde_json::Value {
    let metrics = &report.metrics;
    serde_json::json!({
        "name": report.name,
        "state": state_str(report.state),
        "cpus": report.cpus,
        "timestamp": metrics.timestamp.to_rfc3339(),
        "cpu_percent": metrics.cpu_percent,
        "vcpu_time_ns": metrics.vcpu_time_ns,
        "memory_bytes": metrics.memory_bytes,
        "memory_available_bytes": metrics.memory_available_bytes,
        "memory_host_resident_bytes": metrics.memory_host_resident_bytes,
        "memory_limit_bytes": metrics.memory_limit_bytes,
        "disk_read_bytes": metrics.disk_read_bytes,
        "disk_write_bytes": metrics.disk_write_bytes,
        "net_rx_bytes": metrics.net_rx_bytes,
        "net_tx_bytes": metrics.net_tx_bytes,
        "upper_used_bytes": metrics.upper_used_bytes,
        "upper_free_bytes": metrics.upper_free_bytes,
        "upper_host_allocated_bytes": metrics.upper_host_allocated_bytes,
        "uptime_secs": metrics.uptime.as_secs_f64(),
    })
}

fn state_str(state: SandboxMetricsState) -> &'static str {
    match state {
        SandboxMetricsState::Running => "running",
        SandboxMetricsState::Stalled => "stalled",
        SandboxMetricsState::Exited => "exited",
    }
}


pub fn target(s:&str)->Result<()> {
    ensure!(!s.trim().is_empty() && !s.starts_with('-') && !s.chars().any(|c|matches!(c,'\0'|'\r'|'\n')),"名称或资源引用无效"); Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind { Sandboxes, Images, Volumes, Networks, Snapshots }
impl Kind {
    pub const ALL:[Self;5]=[Self::Sandboxes,Self::Images,Self::Volumes,Self::Networks,Self::Snapshots];
    pub fn label(self)->&'static str {match self {Self::Sandboxes=>"沙箱",Self::Images=>"镜像",Self::Volumes=>"存储卷",Self::Networks=>"网络",Self::Snapshots=>"快照"}}
    pub fn symbol(self)->&'static str {match self {Self::Sandboxes=>"◇",Self::Images=>"▣",Self::Volumes=>"▤",Self::Networks=>"⌘",Self::Snapshots=>"◷"}}
    pub fn key(self)->&'static str {if self==Self::Images{"reference"}else{"name"}}
}
#[derive(Clone, Debug)]
pub enum Operation {
    Create { name:String,image:String,cpus:u8,memory:u32,network:String,ip:String,ports:String,volume:String,start:bool },
    Start(String), Stop(String), Pause(String), Resume(String), Restart(String), Remove(Kind,String),
    Fork { source:String,name:String }, Pull(String), Volume{ name:String,kind:String,size:String },
    Network { name:String,subnet:String }, Snapshot { source:String,name:String,full:bool },
    Restore { source:String,name:String },
}
impl Operation {
    pub fn validate(&self)->Result<()> {
        use Operation::*;
        match self {
            Start(n)|Stop(n)|Pause(n)|Resume(n)|Restart(n)|Pull(n)|Remove(_,n) => target(n)?,
            Fork{source,name}|Restore{source,name}|Snapshot{source,name,..} => { target(source)?; target(name)?; }
            Volume{name,kind,size} => {
                target(name)?;
                ensure!(kind=="dir"||kind=="disk","卷类型必须为 dir 或 disk");
                if kind=="disk" {
                    ensure!(!size.trim().is_empty(),"磁盘卷必须指定容量");
                    ensure!(microsandbox_cli::ui::parse_size_mib(size).map_err(anyhow::Error::msg)?>0,"磁盘卷容量必须大于零");
                } else { ensure!(size.trim().is_empty(),"仅 disk 卷可指定容量"); }
            }
            Network{name,subnet} => { target(name)?; if !subnet.trim().is_empty(){validate_subnet(subnet)?;} }
            Create{name,image,cpus,memory,network,ip,ports,volume,..} => {
                target(name)?; target(image)?;
                ensure!(*cpus>0 && *memory>0,"CPU 和内存必须大于 0");
                if !matches!(network.as_str(),""|"默认隔离"|"无网络"){ target(network)?; }
                if !ip.trim().is_empty() {
                    ensure!(!matches!(network.as_str(),""|"默认隔离"|"无网络"),"指定 IPv4 地址需要命名网络");
                    ip.parse::<std::net::Ipv4Addr>()?;
                }
                for v in split(ports).iter().chain(split(volume).iter()){target(v)?;}
            }
        }
        Ok(())
    }
}
pub fn validate_subnet(s:&str)->Result<()>{
    let p=s.strip_suffix("/24").context("子网必须为 /24")?.parse::<std::net::Ipv4Addr>()?;
    ensure!(p.is_private()&&p.octets()[3]==0,"子网必须为 RFC1918 私有网络地址");Ok(())
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn subnet_rules(){assert!(validate_subnet("172.20.0.0/24").is_ok());for s in ["8.8.8.0/24","10.1.0.2/24","10.1.0.0/16"]{assert!(validate_subnet(s).is_err());}}
    #[test] fn named_create(){let a=Operation::Create{name:"dev".into(),image:"python:3.12".into(),cpus:2,memory:512,network:"dev-net".into(),ip:"172.20.0.3".into(),ports:"8080:80".into(),volume:"cache:/cache".into(),start:true};assert!(a.validate().is_ok());}
    #[test] fn dangerous_flags_rejected(){assert!(Operation::Remove(Kind::Sandboxes,"--force".into()).validate().is_err());}
    #[test] fn snapshot_group_removal(){assert!(Operation::Remove(Kind::Snapshots,"backup".into()).validate().is_ok());}
    #[test] fn disk_needs_size(){assert!(Operation::Volume{name:"disk".into(),kind:"disk".into(),size:"".into()}.validate().is_err());}
}
