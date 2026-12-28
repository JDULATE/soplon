Primera versión de Soplón: te cuenta qué le hizo un programa a tu Windows.

## Descarga

Baja `soplon-v0.1.0-windows-x64.zip`, descomprímelo y abre `soplon-app.exe`
(la app) o `soplon.exe` (la terminal). No hace falta instalar nada. Para ver
también las tareas programadas y algunas claves protegidas, ábrelo como
administrador.

El zip no está firmado, así que Windows SmartScreen puede avisar la primera
vez: pulsa «Más información» y «Ejecutar de todas formas». Para comprobar que
el zip es el original, compara su SHA-256 con el archivo `.sha256`:

```text
certutil -hashfile soplon-v0.1.0-windows-x64.zip SHA256
```

## Qué trae

- **Fotos del sistema** en unos 6 segundos: registro, servicios y drivers,
  tareas programadas, Program Files, ProgramData, AppData y accesos directos.
  Usa unos 28 MB de memoria y unos 53 MB de disco por foto.
- **Informe por categorías:** servicios, arranque con Windows, tareas,
  firewall, programas instalados, accesos directos, archivos y registro.
- **Filtro de ruido:** oculta lo que Windows y las apps abiertas cambian por
  su cuenta, con reglas propias en `%LOCALAPPDATA%\soplon\ruido.txt`.
- **App de escritorio** con buscador e **informe HTML** de una sola página.
- **Deshacer** lo que instaló un programa entre dos fotos, con un plan que
  ves antes, copia de seguridad de cada paso y `soplon restaura` para
  volver atrás.

## Límites conocidos

- Solo para Windows 10 y 11 de 64 bits.
- No puede deshacer archivos que el programa modificó o borró, porque las
  fotos no guardan su contenido.
- Por ahora, deshacer solo está en la terminal.
