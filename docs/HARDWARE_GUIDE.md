# LocalPeer 24/7 Seedbox & Mini AI PC Hardware Guide

LocalPeer runs on **any Windows, macOS, or Linux PC you already own**—you never need to buy new hardware to get started.

However, if you want your channel and videos online **24/7** even when your main editing workstation is turned off (without paying monthly cloud hosting fees), a quiet, power-efficient Mini PC, Mac mini, or NAS uses less electricity than a single LED light bulb (**\$8–\$25/year**).

---

## Quick Comparison: Best 24/7 Machines for LocalPeer

*Yearly electricity cost estimated at \$0.20/kWh running 24 hours a day, 365 days a year.*

| Category | Example Hardware | Typical Idle Draw | Yearly Power Cost | Hardware AV1 Video | Best For |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Best Ultra-Quiet Studio + Seedbox** | **Apple Mac mini M4** (16GB–32GB + USB4/Thunderbolt NVMe) | **4W – 5W** *(+6W ext. SSD)* | **~\$9 / yr** | Apple VideoToolbox (12–20W active) | Creators who edit on macOS & want silent 24/7 seeding + fast local Whisper |
| **Best Budget 24/7 Seedbox** | **Intel N100 / N150 Mini PC** *(Beelink EQ13/EQ14, GMKtec NucBox G3/G5)* | **6W – 10W** | **~\$15 / yr** | Intel Quick Sync (10-bit AV1) | Affordable (\$150–\$230) dedicated `localpeerd` seedbox on Ethernet |
| **Best Multi-TB Video Archive** | **UGREEN NASync** *(DXP2800 / DXP4800+)* or **ZimaCube / ZimaBoard** | **10W – 18W** *(+4W/HDD)* | **~\$25 – \$40 / yr** | Intel Quick Sync + Native Docker | Large 4K YouTube back-catalog archives (10 TB – 80 TB RAID) |
| **Ultimate Local AI Creator Box** | **AMD Ryzen AI Max+ 395 ("Strix Halo")** *(GMKtec EVO-X2, Minisforum MS-S1 Max, Framework Desktop)* | **12W – 25W** | **~\$30 / yr** | AMD RDNA 3.5 VCN (AV1) | 128GB–192GB unified RAM running 4K Studio + Whisper + 70B+ local AI agents 24/7 |
| **Already Own a Raspberry Pi?** | **Raspberry Pi 4 / 5** + USB SSD | **3W – 6W** | **~\$8 / yr** | Lightweight seeding (`localpeerd`) | Pure P2P `iroh-blobs` co-seeding (`--mirror <CHANNEL_ID>`) |

---

## 1-Click 24/7 Deployment Options

### Option 1 — Docker Compose (Linux Mini PC, UGREEN NASync, Synology, TrueNAS, Raspberry Pi)
```bash
MIRROR_CHANNEL=<YOUR_64_HEX_CHANNEL_ID> PIN_BUDGET_GB=100 docker compose up -d
```

### Option 2 — CasaOS / ZimaOS (ZimaBoard, ZimaBlade, ZimaCube)
Import our ready-to-use CasaOS / ZimaOS stack directly from [deploy/casaos/localpeer/docker-compose.yml](../deploy/casaos/localpeer/docker-compose.yml) (click **App Store → Custom Install → Import**).

### Option 3 — Umbrel (`umbrelOS` / Umbrel Home)
Deploy the Umbrel manifest in [deploy/umbrel/localpeer/](../deploy/umbrel/localpeer/)—ideal if you already run a 24/7 home server with Bitcoin Lightning (`BOLT 12` SuperChats work seamlessly!).

### Option 4 — Direct Native Binary (Windows Mini PC / Mac mini / Linux)
```bash
localpeerd --vault ./seedbox start --pin-budget-gb 100 --mirror <YOUR_64_HEX_CHANNEL_ID>
```
Then pair it from your main PC in **LocalPeer Studio → Customization → Pair & Sync to Your 24/7 Headless Seedbox** so every new upload pushes straight to your always-on box over `iroh 1.5`.

### Optional: Turn Your Seedbox Into a Zero-Install Web Watch Portal (`--public-web`)
Want viewers on **iPhone, Android, Chrome, or Safari** to watch instantly without installing LocalPeer? Add `--public-web` and your HTTPS domain:
```bash
localpeerd --vault ./seedbox start \
  --pin-budget-gb 100 \
  --mirror <YOUR_64_HEX_CHANNEL_ID> \
  --public-web 0.0.0.0:4780 \
  --public-base-url https://videos.yourdomain.com
```
Expose port `4780` safely over HTTPS with **Cloudflare Tunnel**, **Tailscale Funnel**, **Caddy**, or **Nginx**, then paste `https://videos.yourdomain.com` into **Studio → 6. Customization → Zero-Install Web Links**. Both `/watch/<slug>` and `/watch/<slug>.html` serve instant HTML5 playback, OpenGraph preview cards, `/rss.xml`, and ActivityPub discovery — while keeping your private `LP1-...` key off the seedbox.

### Home-ISP Upload Cap & Remote `irpc 1.0` Management (`v0.8.0+`)
- **Protect Residential Uplink Speed:** Pass `--max-upload-mbps <N>` (or set `LOCALPEER_MAX_UPLOAD_MBPS=<N>` in Docker / Umbrel / CasaOS). A good rule of thumb is **60–75% of your ISP upload speed** (e.g., `15` Mbps on a 25 Mbps cable uplink, or `0` = unlimited on symmetric fiber).
- **Zero-SSH Remote Control (`localpeer/rpc/1`):** Authorize your workstation once with:
  ```bash
  localpeerd --vault ./seedbox device-sync authorize \
    --device-key <WORKSTATION_64_HEX_CHANNEL_ID> --name "Studio PC" --role seedbox
  ```
  Then inspect status, adjust budgets/upload caps, mirror channels, and view disputes straight from **Studio → 6. Customization → Inspect Live Status (`irpc`)** or `localpeerd remote --peer <SEEDBOX_ID> status`.

---

## Storage Sizing Tips for Creators
- **100 videos (1080p AV1, ~15 min each):** ~30–60 GB (fits easily on any 256 GB NVMe SSD).
- **500 videos (4K AV1 / HEVC):** ~500 GB – 2 TB (pair a Mac mini or N150 Mini PC with a 2 TB–4 TB NVMe SSD).
- **Full YouTube Takeout Master Archive (1,000+ raw 4K masters):** 8 TB – 40 TB (use a 2-bay or 4-bay Docker NAS like UGREEN NASync or ZimaCube).
