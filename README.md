# Soplón

**Te cuenta qué le hizo un programa a tu Windows.**

Soplón toma una foto del sistema antes de instalar algo y otra después, y te
enseña lo que cambió. Te dice qué servicios y drivers aparecieron, qué
programas arrancan ahora con Windows, qué tareas programadas y reglas del
firewall son nuevas, y qué carpetas y claves del registro se crearon. Está
escrito en Rust y no usa PowerShell, .NET ni servicios en segundo plano.

> **Estado:** en desarrollo. Ya funcionan el motor, la línea de comandos, la
> app de escritorio, el informe HTML y la opción de deshacer; falta el filtro
> de ruido.

## La app

![Resultados de una instalación en Soplón](docs/resultados.png)

`soplon-app.exe` te guía en tres pasos: toma la foto de antes (si quieres,
eliges el instalador y Soplón lo abre), instalas, y pulsas **Comparar ahora**.
Los cambios salen agrupados por categoría, con buscador y detalles al pulsar
cada uno, y puedes guardarlos como **informe HTML** que se abre en cualquier
navegador. En **Fotos guardadas** comparas dos fotos cualesquiera o las borras.
Si no la abriste como administrador, te ofrece reiniciarla así.

| Vigilar | Fotos guardadas |
|---|---|
| ![Pasos para vigilar una instalación](docs/inicio.png) | ![Lista de fotos guardadas](docs/fotos.png) |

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

## Deshacer

```text
soplon deshacer <antes> [<después>] [--simular] [--si]
```

Sin `<después>`, compara con el sistema tal como está ahora. Antes de tocar
nada, Soplón enseña el plan en tres listas: lo que hará, lo que no tocará y
por qué, y lo que no se puede deshacer. Solo sigue si escribes «si».

- **Se deshace:** claves y valores nuevos del registro, y los valores
  cambiados o borrados, que vuelven a su dato exacto de la foto. También los
  servicios y drivers nuevos (se detienen y se borran con el Administrador de
  servicios), las tareas programadas (`schtasks`), las reglas del firewall
  (`netsh`, solo si ninguna otra regla comparte su nombre), las entradas de
  arranque y los archivos y carpetas nuevos.
- **Se comprueba cada paso** contra el sistema actual. Si algo cambió desde
  la foto, no se toca.
- **No se toca:** la base de datos de Windows Installer, el Programador de
  tareas por dentro, el ruido de Windows (UserAssist, listas MRU…), las
  cachés de otras aplicaciones, los servicios que ya existían y la carpeta de
  Windows, salvo los drivers que registró el propio programa.
- **No se puede deshacer:** los archivos que el programa modificó o borró,
  porque las fotos no guardan su contenido.

Si el programa tiene desinstalador, Soplón te lo recuerda: lo mejor es usarlo
primero y deshacer luego lo que deje.

Antes de cada paso queda una copia en `%LOCALAPPDATA%\soplon\papelera\<fecha>`.
Los archivos se mueven allí en vez de borrarse, y hay un `diario.json` y un
`registro.reg` con todo lo que se borró o sobrescribió del registro.
`soplon restaura <papelera>` lo vuelve a dejar todo como estaba. Las reglas
del firewall se restauran en el registro y se aplican al reiniciar el
servicio del firewall o el equipo.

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
