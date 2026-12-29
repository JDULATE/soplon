# Soplón

**Te cuenta qué le hizo un programa a tu Windows.**

Soplón toma una foto del sistema antes de instalar algo y otra después, y te
enseña lo que cambió. Te dice qué servicios y drivers aparecieron, qué
programas arrancan ahora con Windows, qué tareas programadas y reglas del
firewall son nuevas, y qué carpetas y claves del registro se crearon. Está
escrito en Rust y no usa PowerShell, .NET ni servicios en segundo plano.

## Descargar

Baja el zip de la [última versión](https://github.com/JDULATE/soplon/releases/latest),
descomprímelo y abre `soplon-app.exe` (la app) o `soplon.exe` (la terminal).
No se instala nada. Funciona en Windows 10 y 11 de 64 bits. El zip no está
firmado, así que SmartScreen puede avisar la primera vez: pulsa «Más
información» y «Ejecutar de todas formas».

## La app

![Resultados de una instalación en Soplón](docs/resultados.png)

`soplon-app.exe` te guía en tres pasos: toma la foto de antes (si quieres,
eliges el instalador y Soplón lo abre), instalas, y pulsas **Comparar ahora**.
Los cambios salen agrupados por categoría, con buscador y detalles al pulsar
cada uno, y puedes guardarlos como **informe HTML** que se abre en cualquier
navegador. En **Fotos guardadas** comparas dos fotos cualesquiera o las borras.
Si no la abriste como administrador, te ofrece reiniciarla así.

Después de comparar dos fotos guardadas, **Deshacer instalación** enseña el
mismo plan que `soplon deshacer` (lo que hará, lo que no tocará y por qué, y
lo que no se puede deshacer) y no cambia nada hasta que pulsas **Deshacer N
cambios**. La casilla «Incluir cambios en claves que ya existían» equivale a
`--incluir-cambios`. Al terminar te dice qué se hizo, qué se omitió y qué
falló, y dónde quedó la copia de seguridad. En **Copias de seguridad** están
todas las copias, y **Restaurar** vuelve a dejar lo que siga como lo dejó el
deshacer.

| Vigilar | Fotos guardadas |
|---|---|
| ![Pasos para vigilar una instalación](docs/inicio.png) | ![Lista de fotos guardadas](docs/fotos.png) |

| Deshacer | Copias de seguridad |
|---|---|
| ![Plan para deshacer una instalación](docs/deshacer.png) | ![Lista de copias de seguridad](docs/copias.png) |

## Uso en la terminal

```text
soplon vigila -- C:\Descargas\instalador.exe
```

Soplón toma la foto de antes, ejecuta el instalador, espera a que termine y
pulsa Enter, toma la foto de después y escribe el informe:

```text
Soplón · cambios entre 2026-12-27 10:31:05 y 2026-12-27 10:33:40
6 cambios: 1 servicios y drivers · 1 arranque con Windows · 1 programas instalados · …

■ SERVICIOS Y DRIVERS (1)
  + Servicio nuevo: FooUpdate
      Nombre: Foo Update Service
      Ejecuta: "C:\Program Files\Foo\update.exe"
      Inicio: automático

■ ARRANQUE CON WINDOWS (1)
  + Se añade al arranque: Foo
      Ejecuta: "C:\Program Files\Foo\tray.exe --min"
```

| Orden | Qué hace |
|---|---|
| `soplon vigila [-- programa]` | Foto antes, instalas (o lo ejecuta Soplón), foto después e informe |
| `soplon foto [nombre]` | Toma una foto y la guarda |
| `soplon fotos` | Lista las fotos guardadas |
| `soplon compara <antes> [<después>]` | Compara dos fotos, o una foto con el sistema ahora |
| `soplon borra <foto>… \| --todas` | Borra fotos |

Para el informe completo usa `--todo`; para JSON, `--json`; y para guardarlo
como página web, `--html informe.html`. Las fotos se
guardan en `%LOCALAPPDATA%\soplon\fotos`. Abre la terminal **como
administrador** para que Soplón vea también las tareas programadas.

## Actualizar

Soplón solo se conecta a internet cuando tú se lo pides; nunca al arrancar ni
en segundo plano. En la app está en **Acerca de → Buscar actualizaciones**; en
la terminal:

```text
soplon actualiza --comprobar   # solo dice si hay una versión nueva y qué trae
soplon actualiza               # la descarga e instala, después de preguntar
```

`soplon actualiza` pregunta a GitHub por la última versión, descarga su zip y
el `.sha256`, comprueba que la huella SHA-256 coincide y cambia `soplon.exe` y
`soplon-app.exe` en la carpeta donde están. Si algo no cuadra, no toca nada.
Las versiones anteriores quedan como `.old` y se borran solas la próxima vez
que abres Soplón. Si lo tienes en Archivos de programa, hace falta abrir la
terminal como administrador. Con `--si` no pregunta.

## Deshacer

```text
soplon deshacer <antes> <después> [--incluir-cambios] [--simular] [--si]
soplon restaura <papelera>|ultima [--excluir <texto>]… [--simular] [--si]
```

Hacen falta las dos fotos, la de antes y la de después de instalar: nunca
se compara con el sistema en vivo, porque Windows y las apps abiertas cambian
cosas por su cuenta a cada minuto. Antes de tocar nada, Soplón enseña el plan
en tres listas: lo que hará, lo que no tocará y por qué, y lo que no se puede
deshacer. Solo sigue si escribes «si».

- **Se deshace:** lo que el programa añadió (claves nuevas del registro,
  archivos y carpetas nuevos) y lo que cambió en sus categorías protegidas:
  servicios y drivers que creó (se detienen y se borran con el Administrador
  de servicios), tareas programadas (`schtasks`), reglas del firewall
  (`netsh`, solo si ninguna otra regla comparte su nombre; si el firewall no
  la ha cargado, se borra del registro), entradas de arranque (Run, RunOnce,
  StartupApproved), programas instalados (Uninstall, App Paths) y Program
  Files.
- **Solo con `--incluir-cambios`:** los valores nuevos, cambiados o borrados
  en claves que ya existían antes, y las claves que existían y se borraron.
  Ahí es donde más se cuela lo que cambia Windows por su cuenta.
- **Se comprueba cada paso** contra el sistema actual. Si algo cambió desde
  la foto, no se toca.
- **No se toca:** la base de datos de Windows Installer, el Programador de
  tareas por dentro, el ruido (UserAssist, listas MRU, cachés de cuentas…),
  las cachés de otras aplicaciones, los servicios que ya existían y la
  carpeta de Windows, salvo los drivers que registró el propio programa.
- **No se puede deshacer:** los archivos que el programa modificó o borró,
  porque las fotos no guardan su contenido.

Si el programa tiene desinstalador, Soplón te lo recuerda: lo mejor es usarlo
primero y deshacer luego lo que deje.

Antes de cada paso queda una copia en `%LOCALAPPDATA%\soplon\papelera\<fecha>`.
Los archivos se mueven allí en vez de borrarse, y hay un `diario.json` y un
`registro.reg` con todo lo que se borró o sobrescribió del registro.

`soplon restaura <papelera>` vuelve a dejar lo que se deshizo, pero solo lo
que sigue tal como lo dejó el deshacer: si Windows u otro programa volvió a
escribir ahí, no se toca («cambió desde el deshacer»). `--excluir <texto>`
deja fuera los pasos cuya descripción o ruta lo contiene (se puede repetir).
Cada paso restaurado queda apuntado, así que volver a ejecutarlo hace solo lo
que faltó. Las claves que cuelgan de una clave volátil (de las que Windows
solo guarda en memoria hasta reiniciar) se recrean también volátiles. Las
reglas del firewall se restauran en el registro y se aplican al reiniciar el
servicio del firewall o el equipo.

## Ruido

Mientras instalas algo, Windows y las apps abiertas también cambian cosas:
cachés del navegador, contadores del Explorador, telemetría, Windows Update…
Soplón las reconoce con una lista de reglas integrada y las oculta del
informe; al final dice cuántas ocultó.

| Opción | Qué hace |
|---|---|
| `--ruido` | Enseña también lo que parece ruido, en una sección aparte |
| `--sin-filtro` | No aplica ninguna regla |

El filtro actúa al hacer el informe, no al tomar la foto: las fotos lo
guardan todo, así que una regla nueva también explica fotos antiguas.

Hay cosas que **nunca** se ocultan, digan lo que digan las reglas: servicios
y drivers, arranque con Windows, tareas programadas, reglas del firewall,
programas instalados, `Program Files` y accesos directos. Los valores de
estado que Windows reescribe dentro de servicios y tareas existentes, como la
hora de la última ejecución de una tarea, no cuentan como parte de ellos y
pueden ocultarse.

### Reglas propias

Crea `%LOCALAPPDATA%\soplon\ruido.txt` con una regla por línea:

```text
# Ocultar las partidas guardadas de mi juego
ruido   %APPDATA%\MiJuego\saves
# Una regla integrada me oculta algo que sí quiero ver
mostrar %LOCALAPPDATA%\MiApp\logs
# Solo los valores cuyo nombre encaja
ruido   HKCU\Software\MiApp @ Last*
```

- **Rutas:** un patrón cubre la ruta que nombra y todo lo que hay debajo.
- **Comodines:** `*` y `?` valen dentro de un tramo, y `**` vale por
  cualquier número de tramos.
- **Mayúsculas:** no importan.
- **Carpetas:** se escriben con `%LOCALAPPDATA%`, `%APPDATA%`,
  `%PROGRAMDATA%`, `%PROGRAMFILES%`, `%PROGRAMFILES(X86)%`, `%USERPROFILE%` y
  `%SYSTEMROOT%`. Soplón las toma de las propias fotos.
- **Prioridad:** `mostrar` gana a cualquier `ruido`.
- **Lista integrada:**
  [`crates/soplon-core/src/ruido.txt`](crates/soplon-core/src/ruido.txt).

## Qué vigila

| Zona | Dónde |
|---|---|
| Registro | `HKLM\SOFTWARE`, `HKLM\SYSTEM\CurrentControlSet\Services`, `HKCU\Software` |
| Programas | `Program Files`, `Program Files (x86)`, `ProgramData` |
| Datos del usuario | `AppData\Roaming`, `AppData\Local` (sin `Temp`) |
| Windows | Tareas programadas (`System32\Tasks`), drivers y el primer nivel de `System32` y `SysWOW64` |
| Accesos directos | Menú Inicio y escritorios |

El informe agrupa los cambios por lo que significan: servicios y drivers,
arranque, tareas, firewall, programas instalados, accesos directos, archivos
de programa, datos y registro. Cuando aparece una clave o carpeta nueva, sale
una sola vez con lo que contiene contado, no una línea por cada archivo.

## Rendimiento

Medido en un PC de desarrollo con 12 núcleos, que tiene 571.000 claves,
900.000 valores y 893.000 archivos:

| | |
|---|---|
| Foto completa | ~6 s |
| Memoria al tomar una foto | ~28 MB |
| Memoria al comparar dos fotos | ~46 MB |
| Tamaño en disco | ~53 MB por foto |
| Ejecutable | ~0,6 MB |

La foto nunca está entera en memoria. Cada hilo escribe lo que lee
directamente al archivo, comprimido con LZ4. Para comparar, de la foto de
antes solo se guarda una huella de 16 bytes por elemento, y la de después se
lee en streaming. Solo se guardan enteros los elementos que cambiaron. Los
valores del registro se guardan completos, así que una foto tiene lo
necesario para deshacer los cambios.

## Compilar

Necesitas Rust 1.88 o posterior.

```text
cargo build --release
cargo test --workspace
```

## Licencia

[MIT](LICENSE)

La app de escritorio está hecha con [Slint](https://slint.dev), que se usa
con su licencia gratuita para aplicaciones de escritorio.

[![Hecho con Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)
