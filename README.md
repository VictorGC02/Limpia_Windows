<div align="center">

# 🧹 WClean *(Limpia Windows)*

**Ultra-lightweight, native 64-bit Windows 11 cleanup, maintenance & hardware monitoring tool built in Rust.**

[![Release](https://img.shields.io/badge/release-v1.0.0_(Early)-f59e0b?style=for-the-badge)](https://github.com/VictorGC02/WClean/releases)
[![Platform](https://img.shields.io/badge/Windows_11-x64_Native-0078D4?style=for-the-badge&logo=windows11&logoColor=white)](#)
[![Built With](https://img.shields.io/badge/Rust-Win32_%2F_Direct2D-DEA584?style=for-the-badge&logo=rust&logoColor=black)](#)
[![Portable](https://img.shields.io/badge/Portable-~1_MB_EXE-10b981?style=for-the-badge)](#)

*No Electron. No WebView2. No WMI bloat. Just a single ~1 MB portable executable with hardware-accelerated visuals.*

</div>

---

> [!WARNING]
> **Early & Experimental Release — Expect Bugs!**
>
> Even though this is tagged `v1.0.0` (marking the full rewrite from PowerShell to native Rust), **WClean is still in a very early stage of development**. It has only been tested on limited hardware so far and **will likely have UI glitches, sensor quirks, edge-case bugs, or unexpected behavior** on other Windows 11 setups.
>
> * Use at your own risk, especially the **Deep** profile.
> * Want to test it safely first? Enable **Simulation Mode (Dry-Run)** via Developer Options (`Ctrl + Shift + D`).
> * Found a bug or crash? Please report it in [Issues](https://github.com/VictorGC02/WClean/issues).

---

## ✨ Highlights

* ⚡ **Fast & Tiny:** Single standalone 64-bit `.exe` (~1 MB) with instant startup and zero external dependencies.
* 🖥️ **Smooth High-Refresh UI:** Hardware-accelerated Direct2D interface supporting up to **240 Hz** animations, crisp DPI scaling on 1440p/4K displays, and near-0% CPU/GPU usage while idle.
* 🎨 **Native Windows 11 Look:** Automatically matches your Windows 11 Dark/Light theme (with manual override in Options).
* 🧵 **Smart Multi-Threading:** Scales cleanup threads automatically based on current CPU load, with instant cancellation and adaptive ETA.
* 📊 **Live Hardware & NVMe SMART:** Real-time CPU, RAM, GPU, and Disk usage plus direct NVMe drive health (wear, spare, temperature, data written, power-on hours) without WMI overhead.
* 🌍 **Auto-Language (EN / ES):** Detects your Windows display language on first launch and switches live between English and Spanish (UI, Activity Log, and Changelog).

---

## 🗂️ Cleaning Profiles

| Profile | Tasks | Est. Time | What It Does |
| :--- | :---: | :---: | :--- |
| 🟢 **Basic** | `2 / 12` | `~7 s` | **Quick & safe.** Cleans user temp folders (`>12h`) and light user caches (thumbnails, icons, web/UWP temp). Zero system changes. |
| 🔵 **Standard** *(Recommended)* | `7 / 12` | `~40 s` | **Everyday maintenance.** Adds Windows temp/WER/Delivery Optimization caches, Recycle Bin & DNS flush, reversible Windows Update cache cleanup, SSD `TRIM` + SMART check, NTFS & Firewall checks. |
| 🟠 **Deep** *(Advanced)* | `12 / 12` | `~10 min` | **Full system overhaul** *(asks for confirmation)*. Adds preventive Registry backup, `DISM` health & WinSxS cleanup, `SFC /scannow`, WMI/Winsock checks, and a read-only file integrity scan. |

---

## 🛡️ Built-In Safety

* **Protected by Default:** Never deletes GPU shader caches (NVIDIA, AMD, Intel, DirectX) or crash dumps (`Minidump`, `CrashDumps`).
* **No Symlink Traps:** Skips symlinks and directory junctions strictly before touching any folder.
* **Simulation Mode (Dry-Run):** Press `Ctrl + Shift + D` to unlock Developer Options and preview any cleaning profile without deleting a single file.

---

## 📥 Download & Usage

1. Grab the latest portable `.zip` from the [**Releases**](https://github.com/VictorGC02/WClean/releases) page.
2. Extract `LimpiaWindows.exe` anywhere you want.
3. Run it (requests Administrator privileges via UAC for system caches, NVMe SMART reading, and DISM/SFC).

> **Shortcuts:** `Ctrl + Shift + D` toggles Developer Options (Simulation Mode) · `⚙` opens Theme, Language, Logs & Changelog · `Esc` closes popups.

---

## 🛠️ Build from Source

**Requirements:** Windows 11 (x64), [Rust (`x86_64-pc-windows-msvc`)](https://rustup.rs/), and [Visual Studio 2022 Build Tools](https://visualstudio.microsoft.com/downloads/) (C++ workload + Windows 11 SDK).

```powershell
git clone [https://github.com/VictorGC02/WClean.git](https://github.com/VictorGC02/WClean.git)
cd WClean
cargo build --release
```

The compiled binary will be generated at `target\release\LimpiaWindows.exe`.

---

## 🚧 Known Limitations

* **Drive Health (SMART):** Direct NVMe queries may fall back to `N/A` on SATA, RAID, USB enclosures, or certain storage controllers.
* **GPU Usage:** Relies on Windows GPU performance counters, which can behave inconsistently on some multi-GPU (iGPU + dGPU) or driver setups.
* **Scaling & Multi-Monitor:** Visual edge cases may still appear on non-standard DPI scales.

Feedback, bug reports, and contributions are welcome via [GitHub Issues](https://github.com/VictorGC02/WClean/issues).
