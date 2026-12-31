// Both debug and release are GUI executables; never allocate a console on double-click.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)] use microsandbox_desktop::{runtime,model};
#[cfg(windows)] mod terminal;
#[cfg(windows)] mod ui;

#[cfg(windows)]
fn main() {
    if let Err(error)=ui::run(){eprintln!("{error:#}");}
}
#[cfg(not(windows))]
fn main(){eprintln!("容器桌面管理器首版目标为 Windows x64。");}
