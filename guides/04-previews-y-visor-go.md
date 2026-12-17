# Guía 4 — Previews con huella SHA-256 y Visor Web Go

Cuando una inteligencia artificial crea una imagen, un gráfico o un render 3D, vos necesitás **ver con tus propios ojos** qué generó y estar seguro de que el archivo es real y no cambió en el camino.

Para eso existen los **Preview Bundles (`preview-bundle/v1`)** y el visor acompañante **`cli-craft-viewer`**.

---

## La analogía fácil: la caja sellada de evidencia

Pensá en un `preview-bundle/v1` como una **caja transparente con precinto de seguridad**:
1. Adentro guardás la imagen o archivo real (`frame.png`).
2. Cli-craft revisa los primeros bytes del archivo (*magic bytes*) para confirmar que un `.png` es de verdad una imagen PNG y no un archivo vacío renombrado.
3. Calcula su **huella digital única `SHA-256`**. Si alguien cambia un solo píxel después, la huella ya no coincide.
4. Escribe una etiqueta ordenada (`manifest.json` y `trajectory.json`) para saber qué paso la creó.

---

## Paso 1: Crear un paquete de vista previa con `cli-craft`

### Probar primero en modo ensayo seguro (`--dry-run`)

Suponiendo que tenés un archivo `frame.png` en tu carpeta de trabajo:

**Qué escribís:**
```bash
./target/release/cli-craft preview capture \
  --app blender \
  --recipe quick \
  --artifact frame.png \
  --dry-run --json
```
**Qué pasa cuando apretás Enter:**  
Cli-craft verifica los *magic bytes* del PNG, calcula su huella `SHA-256` y te muestra el plan exacto antes de escribir la caja:
```json
{"dry_run":true,"protocol":"preview-bundle/v1","app":"blender","recipe":"quick","summary":null,"artifact":{"path":"frame.png","bytes":8,"magic_format":"png","sha256":"4c4b6a3be1314ab86138bef4314dde022e600960d8689a2c8f8631802d20dab6"},"planned_actions":[{"op":"preview.write_bundle","protocol":"preview-bundle/v1","app":"blender","recipe":"quick"}]}
```

Para guardar el paquete de verdad, quitá `--dry-run`.

### Inspeccionar un paquete guardado (gastando mínimos tokens)

**Qué escribís:**
```bash
./target/release/cli-craft preview inspect --target ./mi-bundle --json
```
**Qué pasa cuando apretás Enter:**  
Te entrega un resumen súper liviano (`trajectory_summary`) para que la IA sepa cuántos pasos hay sin cargar las imágenes pesadas en texto.

---

## Paso 2: Abrir tus previews en el navegador con `cli-craft-viewer` (Go)

El visor web vive separado en la carpeta `viewer-go/`. Está escrito en **Go 1.23.6** con **0 dependencias externas** (solo librería estándar de Go) y pasó **5/5 pruebas de paridad byte-a-byte** (`go-anything gate` → `ready: true`).

### Compilar el visor (una sola vez)

**Qué escribís:**
```bash
cd viewer-go
go build -o cli-craft-viewer .
cd ..
```

### Encender el visor apuntando a una carpeta de previews

Podés probarlo ahora mismo usando la carpeta de ejemplo que ya trae el proyecto (`viewer-go/fixtures/sample-bundle`):

**Qué escribís:**
```bash
./viewer-go/cli-craft-viewer --root ./viewer-go/fixtures/sample-bundle --port 8088 --verbose
```
**Qué pasa cuando apretás Enter:**
1. En la primera línea de salida imprime el puerto asignado (`8088`).
2. Te avisa en `stderr`: `listening on http://127.0.0.1:8088`.
3. Abrís `http://127.0.0.1:8088` en tu navegador y ves el visor web embebido.
4. Para apagarlo, apretás `Ctrl + C`.

*(Tip: si pasás `--port 0`, el sistema elige automáticamente un puerto libre).*

---

## Qué rutas ofrece el visor HTTP (`cli-craft-viewer`)

| Ruta | Qué devuelve |
|---|---|
| `GET /` | Interfaz web lista para abrir en el navegador (embebida dentro del binario). |
| `GET /healthz` | Estado de salud en JSON: `{"status":"ok","protocol":"preview-bundle/v1","viewer":"cli-craft-viewer"}`. |
| `GET /api/manifest` | Manifiesto oficial del paquete `preview-bundle/v1`. |
| `GET /api/summary` | Resumen compacto de la sesión y sus artefactos. |
| `GET /api/trajectory` | Línea de tiempo de pasos (`trajectory.json`, soporta tanto arreglos como `{entries:[...]}`). |
| `GET /api/session` | Estado de sesión en vivo (`session.json`) cuando apuntás `--root` a una carpeta `--session`. |
| `GET /artifacts/<archivo>` | Descarga o vista segura del archivo verificado (con encabezado `Content-Security-Policy: sandbox`). |

### Seguridad incorporada en el visor Go
- **Solo local (`127.0.0.1`):** no expone tus archivos a internet ni a tu red Wi-Fi.
- **Bloqueo anti-escape:** revisa la ruta cruda antes de normalizarla y rechaza `\`, `%2e`, `%2f`, `%5c`, `%25`, `%00` y enlaces simbólicos (*symlinks*) que salgan de `--root`.
- **Encabezados seguros:** siempre agrega `X-Content-Type-Options: nosniff`, `Cache-Control: no-store` y `Content-Security-Policy: sandbox` en `/artifacts/`.

---

👉 **Siguiente paso:** [Guía 5 — Diccionario Fácil y Preguntas Frecuentes (FAQ)](./05-glosario-y-faq.md)
