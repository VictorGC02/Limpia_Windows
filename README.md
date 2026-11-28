<div align="center">

# 🧹 WClean *(Limpia Windows)*

**Herramienta nativa x64 para Windows 11: limpieza, mantenimiento y monitorización de hardware, ultraligera y escrita en Rust.**

[![Release](https://img.shields.io/badge/release-v1.0.1_(Early)-f59e0b?style=flat-square)](https://github.com/VictorGC02/WClean/releases)
![Platform](https://img.shields.io/badge/Windows_11-x64_Native-0078D4?style=flat-square&logo=windows11&logoColor=white)
![Built with](https://img.shields.io/badge/Rust-Win32_%2F_Direct2D-DEA584?style=flat-square&logo=rust&logoColor=black)
![Portable](https://img.shields.io/badge/Portable-~1_MB_EXE-10b981?style=flat-square)

*Sin Electron. Sin WebView2. Sin WMI. Un único ejecutable portable de ~1 MB con interfaz acelerada por hardware.*

<!-- Añade aquí una captura de la app (crea docs/screenshot.png y descomenta):
<img src="docs/screenshot.png" alt="Ventana principal de WClean" width="720">
-->

</div>

> [!WARNING]
> **Release temprana y experimental: espera bugs.**
> La serie `v1.0.x` supone la reescritura completa de PowerShell a Rust nativo, pero WClean sigue en una fase muy temprana: solo se ha probado en hardware limitado y es probable que aparezcan glitches de UI, rarezas en los sensores, bugs en casos límite o comportamientos inesperados en otras configuraciones de Windows 11.
>
> - Úsalo bajo tu propia responsabilidad, sobre todo el perfil **Profundo**.
> - ¿Quieres probarlo sin riesgo? Activa el **Modo simulación (Dry-Run)** desde Developer Options (`Ctrl + Shift + D`).
> - ¿Has encontrado un bug o un crash? Repórtalo en [Issues](https://github.com/VictorGC02/WClean/issues).

## ✨ Características destacadas

- **Rápido y diminuto:** un único `.exe` de 64 bits (~1 MB), con arranque instantáneo y sin dependencias externas.
- **UI fluida con alto refresco:** interfaz Direct2D acelerada por hardware con animaciones de hasta **240 Hz**, escalado DPI nítido en monitores 1440p/4K y uso de CPU/GPU prácticamente a 0 % en idle.
- **Aspecto nativo de Windows 11:** sigue automáticamente tu tema claro/oscuro, con opción de cambiarlo a mano en Opciones.
- **Multithreading inteligente:** ajusta los hilos de limpieza según la carga de CPU en cada momento, con cancelación instantánea y ETA adaptativo.
- **Monitorización de hardware y SMART NVMe:** uso en tiempo real de CPU, RAM, GPU y disco, además del estado del NVMe leído directamente (desgaste, spare, temperatura, datos escritos, power-on hours) y sin pasar por WMI.
- **Idioma automático (EN / ES):** detecta el idioma de Windows en el primer arranque y cambia al vuelo entre inglés y español (UI, Activity Log y Changelog).

## 🗂️ Perfiles de limpieza

| Perfil | Tareas | Tiempo | Qué hace |
| :--- | :---: | :---: | :--- |
| 🟢 **Básico** | `2/12` | `~7s` | **Rápido y seguro.** Limpia las carpetas temp del usuario (`>12h`) y cachés ligeras (miniaturas, iconos, temp de web/UWP). No toca nada del sistema. |
| 🔵 **Estándar**<br>*Recomendado* | `7/12` | `~40s` | **Mantenimiento del día a día.** Suma temp de Windows, WER y cachés de Delivery Optimization, vaciado de la Papelera y flush de DNS, limpieza reversible de la caché de Windows Update, `TRIM` del SSD + comprobación SMART, y checks de NTFS y Firewall. |
| 🟠 **Profundo**<br>*Avanzado* | `12/12` | `~10min` | **Repaso completo del sistema** *(pide confirmación).* Suma backup preventivo del Registro, `DISM` (health + limpieza de WinSxS), `SFC /scannow`, checks de WMI/Winsock y un escaneo de integridad de archivos de solo lectura. |

## 🛡️ Seguridad integrada

- **Protegido por defecto:** nunca borra cachés de shaders de la GPU (NVIDIA, AMD, Intel, DirectX) ni crash dumps (`Minidump`, `CrashDumps`).
- **Sin trampas de symlinks:** descarta symlinks y junctions antes de tocar cualquier carpeta.
- **Modo simulación (Dry-Run):** pulsa `Ctrl + Shift + D` para desbloquear Developer Options y previsualizar cualquier perfil sin borrar un solo archivo.

## 📥 Descarga y uso

1. Descarga el último `.zip` portable desde [**Releases**](https://github.com/VictorGC02/WClean/releases).
2. Extrae `LimpiaWindows.exe` donde quieras.
3. Ejecútalo. Pide permisos de administrador por UAC para las cachés del sistema, la lectura SMART del NVMe y DISM/SFC.

**Atajos y controles**

| Tecla / Control | Acción |
| :--- | :--- |
| `Ctrl + Shift + D` | Activar/desactivar Developer Options (Modo simulación) |
| `⚙` | Abrir Tema, Idioma, Logs y Changelog |
| `Esc` | Cerrar popups |

## 🛠️ Compilar desde el código fuente

**Requisitos**

- Windows 11 (x64)
- [Rust](https://rustup.rs/) con el toolchain `x86_64-pc-windows-msvc`
- [Visual Studio 2022 Build Tools](https://visualstudio.microsoft.com/downloads/) (workload de C++ + Windows 11 SDK)

```powershell
git clone https://github.com/VictorGC02/WClean.git
cd WClean
cargo build --release
```

El binario compilado se genera en `target\release\LimpiaWindows.exe`.

## 🚧 Limitaciones conocidas

- **Salud del disco (SMART):** la consulta directa al NVMe puede devolver `N/A` en SATA, RAID, enclosures USB o ciertos controladores de almacenamiento.
- **Uso de GPU:** depende de los performance counters de Windows, que pueden comportarse de forma inconsistente en algunas configuraciones con varias GPU (iGPU + dGPU) o según el driver.
- **Escalado y multimonitor:** pueden aparecer casos límite visuales con escalas DPI no estándar.

Se agradece cualquier feedback, aviso de bugs y contribución a través de [GitHub Issues](https://github.com/VictorGC02/WClean/issues).
