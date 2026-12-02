<div align="center">

# 🧹 Limpia Windows <sub>(Windows Cleaner)</sub>

**Ultra-lightweight, native 64-bit Windows 11 cleanup, maintenance & hardware monitoring tool built in Rust.**

[![Release](https://img.shields.io/badge/Release-v1.3.4-10b981?style=flat-square)](https://github.com/VictorGC02/Limpia_Windows/releases)
![Platform](https://img.shields.io/badge/Windows_11-x64_Native-0078D4?style=flat-square&logo=windows11&logoColor=white)
![Built with](https://img.shields.io/badge/Rust-Win32_%2F_Direct2D-DEA584?style=flat-square&logo=rust&logoColor=black)
![Portable](https://img.shields.io/badge/Portable-~1.5_MB_EXE-10b981?style=flat-square)

*No Electron. No WebView2. No WMI bloat. Just a single ~1.5 MB portable executable with hardware-accelerated visuals.*

<!-- Add a screenshot of the app here (create docs/screenshot.png and uncomment):
<img src="docs/screenshot.png" alt="Limpia Windows main window" width="720">
-->

</div>

> [!NOTE]
> **Official v1.3.4 Release for Windows 11 (x64).**
> - Want to preview any cleanup safely without deleting files? Enable **Simulation Mode (Dry-Run)** under Developer Options (`Ctrl + Shift + D`).
> - Includes a built-in native updater with **direct ZIP download** (no browser needed) in **Options (`⚙`)**, steady **1 s (1 Hz)** live telemetry showing the hottest **DIMM 1..4** stick (via read-only PawnIO), and full Windows Update protection.
> - Feedback or issue to report? Open a ticket in [Issues](https://github.com/VictorGC02/Limpia_Windows/issues).

## ✨ Highlights

- **Fast & tiny:** single standalone 64-bit `.exe` (~1.5 MB) with instant startup and zero external dependencies.
- **Built-in native update checker:** checks GitHub Releases automatically on startup (6-hour cooldown, configurable toggle, and skip-version support) or manually from **Options (`⚙`)**.
- **Smooth high-refresh UI:** hardware-accelerated Direct2D interface with up to **240 Hz** animations, crisp DPI scaling on 1440p/4K displays and near-0% CPU/GPU usage while idle.
- **Native Windows 11 look:** automatically matches your Dark/Light theme, with manual override in Options.
- **Pure-native adaptive intelligence (zero ML dependencies):** before each run, analyzes run history, reports, Event Viewer signals, temperatures, and system health in `< 15 ms` to tune concurrency, skip chronically locked subpaths, and enable defensive low-impact protection automatically.
- **True Windows System Tray background mode:** hides the window cleanly from both taskbar and `Alt+Tab` with live progress tooltips, native context menu (`Open / Restore`, `Exit`), completion notification, and `0 FPS` rendering while hidden.
- **Strictly non-increasing countdown ETA:** **ChronoFlow v5** estimator calibrated per task so short runs (`Basic` and `Standard`) never jump upward mid-run.
- **Live hardware & NVMe SMART:** real-time CPU, RAM, GPU and disk usage, plus NVMe drive health and temperature shown exclusively on the **Drive Health** card without WMI overhead.
- **Auto-language (EN / ES):** detects your Windows display language on first launch and switches live between English and Spanish (UI, Activity Log and Changelog).

## 🗂️ Cleaning Profiles

| Profile | Tasks | Time | What it does |
| :--- | :---: | :---: | :--- |
| 🟢 **Basic** | `2/10` | `~6s` | **Quick & safe.** Cleans user temp folders (`>12h`) and light user caches (thumbnails, icons, web/UWP temp). Zero system changes. |
| 🔵 **Standard**<br>*Recommended* | `6/10` | `~25s` | **Safe everyday maintenance.** Adds Windows temp and WER reports (never touching Windows Update or `DeliveryOptimization`), Recycle Bin & DNS flush, SSD `TRIM` + NVMe SMART, and NTFS/Minidumps/Firewall checks. |
| 🟠 **Deep**<br>*Advanced* | `10/10` | `~3min` | **Non-destructive integrity suite** *(asks for confirmation).* Adds preventive Registry backup, **read-only** image verification (`DISM /CheckHealth` + `/ScanHealth`), **read-only** protected files check (`sfc /verifyonly`) + WMI, and parallel personal file integrity scanner v2. |

## 🛡️ Built-In Safety

- **Full Windows Update protection:** never stops `wuauserv`/`bits`/`cryptsvc`, never deletes `SoftwareDistribution` or `DeliveryOptimization`, never mutates `WinSxS`, and automatically skips DISM/SFC whenever `TrustedInstaller` or a real pending reboot is active.
- **Protected by default:** never deletes GPU shader caches (NVIDIA, AMD, Intel, DirectX) or crash dumps (`Minidump`, `CrashDumps`).
- **Symlink-proof & long-path ready:** native `\\?\` extended-path support (`>260` chars), safe bottom-up empty folder pruning, and per-file reparse-point checks before every operation.
- **Simulation Mode (Dry-Run):** press `Ctrl + Shift + D` to unlock Developer Options and preview any cleaning profile without deleting a single file.

## 📥 Download & Usage

1. Grab the latest portable `.zip` from the [**Releases**](https://github.com/VictorGC02/Limpia_Windows/releases) page.
2. Extract `LimpiaWindows.exe` anywhere you want.
3. Run it. It requests Administrator privileges via UAC for system caches, NVMe SMART reading and DISM/SFC.

**Shortcuts & controls**

| Key / Control | Action |
| :--- | :--- |
| `Ctrl + Shift + D` | Toggle Developer Options (Simulation Mode) |
| `⚙` | Open Theme, Language, Logs & Changelog |
| `Esc` | Close popups |

## 🛠️ Build from Source

**Requirements**

- Windows 11 (x64)
- [Rust](https://rustup.rs/) with the `x86_64-pc-windows-msvc` toolchain
- [Visual Studio 2022 Build Tools](https://visualstudio.microsoft.com/downloads/) (C++ workload + Windows 11 SDK)

```powershell
git clone https://github.com/VictorGC02/Limpia_Windows.git
cd Limpia_Windows
cargo build --release
```

The compiled binary will be generated at `target\release\LimpiaWindows.exe`.

## 🚧 Known Limitations

- **Drive Health (SMART):** direct NVMe queries may fall back to `N/A` on SATA, RAID, USB enclosures or certain storage controllers.
- **GPU usage:** relies on Windows GPU performance counters, which can behave inconsistently on some multi-GPU (iGPU + dGPU) or driver setups.
- **Scaling & multi-monitor:** visual edge cases may still appear on non-standard DPI scales.

Feedback, bug reports and contributions are welcome via [GitHub Issues](https://github.com/VictorGC02/Limpia_Windows/issues).
