use crate::runtime::{Kind,Runtime};
use serde_json::Value;
use std::{collections::{HashMap,VecDeque},time::Instant};
pub fn text(v:&Value,k:&str)->String{match &v[k] {Value::String(s)=>s.clone(),Value::Null=>"—".into(),x=>x.to_string()}}
pub fn num(v:&Value,k:&str)->Option<f64>{v[k].as_f64()}
pub fn display_bytes(n:Option<f64>)->String{
    let Some(n)=n else{return "—".into()};
    if n>=1024.*1024.*1024.{format!("{:.2} GB",n/(1024.*1024.*1024.))}
    else if n>=1024.*1024.{format!("{:.0} MB",n/(1024.*1024.))}
    else if n>=1024.{format!("{:.1} KB",n/1024.)}else{format!("{n:.0} B")}
}
pub fn display_rate(n:Option<f64>)->String{n.map(|n|format!("{}/s",display_bytes(Some(n)))).unwrap_or_else(||"—".into())}
pub fn status(v:&Value)->String {match v["status"].as_str().unwrap_or("").to_ascii_lowercase().as_str(){"running"=>"运行中","stopped"=>"已停止","paused"=>"已暂停","created"=>"已创建","starting"=>"启动中","stopping"=>"停止中","failed"|"error"=>"异常",_=>v["status"].as_str().unwrap_or("未知")}.into()}
pub fn uptime(n:Option<f64>)->String{n.map(|n|{let s=n.max(0.) as u64;format!("{}h {:02}m {:02}s",s/3600,s/60%60,s%60)}).unwrap_or_else(||"—".into())}
#[derive(Default,Clone)]
pub struct Catalog {pub rows:HashMap<Kind,Vec<Value>>,pub errors:HashMap<Kind,String>,pub networks:HashMap<String,Value>}
impl Catalog{
    pub fn fetch(rt:&Runtime)->Self{
        let mut c=Self::default();
        for k in Kind::ALL {match rt.list(k){Ok(rows)=>{c.rows.insert(k,rows);},Err(e)=>{c.errors.insert(k,e.to_string());}}}
        if let Some(nets)=c.rows.get(&Kind::Networks){for n in nets {if let Some(name)=n["name"].as_str(){if let Ok(v)=rt.inspect(Kind::Networks,name){c.networks.insert(name.into(),v);}}}} c
    }
    pub fn list(&self,k:Kind)->&[Value]{self.rows.get(&k).map(Vec::as_slice).unwrap_or(&[])}
    pub fn get(&self,k:Kind,name:&str)->Option<&Value>{self.list(k).iter().find(|r|r[k.key()].as_str()==Some(name))}
    pub fn membership(&self,name:&str)->Option<(String,String)>{
        self.networks.iter().find_map(|(net,detail)|detail["members"].as_array()?.iter().find(|m|m["name"].as_str()==Some(name)).map(|m|(net.clone(),text(m,"ip"))))
    }
}
#[derive(Clone,Default)] pub struct Reading {pub cpu:Option<f64>,pub memory:Option<f64>,pub limit:Option<f64>,pub disk:Option<f64>,pub network:Option<f64>}
#[derive(Default)] pub struct Metrics {pub current:HashMap<String,Value>,pub rates:HashMap<String,(Option<f64>,Option<f64>)>,pub history:HashMap<String,VecDeque<(Instant,Reading)>>,previous:HashMap<String,(Instant,Value)>}
impl Metrics{
    pub fn update(&mut self,rows:Vec<Value>){
        let now=Instant::now();let mut current=HashMap::new();let mut rates=HashMap::new();
        for row in rows {let Some(name)=row["name"].as_str().map(str::to_owned) else{continue};let rate=self.previous.get(&name).and_then(|(t,p)|{let dt=now.duration_since(*t).as_secs_f64();(dt>0.0).then_some((p,dt))});
            let delta=|keys:[&str;2]|->Option<f64>{let (p,dt)=rate?;let a=num(&row,keys[0])?+num(&row,keys[1])?;let b=num(p,keys[0])?+num(p,keys[1])?;(a>=b).then_some((a-b)/dt)};
            // Counters are cumulative. First sample and counter resets are unknown, not zero.
            let d=delta(["disk_read_bytes","disk_write_bytes"]);let n=delta(["net_rx_bytes","net_tx_bytes"]);
            let read=Reading{cpu:num(&row,"cpu_percent"),memory:num(&row,"memory_bytes"),limit:num(&row,"memory_limit_bytes"),disk:d,network:n};
            rates.insert(name.clone(),(d,n));self.previous.insert(name.clone(),(now,row.clone()));self.push(&name,read);current.insert(name,row);
        }
        self.previous.retain(|name,_|current.contains_key(name));self.current=current;self.rates=rates;
        let sum=self.total(); self.push("",sum);
    }
    fn push(&mut self,name:&str,r:Reading){let h=self.history.entry(name.into()).or_default();let now=Instant::now();h.push_back((now,r));while h.front().is_some_and(|(t,_)|now.duration_since(*t).as_secs()>60){h.pop_front();}}
    pub fn total(&self)->Reading {
        if self.current.is_empty(){return Reading::default()}
        let sum=|key:&str|{let values:Vec<_>=self.current.values().filter_map(|r|num(r,key)).collect();(!values.is_empty()).then(||values.iter().sum())};
        let rate=|index:usize|{let v:Vec<_>=self.rates.values().filter_map(|r|if index==0{r.0}else{r.1}).collect();(!v.is_empty()).then(||v.iter().sum())};
        Reading{cpu:sum("cpu_percent"),memory:sum("memory_bytes"),limit:sum("memory_limit_bytes"),disk:rate(0),network:rate(1)}
    }
    pub fn last(&self,name:&str)->Reading{
        if name.is_empty(){self.total()}else if let Some(v)=self.current.get(name){let(d,n)=self.rates.get(name).copied().unwrap_or_default();Reading{cpu:num(v,"cpu_percent"),memory:num(v,"memory_bytes"),limit:num(v,"memory_limit_bytes"),disk:d,network:n}}else{Reading::default()}
    }
}
#[cfg(test)] mod tests{
 use super::*;
 #[test]fn missing_is_unknown(){assert_eq!(display_bytes(None),"—");assert_eq!(Metrics::default().total().cpu,None);}
 #[test]fn actual_samples(){let mut m=Metrics::default();m.update(vec![serde_json::json!({"name":"a","cpu_percent":5.,"memory_bytes":1048576.,"disk_read_bytes":10,"disk_write_bytes":0,"net_rx_bytes":0,"net_tx_bytes":0})]);assert_eq!(m.total().cpu,Some(5.));assert_eq!(m.total().disk,None);assert_eq!(display_bytes(m.total().memory),"1 MB");}
}
