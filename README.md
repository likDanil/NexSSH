<p align="center">
  <img src="desktop/icons/128x128.png" width="88" alt="NexSSH">
</p>

<h1 align="center">NexSSH</h1>

<p align="center">
  SSH sessions, local terminals and S3 buckets in one window for Windows x64.<br>
  <a href="https://github.com/likDanil/NexSSH/releases/latest"><b>Download NexSSH</b></a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

![NexSSH 2.0.0 with three SSH tabs, application logs and the SFTP file browser](docs/screenshots/session-en.png)

## Getting started

[**NexSSH 2.0.2**](https://github.com/likDanil/NexSSH/releases/tag/v2.0.2) is the latest stable release of the native Rust and GPUI client.
Download the Windows x64 installer from [Releases](https://github.com/likDanil/NexSSH/releases/latest) and run it.
Each release includes a `SHA256SUMS.txt` file for verifying the download.

1. Choose **Add Server** or import an existing SSH config file. Group servers by environment and assign colors to distinguish them.
2. Click a server to connect. Next time, click its name to return to the last active tab, click the session count to choose a tab, or **Ctrl+click** to open another connection.
3. Press **Ctrl+Shift+E** to browse the server over SFTP beside the terminal. Drag files between NexSSH and Windows Explorer, or open them in your preferred editor.

**Upgrading from 1.x?** Finish active commands and transfers before running the installer. It restarts NexSSH and upgrades your profile in place. Servers and host keys stay in `%APPDATA%\NexSSH`, and passwords stay in the OS credential store. On first launch, the new client imports your preferences into `gpui-settings.json` and keeps the original files.

## Working across sessions

- **Reconnect after a network drop.** Set a retry policy per server. The same tab keeps its scrollback. Reconnecting starts a fresh shell without replaying commands, including login commands.
- **Find a line in a long log.** Search the terminal and scrollback by case, whole word or regular expression. Ctrl+click an HTTP or HTTPS link to open it.
- **Check server load.** Hover over CPU, memory or disk usage in the status bar to see the last minute of samples. You can configure monitoring per server.
- **Track prompts.** Open the bell to see pending requests and command results. Terminal notification rules can flag a prompt, highlight the taskbar or switch to the tab that needs input.
- **Work with S3.** Hover over **Add Server** and choose the S3 bucket option. Enter the endpoint, region and credentials. Leave the bucket name blank to list available buckets if your provider allows it. Open a bucket in its own tab to search objects, preview text and images or transfer folders.

## Keyboard shortcuts

| Action | Windows |
| --- | --- |
| Quick Connect | `Ctrl+Shift+T` |
| Open a local terminal | `Ctrl+T` |
| Search terminal history | `Ctrl+Shift+F` |
| Toggle the SFTP panel | `Ctrl+Shift+E` |
| Reconnect the current tab | `Ctrl+Shift+R` |
| Open settings | `Ctrl+,` |

<details>
<summary>Appearance and settings</summary>

Search settings by name, choose a theme and adjust the terminal font, size and line height.

![General settings in NexSSH 2.0.0 with theme previews and terminal font controls](docs/screenshots/settings-en.png)

</details>

## AI agents and MCP

Open **Settings → AI agents** to enable MCP and choose what to share. Restart your AI client after enabling MCP so it picks up the tools. For ChatGPT on the web, configure **OpenAI Secure MCP Tunnel** in the same section.

- An agent can use an authorized SSH tab and keep its working directory between commands. Command execution and local Windows terminal access have separate permissions.
- To share an S3 bucket, give it an AI name. An empty name disables access. Set a starting folder to limit the scope, or enable read-only mode. Creating, uploading, downloading and deleting objects each require confirmation.
- Review requests in the activity center and inspect command output in the AI commands panel.

## Build from source

On Windows x64, install [Rust with the MSVC toolchain](https://rustup.rs/), Visual Studio Build Tools with **Desktop development with C++**, and the Windows SDK. Run these commands in PowerShell.

```powershell
git clone https://github.com/likDanil/NexSSH.git
Set-Location NexSSH
.\scripts\build-gpui.ps1 -Run
```

The script builds `gpui\target\release\nexssh-gpui.exe`, runs unit tests and opens a test window with a temporary profile. `-Run` launches the client after the checks pass. See the [GPUI guide](gpui/README.md) for isolated profiles, SSH loopback tests and screenshot checks.

[NexSSH 2.0.2](docs/releases/2.0.2.md) adds optional startup at Windows sign-in. In **Settings → General**, choose whether to open the window, minimize it to the taskbar or start in the system tray.

[Legacy 1.x documentation](https://github.com/likDanil/NexSSH/blob/v1.5.1/README.md) · [Report an issue](https://github.com/likDanil/NexSSH/issues/new) · [MIT license](LICENSE)
