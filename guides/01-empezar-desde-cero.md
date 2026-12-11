# Guía 1 — Empezar desde cero con Cli-craft

Esta guía está pensada para cualquier persona, incluso si nunca usaste Rust ni la terminal antes. Cada paso tiene exactamente **qué escribir** y **qué pasa cuando apretás Enter**.

---

## Antes de empezar: ¿qué es la terminal?

La terminal es una ventana donde le hablás a tu computadora escribiendo frases cortas en vez de hacer clic con el mouse.

- En **Linux**: abrí **Terminal**.
- En **macOS**: buscá **Terminal** en Spotlight (`Cmd + Espacio`).
- En **Windows**: abrí **PowerShell** o **WSL (Ubuntu)**.

---

## Paso 1: Instalar Rust (si todavía no lo tenés)

Rust es el "taller" que construye el programa `cli-craft`.

**Qué escribís para revisar si ya lo tenés:**
```bash
rustc --version
```
**Qué pasa cuando apretás Enter:**
- Si ves algo como `rustc 1.85.0` o superior: ¡ya está listo! Saltá al **Paso 2**.
- Si dice que no encuentra el comando, instalá Rust en 1 minuto:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```
Cuando termine, cerrá y abrí tu terminal de nuevo (o corré `source "$HOME/.cargo/env"`).

---

## Paso 2: Bajar el código de Cli-craft

**Qué escribís:**
```bash
git clone https://github.com/fedeclavero/Cli-craft.git
cd Cli-craft
```
**Qué pasa cuando apretás Enter:**  
Tu computadora descarga el proyecto completo en una carpeta nueva llamada `Cli-craft` y se ubica adentro.

---

## Paso 3: Construir el programa (`cli-craft`)

**Qué escribís:**
```bash
cargo build --release
```
**Qué pasa cuando apretás Enter:**  
Rust arma el programa optimizado en `./target/release/cli-craft`. La primera vez tarda unos segundos. Cuando termina, te queda un único archivo liviano de **3,9 MB**.

### (Opcional) Construir también el visor web en Go (`cli-craft-viewer`)

Si querés ver capturas visuales en el navegador (Guía 4) y tenés Go instalado (`go version`):

**Qué escribís:**
```bash
cd viewer-go
go build -o cli-craft-viewer .
cd ..
```
**Qué pasa cuando apretás Enter:**  
Se crea el visor independiente `./viewer-go/cli-craft-viewer`, sin descargar ni una sola librería de internet.

---

## Paso 4: Tus primeros 5 comandos (100% seguros)

Copiá y pegá uno por uno. Ninguno cambia ni borra archivos en tu computadora.

### Comando 1 — Saludar y confirmar versión

**Qué escribís:**
```bash
./target/release/cli-craft --version
```
**Qué pasa cuando apretás Enter:**
```text
cli-craft 0.1.0
```

### Comando 2 — Pedir los datos en formato JSON (el idioma de las IAs)

**Qué escribís:**
```bash
./target/release/cli-craft --version --json
```
**Qué pasa cuando apretás Enter:**
```json
{"name":"cli-craft","version":"0.1.0","schema_version":"1.0","standard":"agent-first-cli/2026","milestones":["m1-core-introspect-audit","m2-mcp-daemon","m3-openapi-app-manifests","m4-preview-matrix"]}
```

### Comando 3 — Ver dónde guarda sus carpetas ordenadas (`config path`)

**Qué escribís:**
```bash
./target/release/cli-craft config path --json
```
**Qué pasa cuando apretás Enter:**  
Te muestra las carpetas estándar XDG donde guardaría su configuración (sin crear ningún archivo todavía y sin ensuciar tu carpeta personal):
```json
{"config_dir":"/home/tu-usuario/.config/cli-craft","data_dir":"/home/tu-usuario/.local/share/cli-craft","state_dir":"/home/tu-usuario/.local/state/cli-craft","cache_dir":"/home/tu-usuario/.cache/cli-craft","runtime_dir":"/run/user/1000/cli-craft"}
```

### Comando 4 — Ver cómo ahorra espacio con `TOON` y `--fields`

**Qué escribís:**
```bash
./target/release/cli-craft audit list-rules --limit 3 --fields id,code,title --format toon
```
**Qué pasa cuando apretás Enter:**  
En lugar de mandarte las 33 reglas completas, te entrega solo 3 filas y 3 columnas en formato ultra-compacto:
```text
items[3]{id,code,title}:
  G1,ZERO_BLOCK_HEADLESS,Zero-Block Headless Execution
  G2,STDOUT_JSON_PURITY,Structured stdout Purity
  G3,EXIT_CODE_TRUTHFULNESS,Exit Code Truthfulness
total: 33
has_more: true
next_cursor: offset:3
```

### Comando 5 — Probar la auto-auditoría (`100/100 Gold`)

**Qué escribís:**
```bash
./target/release/cli-craft audit run --bin ./target/release/cli-craft --runs 5 --json
```
**Qué pasa cuando apretás Enter:**  
Cli-craft se revisa a sí mismo en una caja aislada y te entrega el veredicto:
- `"band": "Gold"`
- `"score": 100`
- `"gates_passed": 8` de `8`
- `"min_ms": 3.3`

---

## Solución rápida de problemas

| Mensaje que ves | Por qué pasa | Cómo lo arreglás |
|---|---|---|
| `command not found: cargo` | Rust no está instalado o falta recargar la terminal. | Corré `source "$HOME/.cargo/env"` o instalá Rust en el Paso 1. |
| `Permission denied` | El archivo no tiene permiso de ejecución. | Corré `chmod +x ./target/release/cli-craft`. |
| `UNKNOWN_FLAG` (código `2`) | Escribiste una opción con una letra mal puesta. | Corré `./target/release/cli-craft <comando> --help` para ver las opciones válidas. |
| `ROOT_ESCAPE` (código `3`) | Pasaste una ruta fuera de la carpeta actual (como `/tmp/...` o `../../...`). | Mové el archivo dentro de tu carpeta de trabajo y pasá una ruta relativa (ej. `archivo.json`). |

---

👉 **Siguiente paso:** [Guía 2 — Conectar MCP, APIs OpenAPI y Apps locales](./02-conectar-mcp-y-apis.md)
