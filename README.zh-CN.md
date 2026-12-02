[English](README.md) | 简体中文

<p align="center">
  <img src="apps/desktop/src-tauri/icons/icon.png" width="96" alt="RAW 标志">
</p>
<h1 align="center">RAW</h1>
<p align="center"><strong>本地运行 Codex，远程执行命令。</strong></p>
<p align="center">
  <a href="https://github.com/chanfeee/remote-agent-workbench/actions/workflows/check.yml"><img src="https://img.shields.io/github/actions/workflow/status/chanfeee/remote-agent-workbench/check.yml?branch=main&amp;event=push&amp;label=CI&amp;style=flat" height="20" alt="持续集成状态"></a>
  <a href="https://github.com/chanfeee/remote-agent-workbench/releases/latest"><img src="https://img.shields.io/github/v/release/chanfeee/remote-agent-workbench?label=Release&amp;style=flat" height="20" alt="最新发行版"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/chanfeee/remote-agent-workbench?label=License&amp;style=flat" height="20" alt="许可证"></a>
  <a href="#系统要求"><img src="https://img.shields.io/badge/Platform-macOS%20ARM64%20%7C%20Windows%2011%20x64-555555?style=flat" height="20" alt="支持 macOS ARM64 和 Windows 11 x64"></a>
</p>

RAW 及其配套命令行工具 `remote-codex` 通过 SSH 将本地 Codex 会话接入远程开发环境。
身份验证在本地完成，会话历史保存在本地，项目文件存放在远程服务器上，命令也在远程服务器上执行。
桌面应用和命令行工具共享已保存的服务器和会话。

<p align="center">
  <a href="https://github.com/chanfeee/remote-agent-workbench/releases">下载</a> ·
  <a href="#安装">安装</a> ·
  <a href="#使用方法">使用方法</a> ·
  <a href="CHANGELOG.md">更新日志</a> ·
  <a href="CONTRIBUTING.md">参与贡献</a>
</p>

## 功能

