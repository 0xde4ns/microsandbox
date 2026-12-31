# 容器桌面管理器 · Windows x64

基于 `dev-network` 的 GPUI 原生桌面客户端。UI 使用 Rust GPUI 0.3、GPUI Kit
1.1（gpui-base / gpui-component / gpui-kit-assets），与 Argus 参考项目所采用的
组件版本一致。**不包含 Tauri、Electron、WebView、HTML 或 JavaScript 界面。**
不复用 Argus 的源码、品牌图标或 AGPL 资源；页面、配色与交互基于已确认的桌面管理器原型。

## 架构

- `runtime.rs`：本地 CLI 适配层，强制 `msb --local`，结构化 JSON、命名网络表格解析，
  参数化进程调用、错误传播及超时；从应用同目录查找 msb.exe，或 PATH。
  如需开发调试可设置环境变量 `MSB_DESKTOP_CLI` 指向同分支构建的 msb.exe。
- `model.rs`：资源目录、真实指标、累计 I/O 计数差分与 60 秒曲线窗口。
  未知指标显示「—」，不以模拟数字代替。
- `ui.rs`：GPUI 原生窗口、列表、搜索及排序、独立全宽详情、原生输入组件、表单、
  Canvas 曲线、浅/深色主题、状态栏。
- `terminal.rs`：ConPTY + VT100 解析，启动真实沙箱 /bin/sh，输入和 Ctrl+C 发往 guest。
  当前连接为 120×32 字符、命令行输入方式；不宣称拥有完整多标签终端模拟器或任意 TUI 兼容性。

## 功能

- 沙箱：列表、启动/停止/重启、暂停/恢复、删除确认、创建参数（CPU、内存、命名网络、
  静态 IP、端口映射、命名卷），Fork，日志、终端、配置、性能。
- 镜像：列表、拉取、检查、删除、从镜像创建沙箱。
- 存储卷：列表、查看、目录卷/磁盘卷创建、删除。
- 网络：`msb network ls/inspect/create/rm`、成员与 IP、创建成员沙箱。
  保留 dev-network 的本机 /24 限制，不实现热插拔。
- 快照：快照组列表、检查点详情、创建、通过组 head 恢复、确认删除整组；
  运行时决定命名网络是否支持快照及恢复。
- 性能、事件日志、刷新频率及主题设置。事件日志为真实 msb 事件（过去 24 小时），
  不伪造生命周期日志。

程序仅管理本地计算机，不启动服务端、不接入云端上下文。

## Windows x64 构建

要求 Windows 10/11 x64、Rust stable（需满足本分支及 GPUI 的最低版本）、
Visual Studio Build Tools 的 Desktop development with C++、Windows SDK。
运行 MicroVM 还需固件、WHP（Windows Hypervisor Platform）与本机虚拟化支持。
安装依赖后，从仓库根目录执行：

```powershell
powershell -ExecutionPolicy Bypass -File desktop/build-win64.ps1
```

输出：`desktop/release/microsandbox-desktop.exe` 与 `msb.exe`，
以及便携 ZIP。两者需放在同一目录。构建脚本先编译本分支的 CLI，
然后运行桌面适配层单元测试和原生构建；任何一步失败均不会宣告成功。

只运行桌面：

```powershell
$env:MSB_DESKTOP_CLI = "C:\path\to\msb.exe"
cargo run --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-msvc
```

## 验收清单

1. 无运行时时能看到错误（列表为空而非示例数据）。
2. 创建命名网络 `dev-net`，创建两个沙箱并选择该网络，详情展示运行时实际 IP。
3. 核对 `msb --local ls --format json`、`msb --local metrics --format json`
   与列表读数；停止/暂停/恢复再刷新。相同网络成员的直接互通需在真实 WHP 环境测试。
4. 点击任一资源列表行进入独立详情页面，列表底部不展开详情。返回保持当前列表条件。
5. 在运行中沙箱连接终端并执行 `pwd` / `ls`；日志对应真实输出。
6. 镜像拉取、创建存储卷、快照组创建及恢复、删除确认，
   运行时拒绝的操作应显示实际错误，不乐观更新数据。
7. 暗色主题、缩放窗口、曲线和状态栏视觉验收。

## 当前交付状态

这是第一版 GPUI 源码。开发执行环境未安装 Rust/Cargo，且不是 Windows，
所以尚未运行原生编译、WHP 集成测试、截图或 GUI 验收。
不得把此源码提交等同于已验证的 Windows 安装包。需按上面的构建及验收流程
确认依赖版本、编译结果和界面一致性。
