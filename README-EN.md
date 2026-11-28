<div align="center">

# 🧹 WClean *(Limpia Windows)*

**Ultra-lightweight, native 64-bit Windows 11 cleanup, maintenance & hardware monitoring tool built in Rust.**

[![Release](https://img.shields.io/badge/release-v1.0.1_(Early)-f59e0b?style=flat-square)](https://github.com/VictorGC02/WClean/releases)
![Platform](https://img.shields.io/badge/Windows_11-x64_Native-0078D4?style=flat-square&logo=windows11&logoColor=white)
![Built with](https://img.shields.io/badge/Rust-Win32_%2F_Direct2D-DEA584?style=flat-square&logo=rust&logoColor=black)
![Portable](https://img.shields.io/badge/Portable-~1_MB_EXE-10b981?style=flat-square)

*No Electron. No WebView2. No WMI bloat. Just a single ~1 MB portable executable with hardware-accelerated visuals.*

<!-- Add a screenshot of the app here (create docs/screenshot.png and uncomment):
<img src="docs/screenshot.png" alt="WClean main window" width="720">
-->

</div>

> [!WARNING]
> **Early & experimental release — expect bugs.**
> The `v1.0.x` series marks the full rewrite from PowerShell to native Rust, but WClean has only been tested on limited hardware and may show UI glitches, sensor quirks, edge-case bugs or unexpected behavior on other Windows 11 setups.
>
> - Use at your own risk, especially the **Deep** profile.
> - Test safely first with **Simulation Mode (Dry-Run)**: press `Ctrl + Shift + D` to unlock Developer Options.
> - Found a bug or crash? Please report it in [Issues](https://github.com/VictorGC02/WClean/issues).

## ✨ Highlights

- **Fast & tiny:** single standalone 64-bit `.exe` (~1 MB) with instant startup and zero external dependencies.
- **Smooth high-refresh UI:** hardware-accelerated Direct2D interface with up to **240 Hz** animations, crisp DPI scaling on 1440p/4K displays and near-0% CPU/GPU usage while idle.
- **Native Windows 11 look:** automatically matches your Dark/Light theme, with manual override in Options.
- **Smart multi-threading:** scales cleanup threads to the current CPU load, with instant cancellation and adaptive ETA.
- **Live hardware & NVMe SMART:** real-time CPU, RAM, GPU and disk usage, plus direct NVMe drive health (wear, spare, temperature, data written, power-on hours) without WMI overhead.
- **Auto-language (EN / ES):** detects your Windows display language on first launch and switches live between English and Spanish (UI, Activity Log and Changelog).

## 🗂️ Cleaning Profiles

| Profile | Tasks | Time | What it does |
| :--- | :---: | :---: | :--- |
| 🟢 **Basic** | `2/12` | `~7s` | **Quick & safe.** Cleans user temp folders (`>12h`) and light user caches (thumbnails, icons, web/UWP temp). Zero system changes. |
| 🔵 **Standard**<br>*Recommended* | `7/12` | `~40s` | **Everyday maintenance.** Adds Windows temp/WER/Delivery Optimization caches, Recycle Bin & DNS flush, reversible Windows Update cache cleanup, SSD `TRIM` + SMART check, NTFS & Firewall checks. |
| 🟠 **Deep**<br>*Advanced* | `12/12` | `~10min` | **Full system overhaul** *(asks for confirmation).* Adds preventive Registry backup, `DISM` health & WinSxS cleanup, `SFC /scannow`, WMI/Winsock checks and a read-only file integrity scan. |

## 🛡️ Built-In Safety

- **Protected by default:** never deletes GPU shader caches (NVIDIA, AMD, Intel, DirectX) or crash dumps (`Minidump`, `CrashDumps`).
- **No symlink traps:** skips symlinks and directory junctions strictly before touching any folder.
- **Simulation Mode (Dry-Run):** press `Ctrl + Shift + D` to unlock Developer Options and preview any cleaning profile without deleting a single file.

## 📥 Download & Usage

1. Grab the latest portable `.zip` from the [**Releases**](https://github.com/VictorGC02/WClean/releases) page.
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
git clone https://github.com/VictorGC02/WClean.git
cd WClean
cargo build --release
```

The compiled binary will be generated at `target\release\LimpiaWindows.exe`.

## 🚧 Known Limitations

- **Drive Health (SMART):** direct NVMe queries may fall back to `N/A` on SATA, RAID, USB enclosures or certain storage controllers.
- **GPU usage:** relies on Windows GPU performance counters, which can behave inconsistently on some multi-GPU (iGPU + dGPU) or driver setups.
- **Scaling & multi-monitor:** visual edge cases may still appear on non-standard DPI scales.

Feedback, bug reports and contributions are welcome via [GitHub Issues](https://github.com/VictorGC02/WClean/issues).
