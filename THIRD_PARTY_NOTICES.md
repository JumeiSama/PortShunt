# Third-party components

PortShunt is an independent Rust application. The bundled proxy engine runs as a separate executable.

| Component | Version | License | Project |
| --- | --- | --- | --- |
| mihomo | v1.19.35 | GPL-3.0 | [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo/tree/v1.19.35) |

The corresponding [license](resources/cores/mihomo-LICENSE.txt) and tagged upstream source are linked here.
[scripts/prepare-core.py](scripts/prepare-core.py) checks the pinned SHA-256 digest of each release archive
and verifies the native executable format and architecture. macOS packaging signs the bundled helper
before signing the application.

The application uses Rust crates including Axum (MIT), Tauri and its deep-link, single-instance, updater and global-shortcut plugins (Apache-2.0/MIT),
Serde (Apache-2.0/MIT), Reqwest (Apache-2.0/MIT), local-ip-address (MIT/Apache-2.0), and related transitive
components. Their licenses are supplied by the Rust package registry.

The dashboard globe uses public domain [Natural Earth 1:110m land polygons](https://www.naturalearthdata.com/downloads/110m-physical-vectors/110m-land/) sampled by `scripts/draw-globe.cjs`. Its routes illustrate the interface and do not represent live connections.

Geographic data is fetched on demand from [MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat).
The application verifies the published SHA-256 digests of `geoip.dat`, `geosite.dat`, and `GeoLite2-ASN.mmdb`.
The installers do not bundle these databases. Refer to the upstream repository for data sources and attribution.

The dashboard includes [Circle Flags](https://github.com/HatScripts/circle-flags) by HatScripts, distributed under the [MIT license](frontend/flags-license.txt). The SVGs in `frontend/regions.css` are bundled locally. Region codes in `src/regions.txt` were exported using the system ICU country list and ISO3 country names.

Online exit checks use address-only replies from icanhazip.com and ident.me. IPQuery reports the visitor’s region. When unavailable, the app requests the same kind of self-lookup from api.country.is without sending an IP as a parameter.
The [DROP datasets](https://www.spamhaus.org/blocklists/do-not-route-or-peer/)
are copyright The Spamhaus Project SLU, subject to the [DROP terms](https://www.spamhaus.org/drop/terms/).
The app caches the original files with their metadata, not individual IP lookup results.
These lists are not included in the installers.

### Interface controls

The desktop application bundles [Liquid Glass UI](https://github.com/bilalgursen/liquid-glass/tree/eb79ea775ff7f099145a2731c4468dc756337fbf/src/components/liquid-glass) by Bilal Abdullah Gürşen (MIT).
PortShunt adapts the switch, segmented control and button in `ui/components/liquid-glass/` to use fixed-size CSS controls and a sliding highlight. The original license is retained.
React, React DOM and Scheduler (MIT), UI SDK (Apache-2.0), Tailwind CSS (MIT)
and the controls' license texts are distributed in [glass-licenses.txt](frontend/glass-licenses.txt).

The subscription editor bundles js-yaml (MIT) and lucide-react (ISC and MIT). Their license texts are also included in the desktop bundle.

Subscription QR images are encoded and decoded locally with qrcode, dijkstrajs and jsQR.
The [QR component licenses](frontend/qr-licenses.txt) are distributed with the app.
