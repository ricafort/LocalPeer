# LocalPeer 24/7 Home Server Deployment Manifests

Ready-to-use 1-click deployment packages for always-on Mini PCs, NAS appliances, and sovereign home server OS ecosystems:

- **CasaOS / ZimaOS (ZimaBoard, ZimaBlade, ZimaCube):** [`casaos/localpeer/`](./casaos/localpeer/)
  - In CasaOS / ZimaOS, open **App Store → Custom Install → Import** and upload [`casaos/localpeer/docker-compose.yml`](./casaos/localpeer/docker-compose.yml), or submit directly to `IceWhaleTech/CasaOS-AppStore` via [`APP_STORE_PR_GUIDE.md`](./APP_STORE_PR_GUIDE.md).
- **Umbrel (`umbrelOS` / Umbrel Home):** [`umbrel/localpeer/`](./umbrel/localpeer/)
  - Includes `umbrel-app.yml` (`manifestVersion: 1.1` + Umbrel 2.0 `environment:` settings), `docker-compose.yml` (`user: "1000:1000"`), and `data/vault/.gitkeep` ready for `getumbrel/umbrel-apps` submission via [`APP_STORE_PR_GUIDE.md`](./APP_STORE_PR_GUIDE.md).
- **Self-Hosted `iroh-relay 1.5` (Community / Corporate NAT-Fallback Relay):** [`iroh-relay/docker-compose.yml`](./iroh-relay/docker-compose.yml) + [`iroh-relay/iroh-relay.toml.example`](./iroh-relay/iroh-relay.toml.example)
  - Copy `iroh-relay.toml.example` to `iroh-relay.toml`, set your `hostname` + `contact` (ports `80/tcp`, `443/tcp`, `7842/udp`), run `docker compose up -d`, then point LocalPeer to it in **Studio → 6. Customization → Network Scale** or via `--relay-url https://relay.yourdomain.com`.
- **Standard Docker Compose (UGREEN NASync, Synology, TrueNAS, Ubuntu/Debian Mini PC, Raspberry Pi):** Use the root [`docker-compose.yml`](../docker-compose.yml):
  ```bash
  MIRROR_CHANNEL=<YOUR_64_HEX_CHANNEL_ID> PIN_BUDGET_GB=100 docker compose up -d
  ```

For recommended low-wattage hardware (Apple Mac mini M4, Intel N100/N150 Mini PCs, UGREEN NASync, and AMD Strix Halo Mini AI PCs), read **[docs/HARDWARE_GUIDE.md](../docs/HARDWARE_GUIDE.md)**.
