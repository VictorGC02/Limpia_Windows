# Changelog — Limpia Windows

Todas las novedades relevantes de **Limpia Windows** se documentan en este archivo.

---

## v1.3.5 — Release oficial (2026-12-02)

### Fiabilidad y correcciones
- **Cancelación atómica y limpieza garantizada de `.part` en descargas directas de actualización:**
  - `download_release_zip_direct` incorpora cancelación atómica (`AtomicBool`) tras `WinHttpReceiveResponse` y antes de cada lectura WinHTTP, junto a un guard RAII (`PartFileGuard`) que elimina automáticamente el archivo temporal `.part` si la descarga falla, se cancela o no llega a completar el `rename` final.
  - Al cerrar la ventana (`WM_CLOSE`) o salir desde la bandeja del sistema (`IDM_TRAY_EXIT`) a mitad de descarga, la aplicación señaliza cancelación inmediata con espera acotada (`<= 250 ms`) y limpieza segura, garantizando **0 archivos `.part` corruptos o huérfanos** en la carpeta `Downloads`.

---

## v1.3.4 — Release oficial (2026-12-02)

### Correcciones y mejoras directas
- **Temperatura máxima de RAM con identificación del stick en base 1 (`DIMM 1..4`):**
  - El recuadro de **RAM** muestra ahora la **temperatura más alta** registrada entre todos los módulos instalados junto al número exacto del stick más caliente (**`Temp. · DIMM 1`**, **`DIMM 2`**, **`DIMM 3`** o **`DIMM 4`**, siempre numerado desde 1 y sin `DIMM 0`).
  - Numeración consistente en base 1 (`DIMM 1..4`, `D1..D4`) también en el panel desplegable de **Especificaciones** y en las alertas térmicas de RAM.
- **Descarga directa del `.zip` portable sin abrir el navegador:**
  - El botón principal de la ventana **«Actualización disponible»** (**`Descargar ZIP`**) descarga directamente el paquete portable oficial de GitHub Releases vía WinHTTP nativo a la carpeta **Descargas** con barra de progreso en vivo, validación de cabecera ZIP (`PK\x03\x04`) y apertura automática del Explorador seleccionando el archivo descargado (sin abrir el navegador).

---

## v1.3.3 — Release oficial (2026-12-02)

### Correcciones y telemetría en vivo
- **Temperaturas reales por módulo DIMM DDR4 en Intel PCH SMBus (`PawnIO`):**
  - Las lecturas térmicas JEDEC JC-42.4 / TSE2004 ahora utilizan transferencias de bloque I2C de 2 bytes (`I2C_SMBUS_I2C_BLOCK_DATA`, estrictamente solo lectura, con fallback automático a `WORD_DATA`), corrigiendo el bug de lectura MMIO de 16 bits no alineada en `SmbusI801` que dejaba todos los módulos DDR4 congelados en `33 °C`.
  - Aumentada la tolerancia del mutex SMBus (`Global\Access_SMBUS.HTP.Method`, `30 ms → 80 ms`) para convivir sin cortes con `HWiNFO64`, `iCUE` y `OpenRGB`.
- **Frecuencia de muestreo restaurada a 1 segundo (`1000 ms` / `1 Hz`):**
  - La telemetría en vivo visible (CPU, RAM, GPU, Disco y sensores térmicos) vuelve a muestrearse de forma sincronizada cada **1000 ms (1 Hz)** en lugar de 250 ms, reduciendo carga en segundo plano y estabilizando las lecturas; en modo minimizado/bandeja mantiene **2000 ms (0.5 Hz)**.

---

## v1.3.2 — Release oficial (2026-12-02)

