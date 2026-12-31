# 容器桌面管理器 · Windows x64

GPUI 原生客户端，沿用已确认的独立资源详情界面，不使用 Tauri、WebView 或 Web UI。
仅访问本地 SDK Context，不依赖 `msb.exe` 或 PATH，不启动远程服务。

## 架构
- `runtime.rs`：进程内 Tokio + LocalContext，直接管理沙箱、镜像、卷、网络、快照，以及日志、指标和事件。JSON 仅为 GPUI 视图数据。
- `terminal.rs`：直接 SDK guest exec/TTY，VT100 渲染，输入/窗口尺寸通过 SDK 传输，不经过本地 shell。
- `worker.rs`：同一 `msd.exe` 的内部 machine 和快照编辑器入口。SDK 使用自己的启动协议启动独立后台 VM 进程；关闭 GUI 不会主动关闭已分离沙箱。
- `build.rs` / `firmware.rs`：使用 pinned libkrunfw 生成的 Windows kernel.c，转换为 COFF 数据对象并链接静态库，提供 msb_krun 的静态 ABI。不是 PE 资源、不是运行时解压 DLL。
- GPUI 应用及内部 worker 使用 Windows GUI 子系统，保持 Windows SDK/WHP 等系统 DLL 的正常依赖。

## Windows x64 构建
需要 Rust、Visual Studio Build Tools（C++、Windows SDK）、Docker Linux 容器或 WSL 构建工具、Windows 10/11 的 WHP 和硬件虚拟化。运行：

```powershell
powershell -ExecutionPolicy Bypass -File desktop/build-win64.ps1
```

可通过 `-KernelBundle C:\path\kernel.c -Agentd C:\path\agentd` 使用同一源码版本预构建的 Windows 固件及 Linux guest agent。
构建脚本输出 `desktop/release/msd.exe`。不需要安装 CLI 或附带 libkrunfw.dll。
不要用其他版本的 guest agent 或任意第三方 kernel bundle 替代仓库固定版本。

## 验收
1. 在无 msb.exe、无 libkrunfw.dll 的 Windows x64 环境双击 msd.exe，检查无终端闪现。
2. 创建/启动/暂停/恢复/停止/重启/删除沙箱；关闭 UI 后确认分离 VM 仍运行，重开 UI 可接管。
3. 拉取/检查/删除镜像，创建目录卷和磁盘卷，双沙箱命名网络互通。
4. 终端执行 pwd、ls、Ctrl+C 和调整尺寸；检查日志、指标和事件。
5. 创建快照组、Fork、恢复和删除；检查所有失败操作显示 SDK 实际错误。
6. 检查 PE GUI 子系统及导入表中不存在 libkrunfw.dll；确认相同机器的系统 DLL 正常使用。
7. 确认资源详情独立页面、原有主题和搜索行为。

当前源码更改尚需 Windows MSVC 编译与 WHP 端到端验收；没有经过实际 VM 启动的构建不能视为可发布二进制。
