use crate::{runtime::{Runtime, Kind, Operation},model::{self,Catalog,Metrics,Reading,text,num,display_bytes,display_rate,status,uptime},terminal::Terminal};
use gpui::*;
use gpui::prelude::*;
use gpui_component::{input::{Input,InputEvent,InputState},Theme,ThemeMode};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc, time::Duration};

const TITLE:&str="容器桌面管理器";
#[derive(Clone,Copy,PartialEq,Eq)] enum Page{List(Kind),Performance,Events,Settings}
#[derive(Clone,Copy,PartialEq,Eq)] enum Tab{Overview,Terminal,Logs,Network,Config,Performance}
impl Tab {const ALL:[Self;6]=[Self::Overview,Self::Terminal,Self::Logs,Self::Network,Self::Config,Self::Performance];fn label(self)->&'static str{match self{Self::Overview=>"概览",Self::Terminal=>"终端",Self::Logs=>"日志",Self::Network=>"端口与网络",Self::Config=>"配置",Self::Performance=>"性能"}}}
#[derive(Clone)] struct Detail {kind:Kind,name:String,tab:Tab}
#[derive(Clone,Copy,PartialEq,Eq)] enum FormKind{Create,Pull,Volume,Network,Snapshot,Fork,Restore,Confirm,Actions}
struct Form{kind:FormKind,title:String,source:String,fields:Vec<(&'static str,&'static str,Entity<InputState>)>,confirm:Option<Operation>,start:bool}
#[derive(Clone)] enum Action{
 Page(Page),Open(Kind,String,Tab),Back,Tab(Tab),Refresh,Filter(&'static str),Sort(String),Theme,
 Form(FormKind,String),Confirm(String,Operation),Submit,Cancel,Run(Operation),Pick(usize,String),ToggleStart,
 TerminalConnect,TerminalSend,TerminalInterrupt,TerminalClose,Copy(String),Chart(usize),Interval(u64)
}
#[derive(Clone,Copy)]struct Palette{bg:Hsla,surface:Hsla,ink:Hsla,muted:Hsla,line:Hsla,hover:Hsla,selected:Hsla,accent:Hsla,good:Hsla,red:Hsla,amber:Hsla}
impl Palette{fn new(dark:bool)->Self{
    let c=|a,b|Hsla::from(rgb(if dark{b}else{a}));
    Self{bg:c(0xeff1f5,0x1c2028),surface:c(0xffffff,0x252a33),ink:c(0x22282f,0xe7ebf2),muted:c(0x77818e,0xa3adbc),line:c(0xe2e6eb,0x373e49),hover:c(0xf2f5fa,0x303641),selected:c(0xe7effe,0x303f59),accent:c(0x346dce,0x8ab5ff),good:c(0x298c64,0x70c99c),red:c(0xc75c60,0xf08b8e),amber:c(0xad782d,0xe8b86b)}
}}
struct Desktop{
 runtime:Runtime,catalog:Catalog,metrics:Metrics,metric_error:Option<String>,page:Page,detail:Option<Detail>,detail_value:Option<Value>,detail_error:Option<String>,logs:String,events:Vec<Value>,event_error:Option<String>,search:Entity<InputState>,query:String,queries:HashMap<Kind,String>,filter:&'static str,sort:String,ascending:bool,dark:bool,form:Option<Form>,notice:Option<String>,busy:bool,loading:bool,detail_seq:u64,interval:u64,chart:usize,terminal:Option<Terminal>,terminal_input:Entity<InputState>,terminal_text:String, _subscriptions:Vec<Subscription>
}
pub fn run()->anyhow::Result<()> {
    let platform=gpui_platform_windows::WindowsPlatform::new(false).map_err(|e|anyhow::anyhow!("{e}"))?;
    Application::with_platform(Rc::new(platform)).with_assets(gpui_kit_assets::Assets).run(|cx|{
        gpui_component::init(cx);
        let options=WindowOptions{
            window_bounds:Some(WindowBounds::centered(None,size(px(1320.),px(860.)),cx)),
            window_min_size:Some(size(px(980.),px(650.))),
            titlebar:Some(TitlebarOptions{title:Some(TITLE.into()),appears_transparent:true,..Default::default()}),
            app_id:Some("microsandbox.desktop".into()),..Default::default()
        };
        let opening=cx.open_window(options,|window,cx|{
            let view=cx.new(|cx|Desktop::new(window,cx));
            cx.new(|cx|gpui_base::Root::new(view,window,cx))
        });
        cx.spawn(async move|cx|{if let Err(e)=opening.await{eprintln!("窗口创建失败：{e}");let _=cx.update(|cx|cx.quit());}}).detach();
    });
    Ok(())
}
impl Desktop{
 fn new(window:&mut Window,cx:&mut Context<Self>)->Self{
    let search=cx.new(|cx|InputState::new(window,cx));
    let terminal_input=cx.new(|cx|InputState::new(window,cx));
    let sub=cx.subscribe_in(&search,window,|this,input,event,_,cx|{
        if matches!(event,InputEvent::Change){this.query=input.read(cx).value().to_string();cx.notify();}
    });
    let termsub=cx.subscribe_in(&terminal_input,window,|this,_,event,window,cx|{
        if matches!(event,InputEvent::PressEnter{..}){this.act(Action::TerminalSend,window,cx);}
    });
    let mut this=Self{runtime:Runtime::discover(),catalog:Catalog::default(),metrics:Metrics::default(),metric_error:None,page:Page::List(Kind::Sandboxes),detail:None,detail_value:None,detail_error:None,logs:String::new(),events:vec![],event_error:None,search,query:String::new(),queries:HashMap::new(),filter:"all",sort:"name".into(),ascending:true,dark:false,form:None,notice:None,busy:false,loading:false,detail_seq:0,interval:2,chart:0,terminal:None,terminal_input,terminal_text:String::new(),_subscriptions:vec![sub,termsub]};
    this.refresh(cx);
    let runtime=this.runtime.clone();
    cx.spawn(async move|weak,cx|{
        loop {
            let rt=runtime.clone();
            let result=cx.background_executor().spawn(async move{rt.metrics()}).await;
            let interval=match weak.update(cx,|this,cx|{
                match result{Ok(rows)=>{this.metrics.update(rows);this.metric_error=None},Err(e)=>this.metric_error=Some(e.to_string())}
                cx.notify();this.interval
            }){Ok(n)=>n,Err(_)=>break};
            cx.background_executor().timer(Duration::from_secs(interval)).await;
        }
    }).detach();
    cx.spawn(async move|weak,cx|{
        loop{
            cx.background_executor().timer(Duration::from_secs(6)).await;
            if weak.update(cx,|this,cx|{if !this.busy{this.refresh(cx)}}).is_err(){break}
        }
    }).detach();
    cx.spawn(async move|weak,cx|{
        loop{
            cx.background_executor().timer(Duration::from_millis(120)).await;
            if weak.update(cx,|this,cx|{
                if let Some(term)=&mut this.terminal{
                    let mut output=term.contents();
                    if term.ended(){output.push_str("\n[终端会话已结束]");this.terminal=None}
                    if this.terminal_text!=output{this.terminal_text=output;cx.notify();}
                }
            }).is_err(){break}
        }
    }).detach();
    this
 }
 fn refresh(&mut self,cx:&mut Context<Self>){
    if self.loading{return}
    self.loading=true;let rt=self.runtime.clone();
    let task=cx.background_executor().spawn(async move{Catalog::fetch(&rt)});
    cx.spawn(async move|weak,cx|{let catalog=task.await;let _=weak.update(cx,|this,cx|{
        this.catalog=catalog;this.loading=false;cx.notify();
    });}).detach();
 }
 fn fetch_detail(&mut self,cx:&mut Context<Self>){
    let Some(d)=self.detail.clone()else{return};
    self.detail_seq+=1;let seq=self.detail_seq;self.detail_error=None;
    let rt=self.runtime.clone();let task=cx.background_executor().spawn(async move{
        let detail=rt.inspect(d.kind,&d.name);
        let logs=if d.kind==Kind::Sandboxes&&d.tab==Tab::Logs{Some(rt.logs(&d.name))}else{None};
        (detail,logs)
    });
    cx.spawn(async move|weak,cx|{let (detail,logs)=task.await;let _=weak.update(cx,|this,cx|{
        if this.detail_seq!=seq{return}
        match detail{Ok(v)=>this.detail_value=Some(v),Err(e)=>this.detail_error=Some(e.to_string())}
        if let Some(v)=logs{match v{Ok(s)=>this.logs=s,Err(e)=>this.detail_error=Some(e.to_string())}}
        cx.notify();
    });}).detach();
 }
 fn fetch_events(&mut self,cx:&mut Context<Self>){
    let rt=self.runtime.clone();let task=cx.background_executor().spawn(async move{rt.events()});
    cx.spawn(async move|weak,cx|{let r=task.await;let _=weak.update(cx,|this,cx|{match r{Ok(v)=>{this.events=v;this.event_error=None},Err(e)=>this.event_error=Some(e.to_string())}cx.notify();});}).detach();
 }
 fn perform(&mut self,op:Operation,cx:&mut Context<Self>){
    if self.busy{return}
    if let Err(e)=op.arguments(){self.notice=Some(e.to_string());cx.notify();return}
    self.busy=true;self.notice=Some("正在执行操作…".into());self.form=None;
    let rt=self.runtime.clone();let deleting=matches!(op,Operation::Remove(_, _));
    let task=cx.background_executor().spawn(async move{rt.perform(op)});
    cx.spawn(async move|weak,cx|{let r=task.await;let _=weak.update(cx,|this,cx|{
        this.busy=false;match r{
            Ok(s)=>{this.notice=Some(if s.trim().is_empty(){"操作成功".into()}else{format!("操作成功 · {}",s.trim().lines().last().unwrap_or(""))});
                if deleting{this.detail=None;this.terminal=None;}this.refresh(cx);this.fetch_detail(cx);
            },Err(e)=>this.notice=Some(format!("操作失败：{e:#}"))
        }cx.notify();
    });}).detach();
 }
 fn set_page(&mut self,page:Page,window:&mut Window,cx:&mut Context<Self>){
    if let Page::List(k)=self.page{self.queries.insert(k,self.query.clone());}
    self.page=page;self.detail=None;self.detail_seq+=1;self.terminal=None;self.form=None;self.sort="name".into();self.filter="all";
    self.query=if let Page::List(k)=page{self.queries.get(&k).cloned().unwrap_or_default()}else{String::new()};
    self.search.update(cx,|input,cx|input.set_value(self.query.clone(),window,cx));
    if page==Page::Events{self.fetch_events(cx);}
 }
 fn connect_terminal(&mut self,cx:&mut Context<Self>){
    let Some(d)=self.detail.clone()else{return};
    if d.kind!=Kind::Sandboxes||self.terminal.is_some(){return}
    let Some(row)=self.catalog.get(Kind::Sandboxes,&d.name)else{return};
    if !text(row,"status").eq_ignore_ascii_case("running"){self.notice=Some("请先启动沙箱".into());return}
    let msb=self.runtime.path().to_path_buf();let name=d.name.clone();self.terminal_text="正在连接…".into();
    let task=cx.background_executor().spawn(async move{Terminal::open(&msb,&name)});
    cx.spawn(async move |weak,cx|{let r=task.await;let _=weak.update(cx,|this,cx|{
        if !this.detail.as_ref().is_some_and(|x|x.name==d.name&&x.tab==Tab::Terminal){return}
        match r{Ok(t)=>{this.terminal=Some(t);this.terminal_text.clear()},Err(e)=>this.terminal_text=format!("连接失败：{e:#}")}cx.notify();
    });}).detach();
 }
 fn act(&mut self,a:Action,window:&mut Window,cx:&mut Context<Self>){
    match a{
        Action::Page(p)=>self.set_page(p,window,cx),
        Action::Open(k,n,tab)=>{self.form=None;
            if self.page!=Page::List(k){self.set_page(Page::List(k),window,cx);}self.terminal=None;self.detail=Some(Detail{kind:k,name:n,tab});self.detail_value=None;self.detail_error=None;self.logs.clear();self.terminal_text.clear();self.fetch_detail(cx);
            if tab==Tab::Terminal{self.connect_terminal(cx)}
        }
        Action::Back=>{self.detail=None;self.detail_seq+=1;self.terminal=None;self.detail_value=None;self.form=None;}
        Action::Tab(t)=>{if let Some(d)=&mut self.detail{d.tab=t;}if t==Tab::Terminal{self.connect_terminal(cx);}else{self.fetch_detail(cx)}}
        Action::Refresh=>{self.refresh(cx);self.fetch_detail(cx);if self.page==Page::Events{self.fetch_events(cx)}}
        Action::Filter(f)=>self.filter=f,
        Action::Sort(s)=>{if self.sort==s{self.ascending=!self.ascending}else{self.sort=s;self.ascending=true}},
        Action::Theme=>{self.dark=!self.dark;Theme::change(if self.dark{ThemeMode::Dark}else{ThemeMode::Light},Some(window),cx);}
        Action::Form(k,n)=>self.open_form(k,n,window,cx),
        Action::Confirm(title,op)=>self.form=Some(Form{kind:FormKind::Confirm,title,source:String::new(),fields:vec![],confirm:Some(op),start:true}),
        Action::Submit=>self.submit(cx),
        Action::Cancel=>self.form=None,
        Action::Run(op)=>self.perform(op,cx),
        Action::Pick(i,value)=>{if let Some(f)=&self.form{if let Some((_,_,field))=f.fields.get(i){field.update(cx,|s,cx|s.set_value(value,window,cx));}}},
        Action::ToggleStart=>{if let Some(f)=&mut self.form{f.start=!f.start;}}
        Action::TerminalConnect=>self.connect_terminal(cx),
        Action::TerminalClose=>{self.terminal=None;self.terminal_text.push_str("\n[会话已关闭]")},
        Action::TerminalInterrupt=>{if let Some(t)=&mut self.terminal{if let Err(e)=t.send("\x03"){self.notice=Some(e.to_string());}}},
        Action::TerminalSend=>{
            let value=self.terminal_input.read(cx).value().to_string();
            if let Some(t)=&mut self.terminal{if let Err(e)=t.send(&format!("{value}\r")){self.notice=Some(e.to_string());}}
            self.terminal_input.update(cx,|input,cx|input.set_value("",window,cx));
        }
        Action::Copy(s)=>{cx.write_to_clipboard(ClipboardItem::new_string(s));self.notice=Some("已复制".into())}
        Action::Chart(i)=>self.chart=i,Action::Interval(n)=>self.interval=n,
    }
    cx.notify()
 }
 fn open_form(&mut self,kind:FormKind,source:String,window:&mut Window,cx:&mut Context<Self>){
    let title=match kind{FormKind::Create=>"创建沙箱",FormKind::Pull=>"拉取镜像",FormKind::Volume=>"创建存储卷",FormKind::Network=>"创建网络",FormKind::Snapshot=>"创建快照",FormKind::Fork=>"Fork 沙箱",FormKind::Restore=>"恢复为沙箱",FormKind::Actions=>"沙箱操作",FormKind::Confirm=>"确认操作"};
    let image=self.catalog.list(Kind::Images).first().map(|v|text(v,"reference")).unwrap_or_else(||"ubuntu:24.04".into());
    let first_sandbox=self.catalog.list(Kind::Sandboxes).first().map(|v|text(v,"name")).unwrap_or_default();
    let source_is_network=self.catalog.get(Kind::Networks,&source).is_some();
    let source_is_image=self.catalog.get(Kind::Images,&source).is_some();
    let spec:Vec<(&'static str,&'static str,String)>=match kind{
        FormKind::Create=>vec![("name","沙箱名称","my-sandbox".into()),("image","镜像",if source_is_image{source.clone()}else{image}),("cpu","CPU 核心数","2".into()),("mem","内存（MB）","1024".into()),("network","网络",if source_is_network{source.clone()}else{"默认隔离".into()}),("ip","静态 IPv4（可选）",String::new()),("ports","端口映射（可选，host:guest）",String::new()),("volume","命名卷挂载（可选，name:/path）",String::new())],
        FormKind::Pull=>vec![("image","镜像名称与标签","ubuntu:24.04".into())],
        FormKind::Volume=>vec![("name","卷名称","workspace-data".into()),("kind","类型","dir".into()),("size","磁盘卷容量（例如 1G）",String::new())],
        FormKind::Network=>vec![("name","网络名称","dev-net".into()),("subnet","IPv4 私有 /24 子网（空则自动分配）",String::new())],
        FormKind::Snapshot=>vec![("name","快照组名称","sandbox-checkpoint".into()),("source","源沙箱",if source.is_empty(){first_sandbox}else{source.clone()}),("type","快照类型","Disk".into())],
        FormKind::Fork|FormKind::Restore=>vec![("name","新沙箱名称",format!("{source}-copy"))],
        _=>vec![]
    };
    let fields=spec.into_iter().map(|(k,label,val)|{let input=cx.new(|cx|{let mut s=InputState::new(window,cx);s.set_value(val,window,cx);s});(k,label,input)}).collect();
    self.form=Some(Form{kind,title:title.into(),source,fields,confirm:None,start:true});
 }
 fn submit(&mut self,cx:&mut Context<Self>){
    let Some(f)=&self.form else{return};
    let values=f.fields.iter().map(|(key,_,input)|(*key,input.read(cx).value().to_string())).collect::<HashMap<_,_>>();
    let v=|key:&str|values.get(key).cloned().unwrap_or_default();
    let op=match f.kind{
        FormKind::Create=>{let Ok(cpus)=v("cpu").parse::<u8>()else{self.notice=Some("CPU 核心数无效".into());return};let Ok(memory)=v("mem").parse::<u32>()else{self.notice=Some("内存配额无效".into());return};Operation::Create{name:v("name"),image:v("image"),cpus,memory,network:v("network"),ip:v("ip"),ports:v("ports"),volume:v("volume"),start:f.start}},
        FormKind::Pull=>Operation::Pull(v("image")),
        FormKind::Volume=>Operation::Volume{name:v("name"),kind:v("kind"),size:v("size")},
        FormKind::Network=>Operation::Network{name:v("name"),subnet:v("subnet")},
        FormKind::Snapshot=>Operation::Snapshot{source:v("source"),name:v("name"),full:v("type")=="Full"},
        FormKind::Fork=>Operation::Fork{source:f.source.clone(),name:v("name")},
        FormKind::Restore=>Operation::Restore{source:f.source.clone(),name:v("name")},
        FormKind::Confirm=>{let Some(op)=f.confirm.clone()else{return};op},
        FormKind::Actions=>return
    };
    self.perform(op,cx)
 }
}
fn line(p:Palette)->Div{div().h(px(1.)).w_full().bg(p.line)}
fn fill()->Div{div().flex_1()}
fn label(s:impl Into<SharedString>,p:Palette)->Div{div().text_size(px(12.)).text_color(p.muted).child(s.into())}
fn title(s:impl Into<SharedString>)->Div{div().text_size(px(26.)).font_weight(FontWeight::SEMIBOLD).child(s.into())}
fn section(s:impl Into<SharedString>)->Div{div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(s.into())}
fn panel(p:Palette)->Div{div().flex().flex_col().bg(p.surface).border_1().border_color(p.line).rounded(px(8.)).overflow_hidden()}
fn badge_status(s:&Value,p:Palette)->Div{
    let raw=text(s,"status").to_ascii_lowercase();let color=match raw.as_str(){"running"=>p.good,"paused"=>p.amber,"error"|"failed"=>p.red,_=>p.muted};
    div().flex().items_center().gap(px(6.)).text_size(px(13.)).text_color(color).child(div().size(px(7.)).rounded_full().bg(color)).child(status(s))
}
fn color(i:usize)->Hsla{rgb([0x359ebd,0x9578dc,0xd59b45,0x39a77a][i]).into()}
fn val(read:&Reading,i:usize)->Option<f64>{match i{0=>read.cpu,1=>read.memory,2=>read.disk,_=>read.network}}
fn value(read:&Reading,i:usize)->String{match i{0=>read.cpu.map(|v|format!("{v:.1}%")).unwrap_or_else(||"—".into()),1=>display_bytes(read.memory),2=>display_rate(read.disk),_=>display_rate(read.network)}}
fn metric_name(i:usize)->&'static str{["CPU 使用率","内存使用量","磁盘 I/O","网络 I/O"][i]}
fn spark(samples:Vec<Option<f64>>,height:f32,ink:Hsla,grid:Hsla)->impl IntoElement{
    canvas(|_,_,_|(),move|bounds,_,window,_|{
        let w=bounds.size.width;let h=bounds.size.height;
        for i in 1..=3{let y=bounds.origin.y+h*(i as f32/4.);let mut b=PathBuilder::stroke(px(0.7));b.move_to(point(bounds.origin.x,y));b.line_to(point(bounds.origin.x+w,y));if let Ok(path)=b.build(){window.paint_path(path,grid)}}
        let max=samples.iter().filter_map(|v|*v).fold(1.0_f64,f64::max)*1.12;
        let count=samples.len().max(2);
        let mut b=PathBuilder::stroke(px(1.65));let mut drawing=false;
        for(i,sample)in samples.iter().enumerate(){
            let Some(v)=sample else{drawing=false;continue};
            let x=bounds.origin.x+w*(i as f32/(count-1) as f32);let y=bounds.origin.y+h*(1.-(*v/max).clamp(0.,1.) as f32);
            if drawing{b.line_to(point(x,y))}else{b.move_to(point(x,y));drawing=true}
        }
        if let Ok(path)=b.build(){window.paint_path(path,ink)}
    }).h(px(height)).w_full()
}
fn logo()->impl IntoElement{
    div().size(px(30.)).rounded(px(8.)).bg(rgb(0x346dce)).flex().items_center().justify_center()
    .child(canvas(|_,_,_|(),|bounds,_,window,_|{
        let faces:[(&[(f32,f32)],u32);3]=[(&[(0.5,0.02),(0.96,0.28),(0.5,0.55),(0.04,0.28)],0xecf6ff),(&[(0.04,0.33),(0.47,0.58),(0.47,0.98),(0.04,0.73)],0xc0e0ff),(&[(0.53,0.58),(0.96,0.33),(0.96,0.73),(0.53,0.98)],0x84b8ff)];
        for (face,col)in faces{let mut b=PathBuilder::fill();for(i,(x,y))in face.iter().enumerate(){let pt=point(bounds.origin.x+bounds.size.width* *x,bounds.origin.y+bounds.size.height* *y);if i==0{b.move_to(pt)}else{b.line_to(pt)}}b.close();if let Ok(path)=b.build(){window.paint_path(path,rgb(col));}}
    }).size(px(19.)))
}

#[derive(Clone,Copy)]
enum Glyph { Cube, Layers, Database, Network, Snapshot, Activity, Logs, Settings, Minimize, Maximize, Restore, Close }

fn resource_glyph(kind:Kind)->Glyph {
    match kind {
        Kind::Sandboxes=>Glyph::Cube, Kind::Images=>Glyph::Layers,
        Kind::Volumes=>Glyph::Database, Kind::Networks=>Glyph::Network,
        Kind::Snapshots=>Glyph::Snapshot,
    }
}
fn page_glyph(page:Page)->Glyph {
    match page {
        Page::List(kind)=>resource_glyph(kind), Page::Performance=>Glyph::Activity,
        Page::Events=>Glyph::Logs, Page::Settings=>Glyph::Settings,
    }
}
// One 24-unit native vector grid; no font-dependent Unicode glyphs or image assets.
// The same strokes are used in the sidebar, resource rows, and detail header.
fn glyph(icon:Glyph, size:f32, ink:Hsla)->impl IntoElement {
    canvas(|_,_,_|(),move|bounds,_,window,_|{
        let strokes: &[&[(f32,f32)]]=match icon {
            Glyph::Cube=>&[
                &[(12.,2.8),(21.,7.8),(21.,16.2),(12.,21.2),(3.,16.2),(3.,7.8),(12.,2.8)],
                &[(3.,7.8),(12.,12.8),(21.,7.8)], &[(12.,12.8),(12.,21.2)],
            ],
            Glyph::Layers=>&[
                &[(12.,3.),(21.,8.),(12.,13.),(3.,8.),(12.,3.)],
                &[(3.,12.),(12.,17.),(21.,12.)], &[(3.,16.),(12.,21.),(21.,16.)],
            ],
            Glyph::Database=>&[
                &[(4.,6.5),(4.8,4.8),(7.5,3.6),(12.,3.2),(16.5,3.6),(19.2,4.8),(20.,6.5),(19.2,8.2),(16.5,9.4),(12.,9.8),(7.5,9.4),(4.8,8.2),(4.,6.5)],
                &[(4.,6.5),(4.,17.5),(4.8,19.2),(7.5,20.4),(12.,20.8),(16.5,20.4),(19.2,19.2),(20.,17.5),(20.,6.5)],
                &[(4.,12.),(4.8,13.6),(7.5,14.8),(12.,15.2),(16.5,14.8),(19.2,13.6),(20.,12.)],
            ],
            Glyph::Network=>&[
                &[(9.,3.),(15.,3.),(15.,9.),(9.,9.),(9.,3.)],
                &[(3.,15.),(9.,15.),(9.,21.),(3.,21.),(3.,15.)],
                &[(15.,15.),(21.,15.),(21.,21.),(15.,21.),(15.,15.)],
                &[(12.,9.),(12.,12.),(6.,12.),(6.,15.)], &[(12.,12.),(18.,12.),(18.,15.)],
            ],
            Glyph::Snapshot=>&[
                &[(12.,3.),(16.5,4.2),(19.8,7.5),(21.,12.),(19.8,16.5),(16.5,19.8),(12.,21.),(7.5,19.8),(4.2,16.5),(3.,12.),(4.2,7.5),(7.5,4.2),(12.,3.)],
                &[(12.,6.6),(12.,12.),(16.3,14.2)],
            ],
            Glyph::Activity=>&[&[(3.,12.),(7.,12.),(10.,5.),(14.,19.),(17.,12.),(21.,12.)]],
            Glyph::Logs=>&[
                &[(5.,3.),(19.,3.),(19.,21.),(5.,21.),(5.,3.)],
                &[(8.,8.),(16.,8.)], &[(8.,12.),(16.,12.)], &[(8.,16.),(13.,16.)],
            ],
            Glyph::Settings=>&[
                &[(10.,3.),(14.,3.),(14.6,5.8),(16.6,7.),(19.4,6.1),(21.4,9.5),(19.3,11.4),(19.3,13.2),(21.4,15.1),(19.4,18.5),(16.6,17.6),(14.6,18.8),(14.,21.),(10.,21.),(9.4,18.8),(7.4,17.6),(4.6,18.5),(2.6,15.1),(4.7,13.2),(4.7,11.4),(2.6,9.5),(4.6,6.1),(7.4,7.),(9.4,5.8),(10.,3.)],
                &[(12.,9.),(14.1,9.9),(15.,12.),(14.1,14.1),(12.,15.),(9.9,14.1),(9.,12.),(9.9,9.9),(12.,9.)],
            ],
            Glyph::Minimize=>&[&[(4.,12.),(20.,12.)]],
            Glyph::Maximize=>&[&[(5.,5.),(19.,5.),(19.,19.),(5.,19.),(5.,5.)]],
            Glyph::Restore=>&[&[(4.,8.),(16.,8.),(16.,20.),(4.,20.),(4.,8.)],&[(8.,8.),(8.,4.),(20.,4.),(20.,16.),(16.,16.)]],
            Glyph::Close=>&[&[(5.,5.),(19.,19.)],&[(19.,5.),(5.,19.)]],
        };
        let stroke=if matches!(icon,Glyph::Minimize|Glyph::Maximize|Glyph::Restore|Glyph::Close){1.1}else{1.6};
        let mut path=PathBuilder::stroke(px(stroke));
        for line in strokes {
            for (i,(x,y)) in line.iter().enumerate() {
                let point=point(bounds.origin.x+bounds.size.width*(*x/24.),bounds.origin.y+bounds.size.height*(*y/24.));
                if i==0 {path.move_to(point)} else {path.line_to(point)}
            }
        }
        if let Ok(path)=path.build(){window.paint_path(path,ink);}
    }).size(px(size))
}

fn caption_button(icon:Glyph, area:WindowControlArea, p:Palette)->impl IntoElement{
    let close=matches!(icon,Glyph::Close);
    div().w(px(46.)).h_full().flex_shrink_0().flex().items_center().justify_center()
        .window_control_area(area)
        .hover(move|s|s.bg(if close{p.red.opacity(0.16)}else{p.line}))
        .child(glyph(icon,15.,p.ink))
}

impl Desktop{
 fn button(&self,id:impl Into<SharedString>,label:impl Into<SharedString>,action:Action,primary:bool,p:Palette,cx:&mut Context<Self>)->AnyElement{
    let id:SharedString=id.into();
    div().id(id).h(px(33.)).flex().items_center().justify_center().px(px(11.)).gap(px(6.)).rounded(px(6.))
      .border_1().border_color(if primary{p.accent}else{p.line}).bg(if primary{p.accent}else{p.surface})
      .text_size(px(13.)).text_color(if primary{white()}else{p.ink}).cursor_pointer()
      .hover(move|s|s.bg(if primary{p.accent.opacity(0.85)}else{p.hover}))
      .child(label.into()).on_click(cx.listener(move|this,_,window,cx|{cx.stop_propagation();this.act(action.clone(),window,cx)})).into_any_element()
 }
 fn side_nav(&self,p:Palette,cx:&mut Context<Self>)->Div {
    let mut nav=div().w(px(213.)).flex_shrink_0().flex().flex_col().gap(px(3.)).p(px(12.)).bg(p.bg).border_r_1().border_color(p.line).child(label("资源管理",p).px(px(10.)).py(px(7.)));
    for (i,k) in Kind::ALL.into_iter().enumerate(){
        nav=nav.child(self.nav_item(format!("nav-{i}"),k.label(),Some(self.catalog.list(k).len()),Page::List(k),p,cx));
    }
    nav.child(label("运行与诊断",p).px(px(10.)).mt(px(18.)).mb(px(5.)))
      .child(self.nav_item("nav-perf","性能监控",None,Page::Performance,p,cx))
      .child(self.nav_item("nav-events","事件日志",None,Page::Events,p,cx))
      .child(fill()).child(self.nav_item("nav-settings","设置",None,Page::Settings,p,cx))
 }
 fn nav_item(&self,id:impl Into<SharedString>,title:&str,count:Option<usize>,page:Page,p:Palette,cx:&mut Context<Self>)->AnyElement{
    let active=self.page==page;let col=if active{p.accent}else{p.ink};
    div().id(Into::<SharedString>::into(id)).h(px(40.)).flex().items_center().gap(px(11.)).px(px(8.)).rounded(px(6.)).cursor_pointer().bg(if active{p.selected}else{p.bg}).hover(move|s|s.bg(p.hover))
    .child(div().w(px(3.)).h(px(23.)).rounded(px(3.)).bg(if active{p.accent}else{p.bg}))
    .child(div().w(px(20.)).flex_shrink_0().flex().items_center().justify_center().child(glyph(page_glyph(page),19.,if active{p.accent}else{p.muted})))
    .child(div().text_color(col).child(title.to_owned())).child(fill())
    .when_some(count,|d,n|d.child(label(n.to_string(),p)))
    .on_click(cx.listener(move|this,_,window,cx|this.act(Action::Page(page),window,cx))).into_any_element()
 }
 fn head(&self,t:&str,desc:String,action:Option<(&str,Action)>,p:Palette,cx:&mut Context<Self>)->Div{
    div().flex().items_center().gap(px(14.)).child(div().flex().flex_col().gap(px(4.)).child(title(t.to_owned())).child(label(desc,p))).child(fill())
     .child(self.button("refresh","↻ 刷新",Action::Refresh,false,p,cx))
     .when_some(action,|d,(l,a)|d.child(self.button("primary-action",l.to_owned(),a,true,p,cx)))
 }
 fn metrics_strip(&self,name:&str,height:f32,p:Palette)->Div{
    let reading=self.metrics.last(name);let history=self.metrics.history.get(name);
    let mut row=panel(p).flex_row().w_full();
    for i in 0..4{
        let values=history.map(|r|r.iter().map(|(_,r)|val(r,i)).collect()).unwrap_or_default();
        let foot=match i{0=>"采样：沙箱 CPU".into(),1=>format!("配额合计 {}",display_bytes(reading.limit)),2=>"读取 + 写入".into(),_=>"接收 + 发送".into()};
        row=row.child(div().flex_1().min_w(px(140.)).p(px(15.)).flex().flex_col().gap(px(7.)).when(i<3,|d|d.border_r_1().border_color(p.line))
          .child(div().flex().items_center().child(label(metric_name(i),p)).child(fill()).child(div().size(px(6.)).rounded_full().bg(color(i))))
          .child(div().text_size(px(26.)).font_weight(FontWeight::SEMIBOLD).child(value(&reading,i)))
          .child(spark(values,height,color(i),p.line))
          .child(div().flex().child(label(foot,p)).child(fill()).child(label("60 秒",p))));
    }row
 }
 fn search_box(&self,p:Palette)->Div{
    div().w(px(272.)).flex().items_center().gap(px(6.)).child(label("⌕ 搜索",p)).child(div().flex_1().child(Input::new(&self.search).text_size(px(13.))))
 }
 fn resource_list(&self,k:Kind,p:Palette,cx:&mut Context<Self>)->Div{
    let rows=self.catalog.list(k);
    let (desc,action)=match k{
      Kind::Sandboxes=>(format!("管理 MicroVM 实例 · {} 个运行中 / {} 个实例",rows.iter().filter(|v|text(v,"status").eq_ignore_ascii_case("running")).count(),rows.len()),("＋ 创建沙箱",Action::Form(FormKind::Create,String::new()))),
      Kind::Images=>(format!("{} 个缓存镜像 · OCI 镜像仓库",rows.len()),("↓ 拉取镜像",Action::Form(FormKind::Pull,String::new()))),
      Kind::Volumes=>(format!("{} 个持久化存储卷",rows.len()),("＋ 创建存储卷",Action::Form(FormKind::Volume,String::new()))),
      Kind::Networks=>("管理命名 IPv4 虚拟网络 · dev-network".into(),("＋ 创建网络",Action::Form(FormKind::Network,String::new()))),
      Kind::Snapshots=>("保存沙箱状态，从快照启动独立实例".into(),("＋ 创建快照",Action::Form(FormKind::Snapshot,String::new())))
    };
    let mut body=div().flex().flex_col().gap(px(18.)).child(self.head(k.label(),desc,Some(action),p,cx));
    if k==Kind::Sandboxes{body=body.child(self.metrics_strip("",46.,p)).child(section("沙箱列表"));
      if let Some(err)=&self.metric_error{body=body.child(label(format!("指标不可用：{err}"),p));}
    }
    if let Some(err)=self.catalog.errors.get(&k){body=body.child(div().p(px(12.)).border_1().border_color(p.line).rounded(px(6.)).text_color(p.red).child(err.clone()));}
    if k==Kind::Networks{body=body.child(label("开发预览 · 同一命名私有 /24 网络内的沙箱可直接互通。",p))}
    let mut tools=div().flex().items_center().gap(px(5.));
    if k==Kind::Sandboxes{for (f,l) in [("all","全部"),("running","运行中"),("stopped","已停止"),("paused","暂停")]{let count=rows.iter().filter(|v|f=="all"||text(v,"status").eq_ignore_ascii_case(f)).count();tools=tools.child(self.button(format!("filter-{f}"),format!("{l} {count}"),Action::Filter(f),self.filter==f,p,cx));}}
    body.child(tools.child(fill()).child(self.search_box(p))).child(self.table(k,p,cx))
 }
 fn columns(k:Kind)->Vec<(&'static str,&'static str,f32)>{
    match k{
      Kind::Sandboxes=>vec![("name","名称",2.1),("status","状态",1.0),("image","镜像",1.6),("cpu","CPU",0.8),("mem","内存",0.9),("network","网络",1.),("uptime","运行时间",1.2)],
      Kind::Images=>vec![("reference","镜像 / 标签",2.2),("digest","镜像 ID",1.8),("size_bytes","大小",0.9),("created_at","拉取时间",1.4),("used","使用情况",1.)],
      Kind::Volumes=>vec![("name","名称",2.),("kind","类型",1.),("used_bytes","占用大小",1.),("capacity_bytes","容量",1.),("created_at","创建时间",1.5)],
      Kind::Networks=>vec![("name","网络名称",2.),("subnet","子网",1.6),("gateway","网关",1.5),("members","活动端点",1.)],
      Kind::Snapshots=>vec![("name","快照名称",2.),("head","当前 checkpoint",2.),("count","检查点数量",1.)],
    }
 }
 fn cell_text(&self,k:Kind,v:&Value,key:&str)->String{
    let name=text(v,k.key());let metric=self.metrics.current.get(&name);
    match key{
       "cpu"=>metric.and_then(|m|num(m,"cpu_percent")).map(|n|format!("{n:.1}%")).unwrap_or("—".into()),
       "mem"=>display_bytes(metric.and_then(|m|num(m,"memory_bytes"))),
       "network"=>self.catalog.membership(&name).map(|(net,_)|net).unwrap_or("—".into()),
       "uptime"=>uptime(metric.and_then(|m|num(m,"uptime_secs"))),
       "used"=>format!("{} 个沙箱",self.catalog.list(Kind::Sandboxes).iter().filter(|r|text(r,"image")==name).count()),
       "members"=>self.catalog.networks.get(&name).and_then(|n|n["members"].as_array()).map(|m|m.len().to_string()).unwrap_or("—".into()),
       "size_bytes"|"used_bytes"|"capacity_bytes"=>display_bytes(num(v,key)),
       "digest"=>{let s=text(v,key);s.chars().take(20).collect::<String>()},
       _=>text(v,key)
    }
 }
 fn table(&self,k:Kind,p:Palette,cx:&mut Context<Self>)->Div{
    let cols=Self::columns(k);
    let mut header=div().h(px(38.)).flex().items_center().px(px(12.)).bg(p.bg).text_size(px(12.)).text_color(p.muted).gap(px(10.));
    for (key,title,w)in &cols{let key=key.to_string();let label=if self.sort==key{format!("{title} {}",if self.ascending{"↑"}else{"↓"})}else{title.to_string()};
       let key2=key.clone();
       header=header.child(div().id(SharedString::from(format!("sort-{key}"))).flex_1().min_w(px(*w*50.)).cursor_pointer().child(label).on_click(cx.listener(move|this,_,window,cx|this.act(Action::Sort(key2.clone()),window,cx))));
    }
    header=header.child(div().w(px(142.)).child("操作"));
    let query=self.query.to_lowercase();let mut rows=self.catalog.list(k).iter().filter(|v|(k!=Kind::Sandboxes||self.filter=="all"||text(v,"status").eq_ignore_ascii_case(self.filter))&&(query.is_empty()||v.to_string().to_lowercase().contains(&query))).collect::<Vec<_>>();
    rows.sort_by(|a,b|{let cmp=match self.sort.as_str(){
        "cpu"|"mem"=>{let key=if self.sort=="cpu"{"cpu_percent"}else{"memory_bytes"};let n=|v:&Value|self.metrics.current.get(&text(v,k.key())).and_then(|m|num(m,key)).unwrap_or(-1.);n(a).total_cmp(&n(b))},
        "size_bytes"|"used_bytes"|"capacity_bytes"|"count"=>num(a,&self.sort).unwrap_or(-1.).total_cmp(&num(b,&self.sort).unwrap_or(-1.)),
        _=>self.cell_text(k,a,&self.sort).cmp(&self.cell_text(k,b,&self.sort))
    };if self.ascending{cmp}else{cmp.reverse()}});
    let mut table=panel(p).child(header);
    if rows.is_empty(){return table.child(div().w_full().p(px(35.)).text_color(p.muted).child(if self.loading{"正在读取运行时…"}else{"没有匹配的资源"}))}
    for v in rows {
        let name=text(v,k.key());
        let open=Action::Open(k,name.clone(),Tab::Overview);
        let mut row=div().id(SharedString::from(format!("row-{}-{name}",k.label()))).h(px(54.)).flex().items_center().gap(px(10.)).px(px(12.)).border_t_1().border_color(p.line).cursor_pointer().hover(move|s|s.bg(p.hover))
          .on_click(cx.listener(move|this,_,window,cx|this.act(open.clone(),window,cx)));
        for (key,_,w)in &cols{
            let mut cell=div().flex_1().min_w(px(*w*50.)).overflow_hidden().text_size(px(13.));
            if *key==k.key(){cell=cell.flex().items_center().gap(px(8.)).child(div().size(px(29.)).flex_shrink_0().rounded(px(6.)).bg(p.bg).border_1().border_color(p.line).flex().items_center().justify_center().child(glyph(resource_glyph(k),18.,p.accent))).child(div().font_weight(FontWeight::MEDIUM).child(name.clone()));}
            else if *key=="status"{cell=cell.child(badge_status(v,p));}
            else{cell=cell.child(self.cell_text(k,v,key));}
            row=row.child(cell);
        }
        let mut actions=div().w(px(142.)).flex().items_center().justify_end().gap(px(4.));
        if k==Kind::Sandboxes {
            let raw=text(v,"status").to_lowercase();
            let op=if raw=="running"{Operation::Stop(name.clone())}else if raw=="paused"{Operation::Resume(name.clone())}else{Operation::Start(name.clone())};
            actions=actions.child(self.button(format!("toggle-{name}"),if raw=="running"{"■"}else{"▷"},Action::Run(op),false,p,cx))
              .child(self.button(format!("term-{name}"),">_",Action::Open(k,name.clone(),Tab::Terminal),false,p,cx))
              .child(self.button(format!("more-{name}"),"⋯",Action::Form(FormKind::Actions,name.clone()),false,p,cx));
        }else{
            if k==Kind::Images{actions=actions.child(self.button(format!("from-{name}"),"创建沙箱",Action::Form(FormKind::Create,name.clone()),false,p,cx))}
            else if k==Kind::Snapshots{actions=actions.child(self.button(format!("from-{name}"),"恢复",Action::Form(FormKind::Restore,name.clone()),false,p,cx))}
            else{actions=actions.child(self.button(format!("inspect-{name}"),"查看",Action::Open(k,name.clone(),Tab::Overview),false,p,cx));}
            actions=actions.child(self.button(format!("rm-{name}"),"⌫",Action::Confirm(format!("删除{}：{name}",if k==Kind::Snapshots{"整个快照组"}else{k.label()}),Operation::Remove(k,name.clone())),false,p,cx));
        }
        table=table.child(row.child(actions));
    }
    table
 }
 fn key_values(&self,values:Vec<(String,String)>,p:Palette)->Div{
    let mut outer=panel(p).p(px(17.)).gap(px(18.));
    for chunk in values.chunks(4){let mut row=div().flex().gap(px(18.));for(key,value)in chunk{row=row.child(div().flex_1().min_w(px(100.)).flex().flex_col().gap(px(6.)).child(label(key.clone(),p)).child(div().text_size(px(14.)).child(value.clone())))}outer=outer.child(row);}
    outer
 }
 fn code(&self,s:String,p:Palette)->Div{panel(p).p(px(15.)).bg(p.bg).child(div().font_family("Consolas").text_size(px(13.)).child(s))}
 fn detail_page(&self,d:&Detail,p:Palette,cx:&mut Context<Self>)->Div{
    let row=self.catalog.get(d.kind,&d.name);let v=row.cloned().unwrap_or(Value::Null);
    let mut header=div().flex().items_center().gap(px(12.)).child(div().size(px(48.)).rounded(px(9.)).bg(p.selected).flex().items_center().justify_center().child(glyph(resource_glyph(d.kind),27.,p.accent)))
       .child(div().flex().flex_col().gap(px(5.)).child(title(d.name.clone())).child(label(if d.kind==Kind::Sandboxes{text(&v,"image")}else{d.kind.label().to_owned()},p))).child(fill());
    if d.kind==Kind::Sandboxes{
        let raw=text(&v,"status").to_lowercase();
        header=header.child(badge_status(&v,p))
          .child(self.button("detail-toggle",if raw=="running"{"■ 停止"}else if raw=="paused"{"▷ 恢复"}else{"▷ 启动"},Action::Run(if raw=="running"{Operation::Stop(d.name.clone())}else if raw=="paused"{Operation::Resume(d.name.clone())}else{Operation::Start(d.name.clone())}),raw!="running",p,cx))
          .child(self.button("detail-restart","↻ 重启",Action::Run(Operation::Restart(d.name.clone())),false,p,cx))
          .child(self.button("detail-more","⋯ 更多",Action::Form(FormKind::Actions,d.name.clone()),false,p,cx));
    }else{
       if d.kind==Kind::Images||d.kind==Kind::Networks{header=header.child(self.button("resource-create","＋ 创建沙箱",Action::Form(FormKind::Create,d.name.clone()),true,p,cx));}
       if d.kind==Kind::Snapshots{header=header.child(self.button("resource-restore","恢复为沙箱",Action::Form(FormKind::Restore,d.name.clone()),true,p,cx));}
       header=header.child(self.button("resource-rm","删除",Action::Confirm(format!("删除{}：{}",if d.kind==Kind::Snapshots{"整个快照组"}else{d.kind.label()},d.name),Operation::Remove(d.kind,d.name.clone())),false,p,cx));
    }
    let mut body=div().flex().flex_col().gap(px(19.)).child(div().flex().items_center().gap(px(10.)).child(self.button("back",format!("‹ 返回{}列表",d.kind.label()),Action::Back,false,p,cx)).child(label(format!("/  {}",d.name),p))).child(header);
    let mut tabs=div().flex().items_center().gap(px(16.)).border_b_1().border_color(p.line);
    let names=if d.kind==Kind::Sandboxes{Tab::ALL.to_vec()}else{vec![Tab::Overview]};
    for t in names{let selected=d.tab==t;tabs=tabs.child(div().id(SharedString::from(format!("tab-{}",t.label()))).cursor_pointer().py(px(10.)).px(px(5.)).text_color(if selected{p.accent}else{p.muted}).border_b_2().border_color(if selected{p.accent}else{p.surface}).child(t.label()).on_click(cx.listener(move|this,_,window,cx|this.act(Action::Tab(t),window,cx))));}
    body=body.child(tabs);
    if let Some(err)=&self.detail_error{body=body.child(div().text_color(p.red).child(err.clone()));}
    if d.kind==Kind::Sandboxes{
       match d.tab{
          Tab::Overview=>{
            let detail=self.detail_value.as_ref().unwrap_or(&Value::Null);
            let resources=&detail["config"]["spec"]["resources"];
            let m=self.catalog.membership(&d.name);
            body=body.child(self.metrics_strip(&d.name,76.,p)).child(section("实例信息")).child(self.key_values(vec![
            ("名称".into(),d.name.clone()),("镜像".into(),text(&v,"image")),("虚拟化".into(),"Windows Hypervisor Platform".into()),("创建时间".into(),text(&v,"created_at")),
            ("CPU 配额".into(),num(resources,"cpus").map(|v|format!("{v:.0} vCPU")).unwrap_or_else(||"—".into())),("内存配额".into(),num(resources,"memory_mib").map(|v|format!("{v:.0} MB")).unwrap_or("—".into())),("网络".into(),m.as_ref().map(|(n,_)|n.clone()).unwrap_or("—".into())),("IPv4 地址".into(),m.map(|(_,ip)|ip).unwrap_or("—".into()))],p));
          }
          Tab::Terminal=>{
             body=body.child(div().flex().items_center().gap(px(8.)).child(label("ConPTY · /bin/sh",p)).child(fill())
                  .child(self.button("connect","连接",Action::TerminalConnect,false,p,cx))
                  .child(self.button("interrupt","Ctrl+C",Action::TerminalInterrupt,false,p,cx))
                  .child(self.button("disconnect","断开",Action::TerminalClose,false,p,cx)))
               .child(div().bg(rgb(0x18212c)).text_color(rgb(0xdce6f3)).font_family("Consolas").text_size(px(14.)).rounded(px(6.)).min_h(px(400.)).p(px(16.)).child(self.terminal_text.clone()))
               .child(div().flex().items_center().gap(px(8.)).child(div().flex_1().child(Input::new(&self.terminal_input))).child(self.button("send","发送 / Enter",Action::TerminalSend,true,p,cx)));
          }
          Tab::Logs=>{
             body=body.child(div().flex().items_center().child(section("运行时日志")).child(fill()).child(self.button("log-refresh","↻ 刷新",Action::Refresh,false,p,cx)).child(self.button("log-copy","复制日志",Action::Copy(self.logs.clone()),false,p,cx)))
                .child(div().bg(rgb(0x18212c)).text_color(rgb(0xdce6f3)).font_family("Consolas").text_size(px(13.)).rounded(px(6.)).min_h(px(420.)).p(px(15.)).child(if self.logs.is_empty(){"暂无日志".into()}else{self.logs.clone()}));
          }
          Tab::Config=>{let str=serde_json::to_string_pretty(&self.detail_value.clone().unwrap_or(Value::Null)).unwrap_or_default();body=body.child(self.button("config-copy","复制配置",Action::Copy(str.clone()),false,p,cx)).child(self.code(str,p));}
          Tab::Network=>{
             let details=self.detail_value.as_ref().unwrap_or(&Value::Null);let network=&details["config"]["spec"]["network"];
             let member=self.catalog.membership(&d.name);
             body=body.child(self.key_values(vec![("网络".into(),member.as_ref().map(|m|m.0.clone()).unwrap_or("—".into())),("IPv4 地址".into(),member.map(|m|m.1).unwrap_or("—".into())),("端口映射 / 网络配置".into(),if network.is_null(){"—".into()}else{network.to_string()})],p));
          }
          Tab::Performance=>body=body.child(self.metrics_strip(&d.name,100.,p)).child(self.large_chart(&d.name,p,cx)),
       }
    }else{
       let mut entries=Vec::new();
       if let Some(row)=row{for (key,title,_)in Self::columns(d.kind){entries.push((title.into(),self.cell_text(d.kind,row,key)));}}
       body=body.child(section("基本信息")).child(self.key_values(entries,p));
       if d.kind==Kind::Images{
          body=body.child(section("关联沙箱"));for r in self.catalog.list(Kind::Sandboxes).iter().filter(|v|text(v,"image")==d.name){let n=text(r,"name");body=body.child(self.button(format!("image-member-{n}"),n.clone(),Action::Open(Kind::Sandboxes,n,Tab::Overview),false,p,cx));}
       }
       if d.kind==Kind::Networks{
          let members=self.detail_value.as_ref().and_then(|v|v["members"].as_array()).cloned().unwrap_or_default();
          body=body.child(section("网络拓扑")).child(panel(p).p(px(18.)).flex_row().gap(px(12.)).items_center().child(div().p(px(14.)).rounded(px(6.)).bg(p.selected).child(d.name.clone())).children(members.iter().map(|m|{let n=text(m,"name");div().flex().items_center().gap(px(7.)).child("—").child(self.button(format!("net-node-{n}"),format!("{} · {}",n,text(m,"ip")),Action::Open(Kind::Sandboxes,n,Tab::Overview),false,p,cx))}))).child(section("成员沙箱"));
          for m in members{let n=text(&m,"name");body=body.child(panel(p).p(px(10.)).flex_row().items_center().child(n.clone()).child(fill()).child(text(&m,"ip")).child(self.button(format!("member-{n}"),"查看沙箱",Action::Open(Kind::Sandboxes,n,Tab::Overview),false,p,cx)));}
       }
       if let Some(detail)=&self.detail_value{body=body.child(section(if d.kind==Kind::Snapshots{"检查点与快照信息"}else{"详细信息"})).child(self.code(serde_json::to_string_pretty(detail).unwrap_or_default(),p));}
    }
    body
 }
 fn large_chart(&self,name:&str,p:Palette,cx:&mut Context<Self>)->Div{
    let mut tabs=div().flex().items_center().gap(px(8.));
    for i in 0..4{tabs=tabs.child(self.button(format!("chart-{i}"),metric_name(i),Action::Chart(i),self.chart==i,p,cx))}
    let reading=self.metrics.last(name);let samples=self.metrics.history.get(name).map(|h|h.iter().map(|(_,r)|val(r,self.chart)).collect()).unwrap_or_default();
    panel(p).p(px(18.)).gap(px(15.)).child(tabs).child(title(value(&reading,self.chart))).child(spark(samples,270.,color(self.chart),p.line)).child(div().flex().child(label("历史采样",p)).child(fill()).child(label("现在",p)))
 }
 fn performance(&self,p:Palette,cx:&mut Context<Self>)->Div{
    div().flex().flex_col().gap(px(18.)).child(self.head("性能监控","真实沙箱资源采样".into(),None,p,cx)).child(self.metrics_strip("",65.,p)).child(self.large_chart("",p,cx)).child(section("沙箱资源占用")).child(self.table(Kind::Sandboxes,p,cx))
 }
 fn events(&self,p:Palette,cx:&mut Context<Self>)->Div{
    let mut body=div().flex().flex_col().gap(px(14.)).child(self.head("事件日志","过去 24 小时的运行时事件".into(),None,p,cx)).child(self.search_box(p));
    if let Some(e)=&self.event_error{body=body.child(div().text_color(p.red).child(e.clone()));}
    let mut table=panel(p).child(div().p(px(12.)).bg(p.bg).child("时间　　对象　　事件"));
    let query=self.query.to_lowercase();for entry in self.events.iter().rev().take(1000).filter(|e|query.is_empty()||e.to_string().to_lowercase().contains(&query)){
       table=table.child(div().border_t_1().border_color(p.line).p(px(12.)).text_size(px(13.)).child(format!("{}  ·  {}  ·  {}",text(entry,"timestamp_ms"),text(entry,"sandbox"),entry["event"])));
    }
    body.child(table)
 }
 fn settings(&self,p:Palette,cx:&mut Context<Self>)->Div{
    let mut intervals=div().flex().gap(px(8.));for n in [1,2,5]{intervals=intervals.child(self.button(format!("interval-{n}"),format!("{n} 秒"),Action::Interval(n),self.interval==n,p,cx));}
    div().flex().flex_col().gap(px(18.)).child(title("设置")).child(panel(p).p(px(18.)).gap(px(16.))
    .child(div().flex().items_center().child(section("界面主题")).child(fill()).child(self.button("theme-setting",if self.dark{"切换浅色"}else{"切换深色"},Action::Theme,false,p,cx))).child(line(p))
    .child(div().flex().items_center().child(section("采样间隔")).child(fill()).child(intervals)).child(line(p))
    .child(section("运行时")).child(label(format!("msb 路径：{}",self.runtime.path().display()),p)).child(label("Windows x64 · GPUI 原生",p)))
    .child(panel(p).p(px(18.)).child(section(TITLE)).child(label("v0.1 · Rust / GPUI Kit",p)))
 }
 fn modal(&self,f:&Form,p:Palette,cx:&mut Context<Self>)->AnyElement{
    let mut content=div().flex().flex_col().gap(px(10.)).child(section(f.title.clone())).child(line(p));
    if f.kind==FormKind::Confirm{content=content.child(div().child("此操作会修改真实资源。确定继续吗？"))}
    if f.kind==FormKind::Actions{
       let n=f.source.clone();
       let row=self.catalog.get(Kind::Sandboxes,&n).cloned().unwrap_or(Value::Null);
       let raw=text(&row,"status").to_ascii_lowercase();
       content=content.child(badge_status(&row,p));
       if raw=="running"||raw=="paused"{
           content=content.child(self.button("action-stop","■ 停止沙箱",Action::Run(Operation::Stop(n.clone())),false,p,cx))
              .child(self.button("action-pause",if raw=="running"{"Ⅱ 暂停沙箱"}else{"▷ 恢复沙箱"},Action::Run(if raw=="running"{Operation::Pause(n.clone())}else{Operation::Resume(n.clone())}),false,p,cx))
              .child(self.button("action-restart","↻ 重启沙箱",Action::Run(Operation::Restart(n.clone())),false,p,cx))
              .child(self.button("action-fork","⑂ Fork 独立副本",Action::Form(FormKind::Fork,n.clone()),false,p,cx))
              .child(self.button("action-snap","◷ 创建快照",Action::Form(FormKind::Snapshot,n.clone()),false,p,cx));
       }else{content=content.child(self.button("action-start","▷ 启动沙箱",Action::Run(Operation::Start(n.clone())),false,p,cx));}
       content=content.child(self.button("action-delete","删除沙箱",Action::Confirm(format!("删除沙箱：{n}"),Operation::Remove(Kind::Sandboxes,n)),false,p,cx));
    }
    for(i,(key,l,state))in f.fields.iter().enumerate(){
       content=content.child(label(*l,p)).child(Input::new(state));
       let picks:Vec<String>=match *key{
          "image" if f.kind==FormKind::Create=>self.catalog.list(Kind::Images).iter().take(8).map(|v|text(v,"reference")).collect(),
          "network"=>["默认隔离".into(),"无网络".into()].into_iter().chain(self.catalog.list(Kind::Networks).iter().map(|v|text(v,"name"))).collect(),
          "source"=>self.catalog.list(Kind::Sandboxes).iter().take(8).map(|v|text(v,"name")).collect(),
          "kind"=>vec!["dir".into(),"disk".into()],"type"=>vec!["Disk".into(),"Full".into()],_=>vec![]};
       if !picks.is_empty(){content=content.child(div().flex().flex_wrap().gap(px(5.)).children(picks.into_iter().enumerate().map(|(j,s)|self.button(format!("pick-{i}-{j}"),s.clone(),Action::Pick(i,s),false,p,cx))));}
    }
    if f.kind==FormKind::Create{content=content.child(self.button("start-check",if f.start{"☑ 创建后启动"}else{"☐ 创建后启动"},Action::ToggleStart,false,p,cx))}
    let footer=div().flex().justify_end().gap(px(8.)).child(self.button("modal-cancel","取消",Action::Cancel,false,p,cx)).when(f.kind!=FormKind::Actions,|d|d.child(self.button("modal-submit","确认",Action::Submit,true,p,cx)));
    div().absolute().top_0().left_0().right_0().bottom_0().bg(rgba(0x16233466)).flex().items_center().justify_center().occlude()
       .child(panel(p).w(px(570.)).max_h(px(660.)).p(px(22.)).gap(px(15.)).child(div().id("modal-fields").flex_1().min_h_0().overflow_y_scroll().child(content)).child(footer)).into_any_element()
 }
}
impl Render for Desktop{
 fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
    let p=Palette::new(self.dark);
    let main=if let Some(d)=self.detail.clone(){self.detail_page(&d,p,cx)}else{match self.page{Page::List(k)=>self.resource_list(k,p,cx),Page::Performance=>self.performance(p,cx),Page::Events=>self.events(p,cx),Page::Settings=>self.settings(p,cx)}};
    // Hide the system titlebar; preserve native Windows caption hit testing in the existing header.
    let header=div().h(px(46.)).flex_shrink_0().flex().items_center().bg(p.bg).border_b_1().border_color(p.line)
        .child(div().flex_1().h_full().flex().items_center().gap(px(10.)).px(px(17.))
            .window_control_area(WindowControlArea::Drag)
            .child(logo()).child(div().font_weight(FontWeight::SEMIBOLD).child(TITLE)))
        .child(div().flex().items_center().gap(px(10.)).pr(px(12.))
            .child(self.button("theme",if self.dark{"☀"}else{"☾"},Action::Theme,false,p,cx)).child(label("v0.1",p)))
        .child(caption_button(Glyph::Minimize,WindowControlArea::Min,p))
        .child(caption_button(if window.is_maximized(){Glyph::Restore}else{Glyph::Maximize},WindowControlArea::Max,p))
        .child(caption_button(Glyph::Close,WindowControlArea::Close,p));
    let layout=div().flex_1().min_h_0().flex().when(self.detail.is_none(),|d|d.child(self.side_nav(p,cx)))
       .child(div().id("main-scroll").flex_1().min_w_0().overflow_y_scroll().bg(p.surface).p(px(26.)).child(main));
    let available=self.catalog.errors.get(&Kind::Sandboxes).is_none()&&!self.loading;
    let foot=div().h(px(29.)).flex_shrink_0().flex().items_center().gap(px(14.)).px(px(15.)).border_t_1().border_color(p.line).bg(p.bg)
       .child(div().size(px(7.)).rounded_full().bg(if available{p.good}else{p.muted})).child(label(if self.loading{"正在读取运行时"}else if available{"运行时就绪"}else{"运行时不可用"},p)).child(label("Windows x64 · WHP",p)).child(label(format!("{} 个运行中沙箱",self.catalog.list(Kind::Sandboxes).iter().filter(|v|text(v,"status").eq_ignore_ascii_case("running")).count()),p)).child(fill()).child(label(if self.busy{"操作进行中".into()}else{format!("刷新间隔 {}s",self.interval)},p));
    let mut root=div().relative().size_full().flex().flex_col().font_family("Microsoft YaHei UI").text_size(px(14.)).text_color(p.ink).bg(p.bg).child(header).child(layout).child(foot);
    if let Some(msg)=&self.notice{root=root.child(div().absolute().bottom(px(40.)).right(px(24.)).max_w(px(560.)).rounded(px(7.)).bg(p.ink).text_color(p.surface).p(px(12.)).child(msg.clone()));}
    if let Some(f)=&self.form{root=root.child(self.modal(f,p,cx));}
    root
 }
}
