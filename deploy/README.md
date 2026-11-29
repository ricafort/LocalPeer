# LocalPeer 24/7 Home Server Deployment Manifests

Ready-to-use 1-click deployment packages for always-on Mini PCs, NAS appliances, and sovereign home server OS ecosystems:

- **CasaOS / ZimaOS (ZimaBoard, ZimaBlade, ZimaCube):** [`casaos/localpeer/docker-compose.yml`](./casaos/localpeer/docker-compose.yml)
  - In CasaOS / ZimaOS, open **App Store → Custom Install → Import** and upload `docker-compose.yml`.
- **Umbrel (`umbrelOS` / Umbrel Home):** [`umbrel/localpeer/`](./umbrel/localpeer/)
  - Includes `umbrel-app.yml` + `docker-compose.yml` compatible with Umbrel Community App Stores and Official App Store submission.
- **Standard Docker Compose (UGREEN NASync, Synology, TrueNAS, Ubuntu/Debian Mini PC, Raspberry Pi):** Use the root [`docker-compose.yml`](../docker-compose.yml):
  ```bash
  MIRROR_CHANNEL=<YOUR_64_HEX_CHANNEL_ID> PIN_BUDGET_GB=100 docker compose up -d
  ```

For recommended low-wattage hardware (Apple Mac mini M4, Intel N100/N150 Mini PCs, UGREEN NASync, and AMD Strix Halo Mini AI PCs), read **[docs/HARDWARE_GUIDE.md](../docs/HARDWARE_GUIDE.md)**.