### Novedades principales
- **Comprobador nativo de actualizaciones (GitHub Releases):**
  - Consulta de forma 100 % asíncrona la última release oficial publicada en GitHub sin bloquear el arranque ni el uso de la aplicación.
  - **Ventana «Actualización disponible»:** muestra la insignia de versión (`v1.3.2 → vX.Y.Z`), extracto legible con desplazamiento propio de las notas de versión y acciones **`Descargar en GitHub`**, **`Más tarde`** (mantiene un punto discreto junto a `⚙`) y **`Omitir esta versión`**.
  - **Controles en Opciones (`⚙`):** nuevo interruptor **`Buscar actualizaciones al iniciar`** (activado por defecto con *cooldown* de 6 horas) y botón manual **`Buscar actualizaciones`** con estado en vivo.
  - Validación estricta de la URL oficial del repositorio antes de abrir el navegador predeterminado.

### Interfaz y experiencia de uso
- **Reordenación natural de sensores:** intercambiadas las tarjetas **GPU** y **DISCO** para mostrar `CPU · RAM · GPU · DISCO · SALUD DEL DISCO` (con **DISCO** directamente junto a **SALUD DEL DISCO**).
- **Información de perfil siempre al lado:** la tarjeta de alcance de cada perfil (`Básico`, `Estándar`, `Profundo`) se posiciona estrictamente a la derecha del selector y del desplegable abierto con ajuste multilínea automático, evitando cualquier solapamiento o recorte en todos los tamaños de ventana.
- **Marca oficial unificada:** retirada la denominación anterior en títulos y documentación oficial, consolidando el proyecto como **Limpia Windows** (Release oficial estable).

### Fiabilidad y correcciones
- **Decodificación exacta de `DISM /ScanHealth` y `sfc /verifyonly` (ES/EN):** soporte nativo para flujos UTF-16 LE, páginas OEM y avances en vivo con retorno de carro (`\r`), eliminando falsos positivos en equipos sanos.
- **Endurecimiento del motor adaptativo y ETA:** el escáner personal `T10` respeta el límite de hilos recomendado en modo defensivo, las estimaciones previas se refrescan al iniciar cada trabajo, se actualiza el baseline de archivos bloqueados y se protegen todos los cálculos contra valores no finitos.
- **Bandeja del sistema más limpia:** actualizaciones de tooltip puras sin recargas redundantes del icono y refresco inmediato del ETA al cambiar de etapa en segundo plano.

---

## v1.3.0 (2026-12-01)

- **Catálogo seguro de 10 tareas (`T01..T10`) que protege Windows Update:** retiradas todas las tareas que detenían servicios de actualización, borraban `SoftwareDistribution` o `DeliveryOptimization`, modificaban `WinSxS` o reiniciaban Winsock/contadores. `DISM` y `SFC` ejecutan exclusivamente en solo lectura con guardia automática si hay actualizaciones o reinicios pendientes.
- **Modo segundo plano real en la bandeja del sistema:** oculta la ventana de la barra de tareas y de `Alt+Tab` con progreso vivo en el icono, menú contextual nativo (`Abrir / Restaurar`, `Salir`), notificación de finalización y consumo `0 FPS` oculta.
- **Motor adaptativo silencioso local (`logs/`):** analiza en `< 15 ms` historial, informes, eventos del sistema, temperaturas y salud para ajustar concurrencia, evitar subrutas crónicamente bloqueadas y activar modo defensivo de bajo impacto automáticamente.
- **Cuenta atrás ETA estrictamente no creciente:** estimador **ChronoFlow v5** para que los perfiles cortos (`Básico` y `Estándar`) nunca incrementen el tiempo restante a mitad de ejecución.
- **Interfaz simplificada:** retirada `Optimización General` y eliminada la temperatura SSD duplicada (mostrada únicamente en **Salud del disco**).
- **Limpiador de archivos endurecido:** soporte de rutas largas (`> 260` caracteres), limpieza controlada de temporales de solo lectura, poda segura de carpetas vacías y bloqueo de enlaces simbólicos por archivo.

---

## v1.1.4

- Escáner paralelo de integridad personal v2 sin falsos positivos sobre UTF-16, JSONC/NDJSON ni carpetas de desarrollo.
- Deduplicación byte a byte y rotación automática de hasta 3 respaldos `.reg` y purga inteligente de logs.
- Refresco manual (`↻`) completo con revalidación en vivo de archivos persistidos y reinicio limpio del estado visual post-ejecución.