版本详情见 [v0.9.1 更新日志](CHANGELOG.md#v091---2026-12-03)。

- **工作区与会话。** 管理多台服务器上的工作区，在桌面应用中编辑已保存的服务器。支持置顶、搜索、分叉和导出会话。启用会话同步后，可原子推送或拉取会话历史，并将导入的会话重新关联到本地工作区。
- **Codex 输入框。** 输入 `/` 查看当前会话可用的命令，输入 `$` 选择技能，输入 `@` 选择文件、代理、会话和已连接的资源。云会话、ChatGPT 历史和 Space 提及需要配置[桌面宿主](apps/desktop/COMPOSER_HOST.md)。
- **文件、搜索、Git 与终端。** 编辑和比较远程文件、传输文件夹，并在工作区内搜索文件或文本。浏览 Git 更改，并从差异视图直接打开文件。也可打开同一服务器上工作区之外的文件，访问范围仅限各文件的父目录。支持富媒体预览，可在消息输入框中添加附件、用 `@` 补全引用，也可搜索集成远程终端的输出。
- **后台任务、计划与目标。** 通过持久化的任务面板分页查看和取消后台任务。可选择「快速」服务层级、设置计划模式的推理强度、将工作分派给子代理，并在流式响应期间批准文件访问。支持修订计划和继续执行持久化目标，也可为目标设置 Token 预算。
- **扩展、Skills 与 MCP。** 发现远程 Skills 和按范围生效的规则，也可选择将本地 Codex Skills 同步到服务器。MCP 支持按本地、远程用户和工作区的配置分层路由，并支持 HTTP/SSE 和 stdio 传输。
- **SSH、集群与连接可靠性。** 在 macOS 上支持标准 `~/.ssh/config` 和 SSH agent 身份验证，由 RAW 管理 OpenSSH `ControlMaster` 连接。可为集群任务选择环境变量透传预设，也可在桌面应用中配置 Bubblewrap。共享集群文件系统采用原子部署，套接字和锁保留在各主机本地。RAW 支持自动重连和中断后的会话恢复，并在桌面应用状态栏中显示 SSH 诊断信息。
- **界面语言。** 在 **设置 → 通用 → 语言** 中选择英文或简体中文。

<table align="center">
  <tr>
    <td width="50%" align="center" valign="top">
      <strong>会话</strong><br><br>
      <a href="assets/screenshots/session.png"><img src="assets/screenshots/session.png" width="480" alt="开发会话，文件编辑器和终端均已关闭"></a>
    </td>
    <td width="50%" align="center" valign="top">
      <strong>编辑器和终端</strong><br><br>
      <a href="assets/screenshots/development-workspace.png"><img src="assets/screenshots/development-workspace.png" width="480" alt="同时显示开发会话、Rust 文件编辑器和远程终端"></a>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <strong>服务器主页</strong><br><br>
      <a href="assets/screenshots/server-home.png"><img src="assets/screenshots/server-home.png" width="480" alt="显示工作区和最近会话的服务器主页"></a>
    </td>
    <td width="50%" align="center" valign="top">
      <strong>添加服务器</strong><br><br>
      <a href="assets/screenshots/add-server.png"><img src="assets/screenshots/add-server.png" width="480" alt="添加服务器表单，包含示例 SSH 地址、端口和身份验证选项"></a>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <strong>文件传输</strong><br><br>
      <a href="assets/screenshots/file-transfers.png"><img src="assets/screenshots/file-transfers.png" width="480" alt="文件传输面板，显示示例上传、下载、传输进度及已完成的任务"></a>
    </td>
    <td width="50%" align="center" valign="top">
      <strong>设置</strong><br><br>
      <a href="assets/screenshots/settings.png"><img src="assets/screenshots/settings.png" width="480" alt="通用设置中的外观和会话用量显示选项"></a>
    </td>
  </tr>
</table>

## 安装

### 系统要求

| 组件 | 支持的环境 |
| --- | --- |
| 本地平台 | 搭载 Apple 芯片的 Mac（桌面应用要求 macOS 13 或更高版本）或 Windows 11 x64 |
| 远程服务器 | Linux x86_64，支持 SSH 访问，且用户主目录可写 |
| Codex CLI | 已在本地安装 |

### 预编译安装包

前往 [GitHub Releases](https://github.com/chanfeee/remote-agent-workbench/releases) 下载最新发行版。

从 v0.9.1 起，桌面应用和命令行工具的官方安装包支持搭载 Apple 芯片的 Mac 和 Windows 11 x64。

#### macOS 桌面应用

下载并打开 [remote-codex-app-macos-arm64.dmg](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-app-macos-arm64.dmg)，
将 **RAW** 拖入 **应用程序** 文件夹。

#### macOS 命令行工具

下载 [remote-codex-cli-macos-arm64.tar.gz](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-cli-macos-arm64.tar.gz)，
也可以使用 `wget` 下载。

```sh
wget -O remote-codex-cli-macos-arm64.tar.gz \
  https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-cli-macos-arm64.tar.gz
```

在下载目录中解压并安装。

```sh
tar -xzf remote-codex-cli-macos-arm64.tar.gz
mkdir -p "$HOME/.local/bin"
install -m 755 remote-codex "$HOME/.local/bin/remote-codex"
```

如果 PATH 尚未包含 `~/.local/bin`，请将下行添加到 `~/.zshrc`，然后打开新的终端。

```sh
export PATH="$HOME/.local/bin:$PATH"
```

#### Windows 桌面应用和命令行工具

下载 [Windows x64 桌面安装程序](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-app-windows-x64.exe)或 [Windows x64 命令行工具压缩包](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-cli-windows-x64.zip)。

Windows 默认使用原生 `russh`。如需使用 Windows 内置的 OpenSSH 客户端（`ssh.exe`），请启用 Windows 的 OpenSSH 客户端可选功能，然后在服务器设置中选择 **Windows OpenSSH (ssh.exe)**，或设置 `ssh.windows_transport=openssh`。

### 从源码构建

请参阅[源码构建说明](CONTRIBUTING.md#build-from-source)。

### 准备本地 Codex

可使用已有的 Codex，也可按照[官方安装说明](https://github.com/openai/codex#quickstart)安装。
使用 npm 安装的命令如下。

```sh
npm install -g @openai/codex
codex --version
```

确保能通过 PATH 找到 `codex`。如需身份验证，可任选以下一种登录方式。

- **桌面应用。** 打开 **设置 → Codex → 使用 ChatGPT 登录**。
- **命令行。** 运行 `codex login`。

如果桌面应用未检测到 Codex，请在 **设置 → Codex → Codex 可执行文件** 中填写其绝对路径，然后选择 **使用此安装**。

## 使用方法

### 桌面应用

1. 点击 **添加服务器**，填写 SSH 连接信息。
2. 在侧边栏右键点击服务器，选择 **添加工作区**，再选中远程项目目录。
3. 双击工作区，点击 **新建会话**，发送第一条消息。

要继续之前的会话，点击侧边栏中的对应会话即可。

在已打开的会话中，点击底部状态栏的「断开会话连接」可断开该会话的远程执行连接。对话仍可接收模型输出，正在运行的远程命令按服务器的断连策略处理。点击「重新连接会话」可恢复同一会话的远程执行。

如果 SSH 别名在重连时连到了其他集群节点，RAW 会用同一别名另建一次连接，查找原执行。如果仍然连错节点，可打开底部状态栏的**任务**，查看已有任务及其输出。点击**重试**会在当前会话中再次查找原执行。如果提示较早的事件已无法获取，或接回原执行前本地连接已关闭，请先查看**任务**及其输出，再重新打开会话。若别名反复连到其他节点，可按集群支持的方式将该别名指向原节点。服务提供节点名时，RAW 会一并显示。

### 命令行工具

添加服务器并启动会话时，请将下列命令中的示例主机和工作区路径换成你自己的信息。

```sh
remote-codex server add -n dev --addr developer@dev.example -p 22
remote-codex -n dev --path /workspace/project
```

省略 `--path` 即可交互式选择目录。启动或恢复会话时，工具会自动连接对应的服务器。

| 操作 | 命令 |
| --- | --- |
| 列出服务器 | `remote-codex server list` |
| 浏览会话 | `remote-codex resume --all` |
| 浏览指定服务器上的会话 | `remote-codex resume -n dev --all` |
| 恢复指定会话 | `remote-codex resume SESSION_ID` |
| 打开远程 Shell | `remote-codex shell -n dev` |
| 移除已保存的服务器 | `remote-codex server remove dev` |

移除已保存的服务器会保留远程文件和本地 Codex 历史。运行 `remote-codex --help` 可查看其他选项。

## 配置

**服务器设置。** 配置按服务器分别保存。运行以下命令查看服务器设置。

```sh
remote-codex config list -n dev
```

在 SSH 配置文件中设置主机和身份文件。将桌面应用中的 **端口** 留空，或省略命令行的 `--port`，即可使用 SSH 配置中的端口。
命令行可通过 `remote-codex server auth -n dev` 保存 SSH 密码。桌面应用会在 SSH 需要密码时提示输入。
服务器的代理设置适用于远程命令，本地 Codex 使用本机的网络配置。

**远程 Codex 可执行文件。** 如需使用服务器上已有的 Codex，请指定其绝对路径。
在桌面应用中，可在 **添加服务器** 或 **服务器设置** 中填写 **远程 Codex 可执行文件**。
命令行用法如下。

```sh
# 在首次连接和安装执行包前设置路径。
remote-codex server add -n dev --addr developer@dev.example --remote-codex /shared/bin/codex

# 修改现有服务器的路径，或恢复自动安装。
remote-codex config set execution.codex_path /shared/bin/codex -n dev
remote-codex config unset execution.codex_path -n dev
```

本地和远程机器应使用相同版本的 Codex CLI。Remote Codex 会在服务器初始化和会话启动时检查选定的可执行文件，并将其所在目录放到远程 PATH 的最前面，让启动程序能找到同目录下的工具。
如果路径不可用或版本不匹配，启动会中止。路径变更在下次打开会话时生效。
SSH 会话、文件操作和命令执行仍由 Remote Codex 服务负责。

每个新建的远程 Codex 执行器默认使用四个 Tokio 工作线程。若要调整某台服务器的线程数，请在打开新的执行通道前运行
`remote-codex config set env.TOKIO_WORKER_THREADS 6 -n dev`。Codex 也可能在该线程池之外创建线程。

**远程服务数据目录。** 如果远程用户主目录位于网络文件系统上，可在 **添加服务器** 或 **服务器设置** 中，选择 SSH 主机本地磁盘上的私有目录。
服务会在该目录中保存 SQLite WAL 数据库。请使用固定的 SSH 主机名，使重连后仍能访问同一块磁盘。
请在首次成功连接前选定该目录。对于已初始化的服务器，如需使用其他位置，请另建一份服务器配置。
临时目录受主机的清理策略约束。

```sh
remote-codex server add -n dev --addr developer@login-node.example \
  --service-data-dir /var/tmp/remote-codex-developer
remote-codex config set service.data_dir /var/tmp/remote-codex-developer -n dev
```

**Skills 与 MCP。** 本地 Skills 资源默认保留在本机。在桌面应用中，前往 **设置 → 扩展**，选择哪些已启用的本地 MCP 服务器和 Skills 可在桌面应用会话中使用。
`remote-workbench` 默认未勾选。重新打开会话后，更改即会生效，本地 Codex 配置文件保持原样。
如需为指定服务器上的新会话复制已启用的本地 Skills 资源，请在服务器设置中开启 **将本地 Codex Skills 同步到此服务器**，或运行
`remote-codex config set skills.sync true -n dev`。所需的 Skill 依赖需另行安装。
本地配置的 MCP 服务器在本地运行。确认信任后，远程项目的 stdio MCP 服务器会在远程服务器上运行，可在 **设置 → MCP** 中管理。

## 常见问题

### 远程服务器需要单独安装或登录 Codex 吗？

默认情况下，Remote Codex 会安装与本地 Codex 版本匹配且经过验证的执行包。也可指定服务器上已有的可执行文件。
登录在本地完成。如果本地版本不兼容或找不到对应的官方执行包，Remote Codex 会报错。

### 数据存放在哪里？

- **Codex 历史记录。** 默认保存在 `~/.codex`，也可通过 `CODEX_HOME` 指定目录。Codex 在本地自行管理登录凭据。
- **已保存的服务器、工作区和会话索引，以及缓存。** 未自定义数据目录时，macOS 上保存在 `~/Library/Application Support/remote-codex`，Windows 上保存在 `%LOCALAPPDATA%\remote-codex`。
- **已保存的 SSH 密码。** 命令行工具通过 `remote-codex server auth` 将 SSH 密码保存到 macOS 钥匙串或 Windows 凭据管理器。SSH 需要密码时，桌面应用会提示输入，既不会从这两个凭据存储中读取 SSH 密码，也不会向其中保存 SSH 密码。

项目文件在远程服务器上访问。本地会话历史除了聊天文本，还可能包含远程文件内容和命令输出。

### 连接断开后会怎样？

默认情况下，已提交的远程命令会继续运行。只要本地客户端仍在运行，RAW 就会尝试重连，并在继续之前检查中断的工作。
关闭客户端后，AI 将停止调度后续任务。服务器重启后，可以恢复会话，但原先运行的进程无法继续运行。

## 参与贡献

请参阅 [CONTRIBUTING.md](CONTRIBUTING.md)，了解源码构建、开发环境配置、项目结构和验证方法。
可复现的问题请提交至 [Issues](https://github.com/chanfeee/remote-agent-workbench/issues)，代码改动请通过 [Pull requests](https://github.com/chanfeee/remote-agent-workbench/pulls) 提交。

## 许可证

[MIT](LICENSE)。第三方依赖仍适用各自的许可证。
