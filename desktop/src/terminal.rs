//! Direct guest exec/TTY stream; no host shell, ConPTY or msb process.
use anyhow::{Context, Result};
use microsandbox::{Context as _, sandbox::exec::ExecEvent};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use tokio::sync::mpsc;

enum Command { Input(Vec<u8>), Resize(u16,u16) }
pub struct Terminal {
    screen: Arc<Mutex<vt100::Parser>>,
    tx: mpsc::Sender<Command>,
    ended: Arc<AtomicBool>,
}
impl Terminal {
    pub fn open(_runtime: &crate::runtime::Runtime, name: &str) -> Result<Self> {
        crate::runtime::target(name)?;
        let screen = Arc::new(Mutex::new(vt100::Parser::new(32,120,1500)));
        let ended = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = mpsc::channel(128);
        let shared = screen.clone();
        let state = ended.clone();
        let mut handle = crate::runtime::block_on(async {
            let local = crate::runtime::local()?;
            let sandbox = local.sandbox_ops().get(local.clone_shared(),name).await?.connect().await?;
            Ok(sandbox.exec_stream_with("/bin/sh", |o|o.tty(true).stdin_pipe()).await?)
        })?;
        let sink = handle.take_stdin().context("终端输入不可用")?;
        let control = handle.control();
        crate::runtime::executor()?.spawn(async move {
            let _ = control.resize(32,120).await;
            // Input and output run independently so guest output backpressure
            // cannot deadlock a large stdin write.
            let input = async {
                while let Some(command) = rx.recv().await {
                    let result = match command {
                        Command::Input(bytes) => sink.write(bytes).await,
                        Command::Resize(rows,cols) => control.resize(rows,cols).await,
                    };
                    if let Err(error) = result {
                        if let Ok(mut p) = shared.lock() { p.process(format!("\r\n{error}\r\n").as_bytes()); }
                        break;
                    }
                }
            };
            let output = async {
                while let Some(event) = handle.recv().await {
                    match event {
                        ExecEvent::Stdout(data)|ExecEvent::Stderr(data) => { if let Ok(mut p)=shared.lock(){p.process(&data);} }
                        ExecEvent::Failed(error) => { if let Ok(mut p)=shared.lock(){p.process(format!("\r\n{error:?}\r\n").as_bytes());} break; }
                        ExecEvent::Exited{..} => break,
                        _ => {}
                    }
                }
            };
            tokio::select! { _ = output => {}, _ = input => { let _ = control.kill().await; } }
            state.store(true,Ordering::Release);
        });
        Ok(Self{screen,tx,ended})
    }
    pub fn send(&mut self,s:&str)->Result<()> { self.tx.try_send(Command::Input(s.as_bytes().to_vec())).map_err(|e|anyhow::anyhow!("终端输入不可用：{e}")) }
    pub fn contents(&self)->String{self.screen.lock().map(|p|p.screen().contents()).unwrap_or_default()}
    pub fn resize(&mut self,rows:u16,cols:u16)->Result<()> {
        self.tx.try_send(Command::Resize(rows,cols)).map_err(|e|anyhow::anyhow!("终端调整失败：{e}"))?;
        self.screen.lock().map_err(|_|anyhow::anyhow!("终端锁失效"))?.set_size(rows,cols);Ok(())
    }
    pub fn ended(&mut self)->bool{self.ended.load(Ordering::Acquire)}
}
