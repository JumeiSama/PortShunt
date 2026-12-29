# PortShunt · Multiport proxy for Clash

<a href="https://portshunt.luxsylva.tech/en/"><img src="docs/assets/mark.svg" width="76" height="76" align="right" alt="PortShunt" /></a>

[简体中文](README.md) · [Website](https://portshunt.luxsylva.tech/en/) · [Download](#download) · [Routing demo](https://portshunt.luxsylva.tech/en/#demo) · [Screenshots](https://portshunt.luxsylva.tech/en/preview/) · [Releases](https://github.com/JumeiSama/PortShunt/releases)

PortShunt is an open-source desktop **multiport proxy manager** for Windows, macOS and Linux. Run several Clash nodes at once and give each browser profile, terminal or app its own HTTP or SOCKS5 port. Change the system proxy for the rest of your apps while keeping those port assignments in place.

The app includes mihomo and supports English and Simplified Chinese. Bring your own nodes or subscriptions. PortShunt does not sell VPN access, supply proxy servers or guarantee a unique public IP.

## Download

Choose a [PortShunt 1.0.17 release asset](https://github.com/JumeiSama/PortShunt/releases/tag/v1.0.17) and compare its SHA-256 checksum with the matching `.sha256` file.

| Platform | x64 | ARM64 | Installation notes |
| --- | --- | --- | --- |
| [Windows](https://portshunt.luxsylva.tech/en/windows/) | [x64 EXE](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.17/PortShunt_1.0.17_windows_x64_setup.exe) | [ARM64 EXE](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.17/PortShunt_1.0.17_windows_arm64_setup.exe) | The installers have no publisher signature. |
| [macOS](https://portshunt.luxsylva.tech/en/macos/) | — | [Apple Silicon DMG](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.17/PortShunt_1.0.17_arm64_adhoc.dmg) | Apple Silicon only. The app is signed ad hoc and has not been notarized by Apple. |
| [Linux](https://portshunt.luxsylva.tech/en/linux/) | [amd64 DEB](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.17/PortShunt_1.0.17_linux_amd64.deb) | [arm64 DEB](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.17/PortShunt_1.0.17_linux_arm64.deb) | Debian-based desktop with WebKitGTK 4.1. System proxy and PAC use GNOME settings. |

**Verify both Linux builds and Windows ARM64 on your own device.** The maintainer lacks matching hardware. Test installation, startup, port forwarding and network restoration after quitting before relying on these builds.

Before updating, export an [encrypted backup](https://portshunt.luxsylva.tech/en/multiportproxy/#rust) and record important port assignments. Quit the app completely before installing manually.

## What's new in 1.0.17

- Test a single node or the current dashboard route during a group test. The newer result takes priority for the same node and URL. Canceling the batch leaves individual tests running.
- Manual tests of the standard gstatic 204 URLs can retry a failed or stalled first request once within the original eight seconds.
- Switching a manual group keeps existing connections on their original route and uses the new choice for new connections. The system proxy switch and list stay in place.
- Enable **Settings → General → Startup and background activity → Restore system proxy on startup** to resume the system proxy if it was on at exit. To launch automatically after signing in, also enable **Open PortShunt at login**. Both settings default to off. TUN, LAN sharing and multi-port proxy stay off.
- The IP check selector fits the selected label. A successful subscription refresh leaves the updated time in place and clears the progress message. Warnings and errors stay visible.

## Use two Clash nodes simultaneously

1. Open Subscriptions and import a Clash URL, a local YAML profile or supported node links. Keep URLs and QR codes private.
2. Under Port proxy → All nodes, select two nodes and click Add ports. They can come from [different subscriptions](https://portshunt.luxsylva.tech/en/clash-multiple-nodes/).
3. Check the numbers in Selected nodes and turn on **Multi-port proxy** in the sidebar. You can leave system proxy and TUN off for this example.
4. Enter a different local address in each app. Replace these sample numbers with your own ports.

| Browser profile | Protocol | Host | Local port | Example node |
| --- | --- | --- | --- | --- |
| A | SOCKS5 | `127.0.0.1` | `20001` | Hong Kong 01 |
| B | HTTP | `127.0.0.1` | `20002` | Tokyo 02 |

Each port accepts either protocol. Open a new connection from each app, filter Live connections by local port and check the actual outbound node. Use Port health to compare public addresses. Two different nodes may share one upstream IP.

[Detailed setup](https://portshunt.luxsylva.tech/en/multiportproxy/) · [Build a proxy URL and test command](https://portshunt.luxsylva.tech/en/multiportproxy/#address) · [Edge and Firefox](https://portshunt.luxsylva.tech/en/browser-ip/) · [Browser profiles and LAN access](https://portshunt.luxsylva.tech/en/browser-proxy/)

## Test a local proxy port

**Which port goes in my app?** For a fixed node, use its local port in Selected nodes, such as `20001`. The system proxy defaults to `7890`. PortShunt reads the upstream server port from your subscription. [Compare the port numbers](https://portshunt.luxsylva.tech/en/port-proxy/#which-port)

Use `curl.exe` in Windows PowerShell. Choose a test destination you can access. A successful HTTP CONNECT only confirms that the tunnel opened. Check the final response as well.

```sh
# Ignore personal curl preferences so the check uses the specified HTTP listener.
curl --disable --noproxy localhost --max-time 15 --head --proxy http://127.0.0.1:20001 https://example.com/

# Let the SOCKS5 proxy resolve the destination hostname for this request.
curl --disable --noproxy localhost --max-time 15 --head --proxy socks5h://127.0.0.1:20002 https://example.com/
```

If the connection is refused, confirm the listener and check for a port conflict. If it times out, look for the connection in PortShunt and test the selected node. [Troubleshoot HTTP and SOCKS5](https://portshunt.luxsylva.tech/en/port-proxy/)

## Routing and privacy

- **Fixed ports** keep the same local number when you rebind to another available node. A missing node leaves its port reserved and blocks forwarding until you confirm a replacement. Check whether your app falls back to a direct connection.
- **System proxy and TUN** share rules and groups. Use TUN for traffic routed through a virtual interface. Enabling it can briefly reconnect active ports. [Proxy vs VPN](https://portshunt.luxsylva.tech/en/proxy-vs-vpn/) · [TUN and network recovery](https://portshunt.luxsylva.tech/en/tun/)
- **Clash profiles** can include external providers, rule sets and local attachments. Preview changes before refreshing manually. [Clash YAML and routing rules](https://portshunt.luxsylva.tech/en/providers/) · [Compatibility notes](COMPATIBILITY.md#english-quick-checks)
- **LAN sharing** is optional. The dashboard LAN proxy accepts connections without a password. Fixed-port sharing has separate controls. Restrict access to trusted devices and disable sharing when done.

## Development and support

Build with Rust stable, Tauri 2, Node.js and Python 3. See the [build instructions](README.md#本机开发) and [platform workflows](.github/workflows) for prerequisites. The app code uses the [MIT license](LICENSE). The bundled [mihomo core](resources/cores/mihomo-LICENSE.txt) and other components have their own [license terms](THIRD_PARTY_NOTICES.md).

When [reporting a problem](https://github.com/JumeiSama/PortShunt/issues), include the app version, OS, architecture, entry point and steps to reproduce. Redact subscription URLs, QR codes, credentials, node addresses and public IPs from logs and screenshots.
