# Cli-craft

> **El control remoto rápido y seguro para que tu inteligencia artificial use herramientas sin gastar de más ni romper nada.**

[![Estándar](https://img.shields.io/badge/Agent--First_CLI_2026-100%2F100_Gold-00E5FF?style=flat-square&labelColor=080A0E)](https://fedeclavero.github.io/Cli-craft/)
[![Hard Gates](https://img.shields.io/badge/Hard_Gates-8%2F8_PASS-00E5FF?style=flat-square&labelColor=080A0E)](#las-8-reglas-de-seguridad-hard-gates)
[![Rust](https://img.shields.io/badge/Rust-Edition_2024_%C2%B7_0_unsafe-FF1E3C?style=flat-square&labelColor=080A0E)](#arquitectura-rust--visor-go)
[![Go Viewer](https://img.shields.io/badge/Go_Viewer-0_deps_%C2%B7_5%2F5_parity-00E5FF?style=flat-square&labelColor=080A0E)](./guides/04-previews-y-visor-go.md)
[![Licencia](https://img.shields.io/badge/Licencia-Apache--2.0-FFFFFF?style=flat-square&labelColor=080A0E)](./LICENSE)

🌐 **Sitio web interactivo (con simulador de terminal y calculadora de tokens):**  
👉 **[https://fedeclavero.github.io/Cli-craft/](https://fedeclavero.github.io/Cli-craft/)**

---

## Qué es Cli-craft en 30 segundos

Imaginá que querés que un asistente de inteligencia artificial (como Claude, ChatGPT o Codex) abra una puerta.

- **La forma vieja (MCP tradicional):** cada vez que le hablás, le entregás un **libro gigante de 500 páginas** lleno de instrucciones técnicas. La IA gasta tiempo y dinero leyendo páginas que no necesita.
- **La forma Cli-craft:** le das un **control remoto con botones claros**. Apretás un botón y responde en **3,3 milisegundos** (más rápido que un parpadeo).

**Cli-craft** es un programa pequeño y súper rápido (un solo archivo de **3,9 MB** hecho en Rust) que cumple dos trabajos clave:

1. **Conecta a tu IA con el mundo real** (servidores MCP, APIs de internet y programas de tu computadora) gastando hasta **6,7 veces menos tokens** y sin colgarse nunca.
2. **Revisa y pone nota del 0 al 100** a cualquier herramienta de consola para saber si es segura para usar con inteligencia artificial.

---

## Qué problema resuelve

Cuando conectás una IA a herramientas comunes, suelen pasar cuatro dolores de cabeza. Así los corta de raíz **Cli-craft**:

| Problema común | Qué pasa en la práctica | Cómo lo resuelve **Cli-craft** |
|---|---|---|
| **Gasto gigante de tokens** | La IA lee listas enormes antes de hacer nada. Pagás de más y se "olvida" lo importante. | Pide solo los datos necesarios (`--fields`, `--limit`, formato `TOON`). Ahorra hasta **6,7×** en consultas y **96–99%** frente a esquemas MCP inflados. |
| **Lentitud en cada paso** | Cada comando abre Python o Node desde cero y tarda entre `0,1` y `1,1` segundos. | Binario nativo en Rust: arranca en **3,3 ms** (mediana **4,23 ms**). Para MCP mantiene un asistente silencioso en memoria (*daemon*). |
| **Errores confusos o mentirosos** | Un programa falla, pero responde "todo bien" (`exit 0`) o se queda congelado esperando que toques una tecla. | Nunca se congela (*Zero-Block*). Siempre devuelve un aviso claro en JSON con el motivo, si se puede reintentar y el código exacto (`0` a `6`). |
| **Riesgo de seguridad** | Una IA distraída puede escribir `../../etc/passwd`, ejecutar comandos de consola peligrosos (`shell=True`) o mostrar tus contraseñas en pantalla. | Bloquea rutas tramposas, prohíbe `shell=True`, oculta contraseñas automáticamente y deja probar antes de tocar nada (`--dry-run`). |

---

## Instalarlo en 3 pasos fáciles

No necesitás saber programar. Solo copiá y pegá cada línea en tu terminal y apretá **Enter**.

> ¿Nunca instalaste Rust? Seguí primero la [Guía 1: Empezar desde cero](./guides/01-empezar-desde-cero.md) (toma 2 minutos).

### Paso 1 — Descargá el proyecto

**Qué escribís:**
```bash
git clone https://github.com/fedeclavero/Cli-craft.git
cd Cli-craft
```
**Qué pasa cuando apretás Enter:**  
Se baja una carpeta llamada `Cli-craft` en tu computadora y entrás dentro de ella.

### Paso 2 — Armá el programa (`cli-craft`)

**Qué escribís:**
```bash
cargo build --release
```
**Qué pasa cuando apretás Enter:**  
Rust construye el archivo listo para usar en `./target/release/cli-craft` (pesa solo **3,9 MB**).

### Paso 3 — Comprobá que anda perfecto

**Qué escribís:**
```bash
./target/release/cli-craft --version
```
**Qué pasa cuando apretás Enter:**  
Ves exactamente esta línea limpia en pantalla:
```text
cli-craft 0.1.0
```

*(Opcional)* Si también querés el **visor web de capturas en Go** (`cli-craft-viewer`):
```bash
cd viewer-go && go build -o cli-craft-viewer . && cd ..
```

---

## Tus primeros 5 comandos (copiar y pegar)

Todos estos ejemplos son **100% reales** y seguros: no borran ni modifican tus archivos.

### 1. Ver la ficha técnica en formato ordenado (`--json`)

**Qué escribís:**
```bash
./target/release/cli-craft --version --json
```
**Qué pasa cuando apretás Enter:**  
El programa se presenta con datos claros que cualquier IA entiende al instante:
```json
{"name":"cli-craft","version":"0.1.0","schema_version":"1.0","standard":"agent-first-cli/2026","milestones":["m1-core-introspect-audit","m2-mcp-daemon","m3-openapi-app-manifests","m4-preview-matrix"]}
```

### 2. Pedir solo 3 reglas en formato ultra-corto (`TOON`)

**Qué escribís:**
```bash
./target/release/cli-craft audit list-rules --limit 3 --fields id,code,title --format toon
```
**Qué pasa cuando apretás Enter:**  
En vez de devolverte una lista gigante, te muestra solo 3 reglas y solo las 3 columnas que pediste, ahorrando espacio:
```text
items[3]{id,code,title}:
  G1,ZERO_BLOCK_HEADLESS,Zero-Block Headless Execution
  G2,STDOUT_JSON_PURITY,Structured stdout Purity
  G3,EXIT_CODE_TRUTHFULNESS,Exit Code Truthfulness
total: 33
has_more: true
next_cursor: offset:3
```

### 3. Probar el escudo contra rutas peligrosas (`validate-path`)

**Qué escribís:**
```bash
./target/release/cli-craft validate-path ../../etc/passwd --json
```
**Qué pasa cuando apretás Enter:**  
Cli-craft frena el intento de salir de la carpeta permitida, avisa con código `3` y explica cómo arreglarlo:
```json
{"ok":false,"error":{"type":"urn:cli-craft:error:validation","code":"PATH_TRAVERSAL","category":"validation","message":"Path traversal segment '..' is forbidden","retryable":false,"retry_after_ms":null,"details":{"input":"../../etc/passwd"},"recovery_hint":"Provide a relative path inside the workspace root without '..' segments.","next_actions":["cli-craft schema validate-path --json"]}}
```

### 4. Consultar el plano exacto de un comando (`schema`)

**Qué escribís:**
```bash
./target/release/cli-craft schema mcp.call --json
```
**Qué pasa cuando apretás Enter:**  
Te entrega el manual exacto de `mcp.call` (qué datos pide, si borra algo, qué códigos devuelve y un ejemplo listo para usar), generado directo desde el programa real para que nunca quede desactualizado.

### 5. Hacer una auditoría completa y ver la nota `100/100 Gold`

**Qué escribís:**
```bash
./target/release/cli-craft audit run --bin ./target/release/cli-craft --runs 5 --json
```
**Qué pasa cuando apretás Enter:**  
Cli-craft prueba el programa en una caja aislada, revisa las 8 reglas obligatorias (`G1`–`G8`), mide su velocidad y entrega el boletín oficial:
- `"band": "Gold"`
- `"score": 100` de `100`
- `"gates_passed": 8` de `8`
- `"min_ms": 3.3`

---

## Los 6 superpoderes de Cli-craft

```mermaid
flowchart LR
  IA["🤖 Tu IA o Terminal"] --> CORE["⚡ cli-craft (Rust · 3,9 MB · 3,3 ms)"]
  CORE --> P1["1. Auditor 100/100\n8 Hard Gates G1–G8"]
  CORE --> P2["2. Puente MCP\nDaemon Unix 0700"]
  CORE --> P3["3. OpenAPI 3.x\nConsultas + --dry-run"]
  CORE --> P4["4. Apps Locales\nargv[] · 0 shell=True"]
  CORE --> P5["5. Previews SHA-256\n+ Visor Web Go"]
  CORE --> P6["6. Matriz de Capacidades\ncan & preflight"]
```

1. **Auditor Automático (`100/100 Gold`):** Revisa cualquier CLI en una caja aislada contra las 8 reglas críticas (`G1`–`G8`) y 25 criterios del Estándar Agent-First CLI 2026.
2. **Puente MCP + Daemon Unix (`0700`):** Conecta servidores MCP por `stdio` o HTTP y mantiene la sesión viva en segundo plano con permisos privados (`0700`). Evita volver a abrir procesos pesados en cada llamada.
3. **Proyector OpenAPI 3.x al vuelo:** Leés un archivo OpenAPI y lo convertís al instante en comandos con validación de parámetros y simulación segura (`--dry-run`) antes de enviar nada por red.
4. **Apps Locales sin `shell=True`:** Permite ejecutar programas locales mediante manifiestos declarativos con listas cerradas de parámetros, `timeout` obligatorio y verificación real de archivos (*magic bytes*). Bloquea `shell=True` de raíz.
5. **Preview Bundles `SHA-256` + Visor Web Go:** Empaqueta imágenes o capturas en una "caja sellada" (`preview-bundle/v1`) con huella digital `SHA-256` y las abre en el navegador usando `cli-craft-viewer` (hecho en Go sin dependencias externas).
6. **Matriz de Capacidades (`can` / `preflight`):** Preguntás qué herramienta sirve para una tarea (`matrix can`) y comprobás de antemano si falta instalar algo (`matrix preflight`, que avisa con código `3` si falta una pieza).

---

## Comparativa real: Cli-craft vs. HKUDS/CLI-Anything

Todos los números de esta tabla fueron medidos en pruebas reales y auditadas sobre ambos proyectos (ver informe técnico en nuestra investigación):

| Qué medimos | **Cli-craft** (Este proyecto) | **HKUDS/CLI-Anything** | Qué significa para vos |
|---|---:|---:|---|
| **Nota Estándar CLI 2026** | **100 / 100 (Gold)** | 15,5 / 100 (Non-Compliant) | Cli-craft cumple el estándar completo de punta a punta. |
| **Reglas Críticas (Hard Gates)** | **8 / 8 PASS** | 1 / 8 PASS (`7 FAIL`) | Cero bloqueos, cero mentiras en códigos, cero fugas. |
| **Velocidad de arranque** | **3,3 ms** (mediana 4,23 ms) | 99 – 1.144 ms | Hasta **300 veces más rápido** en cada paso. |
| **Peso del manual `SKILL.md`** | **5,8 KB** (88 líneas) | Hasta 86 KB en volcados | Tu IA gasta una fracción mínima de contexto. |
| **Arquitectura** | **1 binario Rust (3,9 MB)** + visor Go opcional | 69 copias separadas en Python+Click | Un solo motor ordenado en lugar de código copiado 63 veces. |
| **Código inseguro (`unsafe` / `shell=True`)** | **0 `unsafe`** · **0 `shell=True`** | Múltiples `shell=True` y riesgos RCE | Protección real por diseño, no solo en papel. |
| **Pruebas verificadas** | **78/78 tests Rust** · **32/32 spec** · **5/5 paridad Go** | Sin compuerta de conformidad automática | Cada comando está verificado con casos reproducibles. |
| **Privacidad y carpetas** | **XDG v0.8 limpio** · **0 telemetría** | Escribe en `$HOME` y envía PostHog | Respeta tu equipo y `DO_NOT_TRACK=1`. |

---

## Arquitectura: Rust + Visor Go

Cli-craft separa el trabajo en dos piezas limpias:

- **`cli-craft` (Rust, edición 2024):** Es el motor principal. Usa `#![forbid(unsafe_code)]` (prohíbe código inseguro de memoria), 6 dependencias mínimas (`clap`, `serde`, `serde_json`, `sha2`, `tempfile`, `ureq`) y ofrece **23 comandos** con 4 niveles de introspección (`SKILL.md`, `--help`, `schema`, ejemplos).
- **`cli-craft-viewer` (Go 1.23.6, carpeta `viewer-go/`):** Es el visor web opcional para abrir carpetas `preview-bundle/v1` en `127.0.0.1`. Tiene **0 dependencias externas** (solo librería estándar de Go) y pasó **5/5 pruebas de paridad byte-a-byte** con `go-anything gate` (`ready: true`).

---

## Guías paso a paso (escritas en español claro)

Elegí la guía según lo que quieras hacer hoy:

1. 📘 [**Guía 1 — Empezar desde cero**](./guides/01-empezar-desde-cero.md) — Instalar Rust, compilar `cli-craft`, correr tus primeros 5 comandos y resolver dudas comunes.
2. 🔌 [**Guía 2 — Conectar MCP, APIs OpenAPI y Apps locales**](./guides/02-conectar-mcp-y-apis.md) — Cómo registrar herramientas, usar `--dry-run` y por qué `shell=True` está bloqueado.
3. 🛡️ [**Guía 3 — Auditar y certificar cualquier CLI**](./guides/03-auditar-y-certificar-clis.md) — Las 8 reglas de seguridad (`G1`–`G8`) explicadas como la revisión técnica de un auto.
4. 🖼️ [**Guía 4 — Previews con huella SHA-256 y Visor Go**](./guides/04-previews-y-visor-go.md) — Guardar evidencia visual verificada y verla en tu navegador.
5. 📖 [**Guía 5 — Diccionario Fácil y Preguntas Frecuentes (FAQ)**](./guides/05-glosario-y-faq.md) — Todas las palabras técnicas traducidas a español cotidiano.
6. 🤖 [**Manual compacto para Agentes IA (`SKILL.md`)**](./SKILL.md) — Los 23 comandos, flags globales y códigos de salida en solo 5,8 KB.

---

## Diccionario Fácil (versión exprés)

- **CLI (Interfaz de Línea de Comandos):** Un programa que manejás escribiendo órdenes cortas en una pantalla negra (la terminal), en vez de hacer clic con el mouse.
- **Token:** Los "pedacitos de palabra" que lee una inteligencia artificial. Menos tokens = respuestas más rápidas, más baratas y menos errores.
- **JSON / TOON / NDJSON:** Tres formas ordenadas de entregar datos. `JSON` es el formato estándar con llaves `{}`; `TOON` quita repeticiones para ahorrar espacio; `NDJSON` envía un dato por línea para listas largas.
- **`--dry-run` (Ensayo seguro):** Le dice al programa: *"mostrame qué harías, pero no cambies ni envíes nada todavía"*.
- **Daemon (Asistente silencioso):** Un proceso chiquito que queda despierto en segundo plano para responder rápido sin tener que arrancar todo de cero cada vez.
- **Hard Gates (`G1`–`G8`):** Las 8 reglas eliminatorias de seguridad y calidad. Si una herramienta falla aunque sea una, no puede pasar.

---

## Preguntas Frecuentes (FAQ)

<details>
<summary><strong>¿Necesito saber programar en Rust o Go para usar Cli-craft?</strong></summary>

No. Solo necesitás compilarlo una vez con `cargo build --release` (un solo comando) y después lo usás como cualquier comando normal o se lo entregás a tu agente de IA junto con el archivo `SKILL.md`.
</details>

<details>
<summary><strong>¿Cli-craft reemplaza a MCP o trabaja con MCP?</strong></summary>

Trabaja **con** tus servidores MCP existentes y los vuelve mucho más rápidos y livianos. Con `cli-craft mcp register` conectás cualquier servidor MCP (`stdio` o HTTP) y tu IA lo usa por consola sin cargar miles de tokens de golpe.
</details>

<details>
<summary><strong>¿Cli-craft envía datos míos o telemetría a internet?</strong></summary>

**Nunca.** Cli-craft tiene **0 telemetría**, respeta `DO_NOT_TRACK=1` y guarda su configuración únicamente en las carpetas estándar XDG de tu equipo (`~/.config/cli-craft`).
</details>

<details>
<summary><strong>¿Puede romper archivos de mi computadora si una IA se equivoca?</strong></summary>

Tiene múltiples capas de freno: bloquea escapes de carpeta (`../`), rechaza `shell=True`, oculta secretos automáticamente y soporta `--dry-run` para revisar cualquier acción antes de ejecutarla.
</details>

---

## Contribuir, Seguridad y Licencia

- **Cómo colaborar:** leé [CONTRIBUTING.md](./CONTRIBUTING.md).
- **Reportar un fallo de seguridad:** leé [SECURITY.md](./SECURITY.md).
- **Licencia:** distribuido bajo [Apache License 2.0](./LICENSE).
