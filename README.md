<div align="center">

# 🧹 WClean *(Limpia Windows)*

**Herramienta ultraligera y nativa de 64 bits para Windows 11 de limpieza, mantenimiento y monitorización de hardware, creada en Rust.**

[![Versión](https://img.shields.io/badge/Versi%C3%B3n-v1.0.1_(Temprana)-f59e0b?style=flat-square)](https://github.com/VictorGC02/WClean/releases)
![Plataforma](https://img.shields.io/badge/Windows_11-x64_Nativo-0078D4?style=flat-square&logo=windows11&logoColor=white)
![Creado con](https://img.shields.io/badge/Rust-Win32_%2F_Direct2D-DEA584?style=flat-square&logo=rust&logoColor=black)
![Portable](https://img.shields.io/badge/Portable-~1_MB_EXE-10b981?style=flat-square)

*Sin Electron. Sin WebView2. Sin sobrecarga de WMI. Solo un ejecutable portable de ~1 MB con gráficos acelerados por hardware.*

<!-- Añade aquí una captura de la app (crea docs/screenshot.png y descomenta):
<img src="docs/screenshot.png" alt="Ventana principal de WClean" width="720">
-->

</div>

> [!WARNING]
> **Versión temprana y experimental: es probable que haya errores.**
> `v1.0.1` marca la reescritura completa de PowerShell a Rust nativo, pero WClean solo se ha probado en hardware limitado y puede presentar fallos de interfaz, rarezas en los sensores, errores en casos límite o comportamientos inesperados en otras configuraciones de Windows 11.
>
> - Úsalo bajo tu propia responsabilidad, especialmente el perfil **Profundo**.
> - Pruébalo primero de forma segura con el **Modo simulación (Dry-Run)**: pulsa `Ctrl + Shift + D` para desbloquear las Opciones de desarrollador.
> - ¿Has encontrado un error o un cierre inesperado? Por favor, repórtalo en [Issues](https://github.com/VictorGC02/WClean/issues).

## ✨ Características destacadas

- **Rápido y diminuto:** un único `.exe` independiente de 64 bits (~1 MB) con arranque instantáneo y cero dependencias externas.
- **Interfaz fluida de alta frecuencia de refresco:** interfaz Direct2D acelerada por hardware con animaciones de hasta **240 Hz**, escalado DPI nítido en pantallas 1440p/4K y un uso de CPU/GPU cercano al 0 % en reposo.
- **Aspecto nativo de Windows 11:** se adapta automáticamente a tu tema claro/oscuro, con opción de cambiarlo manualmente en Opciones.
- **Multihilo inteligente:** ajusta los hilos de limpieza según la carga actual de la CPU, con cancelación instantánea y tiempo estimado adaptativo.
- **Hardware en vivo y SMART NVMe:** uso en tiempo real de CPU, RAM, GPU y disco, además del estado de salud directo del NVMe (desgaste, reserva, temperatura, datos escritos, horas de uso) sin la sobrecarga de WMI.
- **Idioma automático (EN / ES):** detecta el idioma de visualización de Windows en el primer inicio y cambia al instante entre inglés y español (interfaz, Registro de actividad y Registro de cambios).

## 🗂️ Perfiles de limpieza

| Perfil | Tareas | Tiempo | Qué hace |
| :--- | :---: | :---: | :--- |
| 🟢 **Básico** | `2/12` | `~7s` | **Rápido y seguro.** Limpia las carpetas temporales del usuario (`>12h`) y las cachés ligeras del usuario (miniaturas, iconos, temporales web/UWP). Cero cambios en el sistema. |
| 🔵 **Estándar**<br>*Recomendado* | `7/12` | `~40s` | **Mantenimiento diario.** Añade las cachés temporales de Windows/WER/Optimización de entrega, vaciado de la Papelera y de la caché DNS, limpieza reversible de la caché de Windows Update, `TRIM` del SSD + comprobación SMART, y comprobaciones de NTFS y del Firewall. |
| 🟠 **Profundo**<br>*Avanzado* | `12/12` | `~10min` | **Puesta a punto completa del sistema** *(pide confirmación).* Añade copia de seguridad preventiva del Registro, salud de `DISM` y limpieza de WinSxS, `SFC /scannow`, comprobaciones de WMI/Winsock y un análisis de integridad de archivos de solo lectura. |

## 🛡️ Seguridad integrada

- **Protegido por defecto:** nunca elimina las cachés de shaders de la GPU (NVIDIA, AMD, Intel, DirectX) ni los volcados de errores (`Minidump`, `CrashDumps`).
- **Sin trampas de enlaces simbólicos:** omite los enlaces simbólicos y las uniones de directorio de forma estricta antes de tocar cualquier carpeta.
- **Modo simulación (Dry-Run):** pulsa `Ctrl + Shift + D` para desbloquear las Opciones de desarrollador y previsualizar cualquier perfil de limpieza sin borrar ni un solo archivo.

## 📥 Descarga y uso

1. Descarga el último `.zip` portable desde la página de [**Releases**](https://github.com/VictorGC02/WClean/releases).
2. Extrae `LimpiaWindows.exe` donde quieras.
3. Ejecútalo. Solicita privilegios de administrador mediante UAC para las cachés del sistema, la lectura SMART del NVMe y DISM/SFC.

**Atajos y controles**

| Tecla / Control | Acción |
| :--- | :--- |
| `Ctrl + Shift + D` | Activar/desactivar las Opciones de desarrollador (Modo simulación) |
| `⚙` | Abrir Tema, Idioma, Registros y Registro de cambios |
| `Esc` | Cerrar las ventanas emergentes |

## 🛠️ Compilar desde el código fuente

**Requisitos**

- Windows 11 (x64)
- [Rust](https://rustup.rs/) con la cadena de herramientas `x86_64-pc-windows-msvc`
- [Visual Studio 2022 Build Tools](https://visualstudio.microsoft.com/downloads/) (carga de trabajo de C++ + SDK de Windows 11)

```powershell
git clone https://github.com/VictorGC02/WClean.git
cd WClean
cargo build --release
```

El binario compilado se generará en `target\release\LimpiaWindows.exe`.

## 🚧 Limitaciones conocidas

- **Salud del disco (SMART):** las consultas directas a NVMe pueden mostrar `N/A` en SATA, RAID, carcasas USB o ciertos controladores de almacenamiento.
- **Uso de GPU:** se basa en los contadores de rendimiento de GPU de Windows, que pueden comportarse de forma inconsistente en algunas configuraciones con varias GPU (iGPU + dGPU) o con ciertos controladores.
- **Escalado y multimonitor:** aún pueden aparecer casos límite visuales con escalas DPI no estándar.

Los comentarios, los informes de errores y las contribuciones son bienvenidos a través de [GitHub Issues](https://github.com/VictorGC02/WClean/issues).
