<div align="center">

# 🧹 Limpia Windows

**Herramienta nativa x64 para Windows 11: limpieza, mantenimiento y monitorización de hardware, ultraligera y escrita en Rust.**

[![Release](https://img.shields.io/badge/Release-v1.3.5-10b981?style=flat-square)](https://github.com/VictorGC02/Limpia_Windows/releases)
![Platform](https://img.shields.io/badge/Windows_11-x64_Native-0078D4?style=flat-square&logo=windows11&logoColor=white)
![Built with](https://img.shields.io/badge/Rust-Win32_%2F_Direct2D-DEA584?style=flat-square&logo=rust&logoColor=black)
![Portable](https://img.shields.io/badge/Portable-~1.5_MB_EXE-10b981?style=flat-square)

*Sin Electron. Sin WebView2. Sin WMI. Un único ejecutable portable de ~1.5 MB con interfaz acelerada por hardware.*

<!-- Añade aquí una captura de la app (crea docs/screenshot.png y descomenta):
<img src="docs/screenshot.png" alt="Ventana principal de Limpia Windows" width="720">
-->

</div>

> [!NOTE]
> **Release oficial v1.3.5 para Windows 11 (x64).**
> - ¿Quieres previsualizar cualquier limpieza sin borrar archivos? Activa el **Modo simulación (Dry-Run)** desde Opciones de desarrollador (`Ctrl + Shift + D`).
> - Incluye comprobador nativo con **descarga directa del ZIP** (sin abrir el navegador) en **Opciones (`⚙`)**, telemetría live estable a **1 s (1 Hz)** con temperatura máxima por módulo **DIMM 1..4** (vía PawnIO solo lectura) y protección completa para Windows Update.
> - ¿Has encontrado un problema o sugerencia? Compártelo en [Issues](https://github.com/VictorGC02/Limpia_Windows/issues).

## ✨ Características destacadas

- **Rápido y diminuto:** un único `.exe` de 64 bits (~1.5 MB), con arranque instantáneo y sin dependencias externas.
- **Comprobador nativo de actualizaciones:** verifica nuevas versiones oficiales en GitHub Releases al iniciar (con *cooldown* de 6 horas y opción de desactivarlo u omitir versiones) o manualmente desde **Opciones (`⚙`)**.
- **UI fluida con alto refresco:** interfaz Direct2D acelerada por hardware con animaciones de hasta **240 Hz**, escalado DPI nítido en monitores 1440p/4K y uso de CPU/GPU prácticamente a 0 % en idle.
- **Aspecto nativo de Windows 11:** sigue automáticamente tu tema claro/oscuro, con opción de cambiarlo a mano en Opciones.
- **Inteligencia adaptativa local (0 dependencias externas):** antes de cada limpieza, analiza en `< 15 ms` historial, informes, eventos del sistema, temperaturas y salud global para ajustar hilos, evitar subrutas bloqueadas crónicas y activar protección defensiva de bajo impacto automáticamente.
- **Segundo plano real en la bandeja del sistema:** oculta la ventana de la barra de tareas y de `Alt+Tab` con progreso en vivo en el icono, menú contextual nativo (`Abrir / Restaurar`, `Salir`), notificación al finalizar y consumo `0 FPS` oculta.
- **Cuenta atrás ETA estrictamente no creciente:** estimador **ChronoFlow v5** calibrado por tarea para que las ejecuciones cortas (`Básico` y `Estándar`) nunca suban a mitad de proceso.
- **Monitorización de hardware y SMART NVMe:** uso en tiempo real de CPU, RAM, GPU y disco, además del estado y temperatura del NVMe mostrados exclusivamente en **Salud del disco** sin pasar por WMI.
- **Idioma automático (EN / ES):** detecta el idioma de Windows en el primer arranque y cambia al vuelo entre inglés y español (UI, Activity Log y Changelog).

## 🗂️ Perfiles de limpieza

| Perfil | Tareas | Tiempo | Qué hace |
| :--- | :---: | :---: | :--- |
| 🟢 **Básico** | `2/10` | `~6s` | **Rápido y seguro.** Limpia las carpetas temp del usuario (`>12h`) y cachés ligeras (miniaturas, iconos, temp de web/UWP). No toca nada del sistema. |
| 🔵 **Estándar**<br>*Recomendado* | `6/10` | `~25s` | **Mantenimiento seguro del día a día.** Suma temp de Windows y reportes WER (sin tocar Windows Update ni `DeliveryOptimization`), vaciado de Papelera y flush DNS, `TRIM` del SSD + SMART NVMe y checks de NTFS, Minidumps y Firewall. |
| 🟠 **Profundo**<br>*Avanzado* | `10/10` | `~3min` | **Diagnóstico e integridad sin riesgo** *(pide confirmación).* Suma respaldo preventivo del Registro, verificación **solo lectura** de imagen (`DISM /CheckHealth` + `/ScanHealth`), verificación **solo lectura** de archivos protegidos (`sfc /verifyonly`) + WMI, y escáner paralelo de integridad de archivos personales v2. |

## 🛡️ Seguridad integrada

- **Blindaje total para Windows Update:** jamás detiene `wuauserv`/`bits`/`cryptsvc`, no borra `SoftwareDistribution` ni `DeliveryOptimization`, no modifica `WinSxS` y omite automáticamente DISM/SFC si `TrustedInstaller` o un reinicio real están activos.
- **Protegido por defecto:** nunca borra cachés de shaders de la GPU (NVIDIA, AMD, Intel, DirectX) ni crash dumps (`Minidump`, `CrashDumps`).
- **Sin trampas de symlinks ni límites `MAX_PATH`:** soporte de rutas largas `\\?\`, poda *bottom-up* segura y bloqueo estricto de symlinks y junctions antes de cada operación.
- **Modo simulación (Dry-Run):** pulsa `Ctrl + Shift + D` para desbloquear Developer Options y previsualizar cualquier perfil sin borrar un solo archivo.

## 📥 Descarga y uso

1. Descarga el último `.zip` portable desde [**Releases**](https://github.com/VictorGC02/Limpia_Windows/releases).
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
git clone https://github.com/VictorGC02/Limpia_Windows.git
cd Limpia_Windows
cargo build --release
```

El binario compilado se genera en `target\release\LimpiaWindows.exe`.

## 🚧 Limitaciones conocidas

- **Salud del disco (SMART):** la consulta directa al NVMe puede devolver `N/A` en SATA, RAID, enclosures USB o ciertos controladores de almacenamiento.
- **Uso de GPU:** depende de los performance counters de Windows, que pueden comportarse de forma inconsistente en algunas configuraciones con varias GPU (iGPU + dGPU) o según el driver.
- **Escalado y multimonitor:** pueden aparecer casos límite visuales con escalas DPI no estándar.

Se agradece cualquier feedback, aviso de bugs y contribución a través de [GitHub Issues](https://github.com/VictorGC02/Limpia_Windows/issues).
