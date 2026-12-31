//! A native Windows ConPTY session. Input is forwarded to the guest shell,
//! never to a host shell. The VT parser renders the guest's screen in GPUI.
use anyhow::{Result,Context};
use portable_pty::{native_pty_system, CommandBuilder, PtySize, Child, MasterPty};
use std::{io::{Read,Write}, sync::{Arc,Mutex}, path::Path};
pub struct Terminal {
    screen: Arc<Mutex<vt100::Parser>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
}
impl Terminal{
    pub fn open(msb:&Path,name:&str)->Result<Self>{
        crate::runtime::target(name)?;
        let pair=native_pty_system().openpty(PtySize{rows:32,cols:120,pixel_width:0,pixel_height:0})?;
        let mut command=CommandBuilder::new(msb);
        command.args(["--local","exec",name,"--tty","--","/bin/sh"]);
        let child=pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let mut reader=pair.master.try_clone_reader()?;
        let writer=pair.master.take_writer()?;
        let screen=Arc::new(Mutex::new(vt100::Parser::new(32,120,1500)));
        let shared=screen.clone();
        std::thread::spawn(move||{let mut b=[0u8;8192];loop{match reader.read(&mut b){Ok(0)|Err(_)=>break,Ok(n)=>{if let Ok(mut p)=shared.lock(){p.process(&b[..n]);}}}}});
        Ok(Self{screen,writer,master:pair.master,child})
    }
    pub fn send(&mut self,s:&str)->Result<()> {self.writer.write_all(s.as_bytes())?;self.writer.flush()?;Ok(())}
    pub fn contents(&self)->String{self.screen.lock().map(|p|p.screen().contents()).unwrap_or_default()}
    pub fn resize(&mut self,rows:u16,cols:u16)->Result<()> {
        self.master.resize(PtySize{rows,cols,pixel_width:0,pixel_height:0})?;
        self.screen.lock().map_err(|_|anyhow::anyhow!("终端锁失效"))?.set_size(rows,cols);Ok(())
    }
    pub fn ended(&mut self)->bool{matches!(self.child.try_wait(),Ok(Some(_)))}
}
impl Drop for Terminal{fn drop(&mut self){let _=self.child.kill();}}
