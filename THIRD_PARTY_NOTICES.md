# Third-party components

PortShunt is an independent Rust application. The proxy engines below are
separate executable programs included in supported builds. Their source and
license terms remain with their respective projects.

| Component | Version | License | Project |
| --- | --- | --- | --- |
| mihomo | v1.19.34 | GPL-3.0 | [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo/tree/v1.19.34) |
| Xray-core | v26.11.9 | MPL-2.0 | [XTLS/Xray-core](https://github.com/XTLS/Xray-core/tree/v26.11.9) |

The corresponding license texts are included in `resources/cores/`. The
compressed executables are upstream release builds. Packaging verifies the original hashes and re-signs each bundled helper for macOS. Windows builds verify the pinned archive checksums in `scripts/prepare-windows.py` before embedding the executables. The
source corresponding to each bundled engine version is available at the tagged
source links above.

The application uses Rust crates including Axum (MIT), Tauri and tauri-plugin-global-shortcut (Apache-2.0/MIT),
Serde (Apache-2.0/MIT), Reqwest (Apache-2.0/MIT), local-ip-address (MIT/Apache-2.0), and related transitive
components. Their licenses are supplied by the Rust package registry.

The dashboard globe uses public domain [Natural Earth 1:110m land polygons](https://www.naturalearthdata.com/downloads/110m-physical-vectors/110m-land/) sampled by `scripts/draw-globe.cjs`. Its routes illustrate the interface and do not represent live connections.

Geographic data is fetched on demand from [MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat).
The application verifies the published SHA-256 digests of `geoip.dat`, `geosite.dat`, and `GeoLite2-ASN.mmdb`.
The installers do not bundle these databases. Refer to the upstream repository for data sources and attribution.

Online exit checks use address-only replies from icanhazip.com and ident.me.
The [DROP datasets](https://www.spamhaus.org/blocklists/do-not-route-or-peer/)
are copyright The Spamhaus Project SLU, subject to the [DROP terms](https://www.spamhaus.org/drop/terms/).
The app caches the original files with their metadata, not individual IP lookup results.
These lists are not included in the installers.

### Interface controls

The desktop application and website bundle [Liquid Glass UI](https://github.com/bilalgursen/liquid-glass/tree/eb79ea775ff7f099145a2731c4468dc756337fbf/src/components/liquid-glass) by Bilal Abdullah Gürşen (MIT).
The source files used by PortShunt are copied unchanged under `ui/components/liquid-glass/`.
React, React DOM and Scheduler (MIT), UI SDK (Apache-2.0), Tailwind CSS (MIT)
and the controls' license texts are distributed in [glass-licenses.txt](frontend/glass-licenses.txt).

The subscription editor bundles js-yaml (MIT) and lucide-react (ISC and MIT). Their license texts are also included in the desktop bundle.
