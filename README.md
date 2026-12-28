# MyQR

A lightweight Windows screen barcode scanner built with **Rust** and **egui** (`eframe`).
Position the resizable see-through scan frame over any barcode on your screen to continuously decipher it and see what it means in plain English.

## Features

- **Built-in QR Code Generator (`Make` / `G`)**:
  - Toggle **`Make`** in the hover pill (or press `G`) to turn the magnifying glass lens itself into a crisp, phone-scannable QR code display (`TextureOptions::NEAREST`, EC level `M`, strict 4-module white quiet zone) while typing in the unfolded bottom card.
  - Supports **Text / URL** (with 1-click **Paste**) and **Wi-Fi** (`WPA/WPA2`, `WEP`, `Open`, `Hidden SSID`), plus native Windows **Copy Image** (`CF_DIB`) and **Save PNG** (`512+ px`).
  - Automatically pauses live scanning while generating and restores your prior state when you press `Esc` or click **`Scan`**.
- **Fun built-in & swappable frames**:
  - Default **Pixel Magnifier** (chunky pixel-art metallic/brass magnifying glass rim with glass glints, reactive status gem, and a pixelated hand gripping the handle) plus **Classic Reticle** — both compiled right into the binary so `myqr.exe` works standalone with zero external files.
  - Drop custom transparent-center `.png` files or folder packs (`frame.png` + optional `frame.json` & corner prop PNG) into `frames/` next to `myqr.exe` (or in the working directory), then pick them live from the top-bar **`Frame`** menu (`Reload` / `Open Folder`).
- **Resizable see-through scan frame**: Frameless, transparent, always-on-top viewfinder that you can drag like a loupe or resize from any edge or corner.
- **GPU-backed screen capture (`DXGI` + persistent `GDI` fallback)**:
  - Uses Windows DXGI Desktop Duplication (`IDXGIOutputDuplication`) with full-monitor staging cache and BGRA pre-fingerprinting so dragging the frame over static content takes sub-millisecond capture time.
  - Automatically falls back to a persistent zero-allocation GDI `BitBlt` capturer across multi-monitor seams, rotated displays, or RDP sessions.
  - Uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so screen capture reads only what lies behind the frame—never its own border or live barcode overlay.
- **High-speed progressive 1D & 2D decoding (`rqrr` + `rxing`)**:
  - **Fast live pass (~40 Hz)**: `rqrr` pure-Rust QR pre-pass + reusable `rxing::MultiFormatReader` with automatic HiDPI downscaling and `All` / `2D` / `1D` top-bar format filter.
  - **Settled deep pass** (runs once when the viewfinder stops moving): full-res `TryHarder`, `GlobalHistogramBinarizer`, dark-mode inverted support, 2× bilinear upscale for tiny codes, and multi-barcode detection.
  - **2D**: QR Code, Micro QR, Data Matrix, Aztec, PDF417, MaxiCode
  - **1D**: EAN-13, EAN-8, UPC-A, UPC-E, Code 128, Code 39, Code 93, ITF (including ITF-14), Codabar, GS1 DataBar
- **Smart meaning interpreter**:
  - Website URLs (protocol, domain, path, query breakdown, HTTP/Punycode warnings, one-click open)
  - Wi-Fi credentials (`WIFI:` SSID, encryption, masked/copyable password, hidden flag)
  - Contacts (vCard & MECARD)
  - 2FA Authenticator keys (`otpauth://totp` / `hotp`, masked/copyable secret)
  - Email (`mailto:` / `MATMSG:`), Phone (`tel:`), SMS (`sms:` / `smsto:`), Location (`geo:` + Open in Maps), Calendar events (`VEVENT`), Payment URIs, JSON payloads
  - Retail & Books (EAN-13 / UPC-A / ISBN-13 with GS1 country lookup, ISBN-10 conversion, and Mod-10 check digit validation)
- **Session history & low CPU**: Skips decoding when the pixels behind the viewfinder haven't changed.

## Controls & Shortcuts

| Control | Action |
|---|---|
| Drag top bar or inside viewfinder | Move scan frame |
| Drag any edge or corner | Resize scan frame |
| Drag divider above result panel | Resize viewfinder vs. details panel |
| `G` | Toggle QR Code Generator (`Make`) |
| `Space` | Pause / Resume live scanning |
| `C` | Copy raw decoded payload |
| `Esc` | Exit generator / clear current result |

## Build & Run (Single Standalone `.exe`)

MyQR is configured with static CRT linking (`+crt-static` in `.cargo/config.toml`), so the release build outputs a **single self-contained `MyQR.exe`** with zero external DLL or VC++ Redistributable requirements (only standard Windows OS libraries):

```powershell
cargo build --release
```

Run the standalone executable directly (or copy `target\release\MyQR.exe` anywhere on Windows):

```powershell
.\target\release\MyQR.exe
```

Optional custom frames: create or drop a `frames/` folder next to `MyQR.exe` (or click **Frame → Open Folder** inside the app).

Run tests:

```powershell
cargo test
```
