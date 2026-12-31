//! Local-only, structured CLI adapter for the dev-network runtime.
//! The desktop never starts a host shell or writes the catalog files directly.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{path::{Path, PathBuf}, process::{Command, Stdio}, io::Read, time::{Duration, Instant}};

#[derive(Clone, Debug)]
pub struct Runtime { path: PathBuf }
impl Runtime {
    pub fn discover() -> Self {
        let path = std::env::var_os("MSB_DESKTOP_CLI").map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(if cfg!(windows) {"msb.exe"} else {"msb"}))).filter(|p| p.is_file()))
            .unwrap_or_else(|| PathBuf::from(if cfg!(windows) {"msb.exe"} else {"msb"}));
        Self { path }
    }
    pub fn path(&self) -> &Path { &self.path }
    pub fn args(&self, args: &[String], timeout: Duration) -> Result<String> {
        let mut cmd = Command::new(&self.path);
        cmd.arg("--local").args(args).env("NO_COLOR","1")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().with_context(|| format!("无法启动 {}。请安装同一 dev-network 分支构建的 msb，或将它放在应用旁。", self.path.display()))?;
        let mut out = child.stdout.take().context("stdout")?;
        let mut err = child.stderr.take().context("stderr")?;
        let stdout = std::thread::spawn(move || { let mut b=Vec::new(); out.read_to_end(&mut b).map(|_| b) });
        let stderr = std::thread::spawn(move || { let mut b=Vec::new(); err.read_to_end(&mut b).map(|_| b) });
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? { break status; }
            if start.elapsed() > timeout {
                let _ = child.kill(); let _ = child.wait();
                bail!("msb 操作超时：{}", args.first().map(String::as_str).unwrap_or(""));
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let out = stdout.join().map_err(|_| anyhow::anyhow!("stdout 读取失败"))??;
        let err = stderr.join().map_err(|_| anyhow::anyhow!("stderr 读取失败"))??;
        let out = String::from_utf8_lossy(&out).into_owned();
        let err = String::from_utf8_lossy(&err).into_owned();
        if !status.success() { bail!("{}：{}", status, if err.trim().is_empty() { out.trim() } else { err.trim() }); }
        Ok(out)
    }
    pub fn read(&self, args: &[&str]) -> Result<String> { self.args(&strings(args),Duration::from_secs(30)) }
    pub fn json(&self, args: &[&str]) -> Result<Value> {
        let out = self.read(args)?;
        serde_json::from_str(&out).with_context(|| format!("msb 返回了非 JSON 结果：{}", args.join(" ")))
    }
    pub fn list(&self, kind: Kind) -> Result<Vec<Value>> {
        let v = match kind {
            Kind::Sandboxes => self.json(&["ls","--format","json"])?,
            Kind::Images => self.json(&["image","ls","--format","json"])?,
            Kind::Volumes => self.json(&["volume","ls","--format","json"])?,
            Kind::Snapshots => self.json(&["snap","ls","--format","json"])?,
            Kind::Networks => return parse_networks(&self.read(&["network","ls"])?),
        };
        v.as_array().cloned().context("msb 列表应返回数组")
    }
    pub fn inspect(&self, kind: Kind, name: &str) -> Result<Value> {
        target(name)?;
        match kind {
            Kind::Sandboxes => self.json(&["inspect",name,"--format","json"]),
            Kind::Images => self.json(&["image","inspect",name,"--format","json"]),
            Kind::Networks => self.json(&["network","inspect",name]),
            Kind::Volumes => Ok(serde_json::json!({"details":self.read(&["volume","inspect",name])?})),
            Kind::Snapshots => Ok(serde_json::json!({"details":self.read(&["snap","inspect",name])?,"checkpoints":self.json(&["snap","ls",name,"--format","json"])?})),
        }
    }
    pub fn metrics(&self) -> Result<Vec<Value>> {
        self.json(&["metrics","--format","json"])?.as_array().cloned().context("metrics 应返回数组")
    }
    pub fn logs(&self, name: &str) -> Result<String> {
        target(name)?; self.read(&["logs",name,"--tail","500","--timestamps","--no-color"])
    }
    pub fn events(&self) -> Result<Vec<Value>> {
        self.read(&["events","--since","24h","--json"])?.lines().filter(|l|!l.trim().is_empty())
            .map(|l|serde_json::from_str(l).context("事件 JSON 解析失败")).collect()
    }
    pub fn perform(&self, op: Operation) -> Result<String> {
        let args=op.arguments()?;
        let result=self.args(&args,Duration::from_secs(1800))?;
        if let Operation::Create{name,start:false,..}=op { self.args(&strings(&["stop",&name]),Duration::from_secs(120))?; }
        Ok(result)
    }
}
pub fn strings(args: &[&str]) -> Vec<String> { args.iter().map(|s|s.to_string()).collect() }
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
    pub fn arguments(&self)->Result<Vec<String>> {
        use Operation::*;
        let mut a=match self {
            Start(n)|Stop(n)|Pause(n)|Resume(n)|Restart(n) => {
                target(n)?;
                strings(&[match self {Start(_)=>"start",Stop(_)=>"stop",Pause(_)=>"pause",Resume(_)=>"resume",_=>"restart"}, n])
            }
            Remove(kind,n)=> {
                target(n)?;
                match kind {Kind::Sandboxes=>strings(&["rm",n]),Kind::Images=>strings(&["image","rm",n]),Kind::Volumes=>strings(&["volume","rm",n]),Kind::Networks=>strings(&["network","rm",n]),Kind::Snapshots=>strings(&["snap","rm",n,"--all"])}
            }
            Pull(n)=>{ target(n)?; strings(&["pull",n]) }
            Fork{source,name}=>{target(source)?;target(name)?;strings(&["fork",source,"--name",name])}
            Restore{source,name}=>{target(source)?;target(name)?;strings(&["restore",source,"--name",name])}
            Volume{name,kind,size}=>{
                target(name)?; ensure!(kind=="dir"||kind=="disk","卷类型必须为 dir 或 disk");
                let mut a=strings(&["volume","create",name,"--kind",kind]);
                if !size.trim().is_empty(){ensure!(kind=="disk","仅 disk 卷可指定容量");arg(&mut a,"--size",size)?;} a
            }
            Network{name,subnet}=>{
                target(name)?;
                let mut a=strings(&["network","create",name]);
                if !subnet.trim().is_empty(){validate_subnet(subnet)?;arg(&mut a,"--subnet",subnet)?;} a
            }
            Snapshot{source,name,full}=>{
                target(source)?;target(name)?;
                let mut a=strings(&["snap","create",name,"--sandbox",source]);
                if *full {a.push("--full".into());} a
            }
            Create{name,image,cpus,memory,network,ip,ports,volume,..}=>{
                target(name)?;target(image)?;ensure!(*cpus>0 && *memory>0,"CPU 和内存必须大于 0");
                let mut a=strings(&["create","--name",name,"--cpus",&cpus.to_string(),"--memory",&format!("{memory}M")]);
                match network.as_str(){""|"默认隔离"=>{}, "无网络"=>a.push("--no-net".into()), n=>arg(&mut a,"--network",n)?}
                if !ip.trim().is_empty(){ensure!(!network.is_empty()&&network!="默认隔离"&&network!="无网络","指定 IPv4 地址需要命名网络");ip.parse::<std::net::Ipv4Addr>()?;arg(&mut a,"--ip",ip)?;}
                for v in ports.split(',').map(str::trim).filter(|v|!v.is_empty()){arg(&mut a,"--port",v)?;}
                for v in volume.split(',').map(str::trim).filter(|v|!v.is_empty()){arg(&mut a,"--mount-named",v)?;}
                a.push(image.clone());a
            }
        };
        Ok(std::mem::take(&mut a))
    }
}
fn arg(a:&mut Vec<String>,flag:&str,value:&str)->Result<()> {target(value)?;a.extend([flag.to_string(),value.to_string()]);Ok(())}
pub fn validate_subnet(s:&str)->Result<()>{
    let p=s.strip_suffix("/24").context("子网必须为 /24")?.parse::<std::net::Ipv4Addr>()?;
    ensure!(p.is_private()&&p.octets()[3]==0,"子网必须为 RFC1918 私有网络地址");Ok(())
}
pub fn parse_networks(s:&str)->Result<Vec<Value>> {
    let mut out=Vec::new();
    for line in s.lines().filter(|l|!l.trim().is_empty()) {
        let c:Vec<_>=line.split('\t').collect();
        if c.first()==Some(&"NAME"){continue}
        ensure!(c.len()==3,"命名网络列表格式错误");
        out.push(serde_json::json!({"name":c[0],"subnet":c[1],"gateway":c[2]}));
    } Ok(out)
}
#[cfg(test)] mod tests{
    use super::*;
    #[test] fn network_table(){let v=parse_networks("NAME\tSUBNET\tGATEWAY\ndev-net\t172.20.0.0/24\t172.20.0.1\r\n").unwrap();assert_eq!(v[0]["name"],"dev-net");}
    #[test] fn subnet_rules(){assert!(validate_subnet("172.20.0.0/24").is_ok());for s in ["8.8.8.0/24","10.1.0.2/24","10.1.0.0/16"]{assert!(validate_subnet(s).is_err());}}
    #[test] fn named_create(){let a=Operation::Create{name:"dev".into(),image:"python:3.12".into(),cpus:2,memory:512,network:"dev-net".into(),ip:"172.20.0.3".into(),ports:"8080:80".into(),volume:"cache:/cache".into(),start:true}.arguments().unwrap();assert!(a.windows(2).any(|p|p==["--network","dev-net"]));assert!(a.windows(2).any(|p|p==["--ip","172.20.0.3"]));}
    #[test] fn dangerous_flags_rejected(){assert!(Operation::Remove(Kind::Sandboxes,"--force".into()).arguments().is_err());}
    #[test] fn snapshot_group_removal(){assert_eq!(Operation::Remove(Kind::Snapshots,"backup".into()).arguments().unwrap(),strings(&["snap","rm","backup","--all"]));}
}
