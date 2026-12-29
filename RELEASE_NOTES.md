Deshacer desde la app, copias de seguridad y actualizaciones manuales.

## Descarga

Baja `soplon-v0.2.0-windows-x64.zip`, descomprímelo y abre `soplon-app.exe`
(la app) o `soplon.exe` (la terminal). No hace falta instalar nada. Si ya
tienes la v0.1.0, sustituye los dos `.exe`; a partir de esta versión puedes
actualizar desde la propia app.

El zip no está firmado, así que Windows SmartScreen puede avisar la primera
vez: pulsa «Más información» y «Ejecutar de todas formas». Para comprobar que
el zip es el original, compara su SHA-256 con el archivo `.sha256`:

```text
certutil -hashfile soplon-v0.2.0-windows-x64.zip SHA256
```

## Novedades

- **Deshacer en la app.** Después de comparar dos fotos guardadas,
  «Deshacer instalación» enseña el mismo plan que la terminal (lo que hará,
  lo que no tocará y por qué, y lo que no se puede deshacer) y no cambia nada
  hasta que lo confirmas.
- **Copias de seguridad.** Una página nueva con cada deshacer y un botón
  «Restaurar», que solo devuelve lo que siga como lo dejó el deshacer.
- **Actualizaciones manuales.** «Acerca de → Buscar actualizaciones» en la
  app, o `soplon actualiza` en la terminal. Soplón solo se conecta a GitHub
  cuando lo pides, comprueba el SHA-256 antes de cambiar nada y, si algo
  falla, deja los `.exe` de antes.
- **Nombres completos.** Las categorías largas ya no se cortan en el menú.
- **Plan de deshacer más corto en la terminal.** Lo que no se toca sale
  agrupado por motivo; `--todo` enseña la lista entera.
- La app usa también tus reglas de `ruido.txt`, igual que la terminal.
