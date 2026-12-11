# Guía 5 — Diccionario Fácil y Preguntas Frecuentes (FAQ)

Si alguna palabra técnica te sonó rara, acá está traducida a español simple y cotidiano.

---

## Diccionario Fácil (de la A a la Z)

- **Agente IA (AI Agent):** Un programa con inteligencia artificial (como Claude Code, Codex o Cursor) que no solo conversa, sino que puede ejecutar comandos y usar herramientas para ayudarte.
- **ANSI (códigos ANSI):** Símbolos invisibles que las terminales usan para pintar colores o animaciones. Para un humano se ven lindos, pero si se cuelan adentro de un JSON rompen a la IA. Cli-craft nunca mete ANSI en salidas JSON.
- **`argv[]` (ejecución directa):** Pasar un programa y sus datos separados en cajitas individuales, sin pasar por el intérprete de consola (`shell`). Evita que un texto mal escrito ejecute comandos extra por accidente.
- **Binario único:** Todo el programa compilado en un solo archivo listo para correr (`cli-craft`, `3,9 MB`), sin necesitar instalar Python, Node ni decenas de librerías aparte.
- **CLI (Command-Line Interface):** Un programa que manejás escribiendo órdenes cortas en texto. Es el idioma más barato y exacto para conectar agentes IA.
- **Cold-start (Arranque en frío):** Cuánto tarda un programa en despertarse, hacer su tarea y terminar. `cli-craft` tarda **3,3 ms**; un wrapper en Python/Node suele tardar entre **99 y 1.144 ms**.
- **Daemon (Asistente silencioso):** Un proceso chiquito que queda despierto en segundo plano (usando un socket Unix privado `0700`) para no perder tiempo abriendo la misma conexión MCP una y otra vez.
- **`--dry-run` (Ensayo seguro):** Una opción que te deja ver qué haría el comando (en JSON claro) antes de modificar archivos o mandar solicitudes por internet.
- **Exit Code (Código de salida):** El número secreto que devuelve todo programa al terminar. En Cli-craft siempre significa lo mismo:
  - `0` = Todo salió bien.
  - `1` = Error del sistema o disco.
  - `2` = Escribiste mal el comando o una opción no existe.
  - `3` = Un dato no pasó la validación de seguridad (o falta algo en `preflight`).
  - `4` = Problema de permiso o contraseña.
  - `5` = Falla temporal de red o tiempo agotado (se puede reintentar).
  - `6` = Lo que pediste no existe.
  - `130` = Lo cancelaste con `Ctrl + C`.
- **Hard Gates (`G1`–`G8`):** Las 8 reglas obligatorias de seguridad y calidad del Estándar Agent-First CLI 2026. Si fallás una sola, el CLI no aprueba.
- **JSON / NDJSON / TOON:** Tres maneras ordenadas de entregar datos:
  - **JSON:** El formato universal con llaves `{ "clave": "valor" }`.
  - **NDJSON:** Un objeto JSON por línea, ideal para listas largas.
  - **TOON:** Formato tabular compacto que repite los nombres de columnas una sola vez y ahorra entre **30% y 60%** de tokens.
- **Magic Bytes:** Los primeros bytes internos de un archivo. Sirven para confirmar que `foto.png` es de verdad una imagen PNG y no un archivo vacío con el nombre cambiado.
- **MCP (Model Context Protocol):** Un protocolo para conectar IAs con herramientas externas. Usado en crudo puede gastar decenas de miles de tokens en definiciones; Cli-craft lo vuelve rápido y liviano.
- **OpenAPI 3.x:** Un archivo estándar que describe qué URLs y parámetros acepta una API web.
- **Path Traversal (`../../`):** Un truco (o error de una IA) que usa `..` para escaparse de la carpeta permitida e intentar leer archivos privados del sistema. Cli-craft lo bloquea siempre.
- **RFC 9457:** Un formato estándar para avisos de error en JSON. Incluye `code`, `message`, `retryable` (si conviene reintentar) y `recovery_hint` (cómo arreglarlo).
- **SHA-256:** Una huella digital matemática de un archivo. Dos archivos distintos no comparten la misma huella; sirve para comprobar que una captura no fue alterada.
- **`SKILL.md`:** Una hoja de trucos corta (`5,8 KB` en Cli-craft) que le entregás a tu IA para que aprenda los 23 comandos sin leer manuales gigantes.
- **Token:** La unidad de texto que procesan las inteligencias artificiales (aproximadamente ¾ de una palabra). Menos tokens significa menor costo, menor latencia y mejores respuestas.
- **XDG Base Directory (`XDG v0.8`):** La convención moderna de Linux para guardar configuración y caché en carpetas ordenadas (`~/.config/cli-craft`, `~/.local/state/cli-craft`) en lugar de llenar tu carpeta principal de archivos ocultos.

---

## Preguntas Frecuentes (FAQ)

### ¿Por qué Cli-craft está hecho en Rust y el visor en Go?
Porque cada herramienta brilla en lo suyo:
- **Rust** nos da arranque de **3,3 ms**, **0 bloques `unsafe`** (`#![forbid(unsafe_code)]`), tipos estrictos para que el esquema nunca se desactualice y un único binario de **3,9 MB**.
- **Go** nos da un servidor web local ultra-simple (`net/http` + `embed`) con **0 dependencias externas** y compilación en menos de 1 segundo, completamente desacoplado del motor principal.

### ¿Cuánto ahorra realmente frente a usar MCP directo?
En consultas estructuradas sobre conocimiento y herramientas, el diseño Agent-First con divulgación progresiva, `--fields` y `TOON` reduce el consumo en **6,7×** en promedio por consulta (y hasta **96%–99%** cuando reemplazás esquemas MCP masivos cargados por adelantado).

### ¿Qué diferencia real hay entre Cli-craft y HKUDS/CLI-Anything?
`HKUDS/CLI-Anything` es una colección de prompts y 69 wrappers independientes en Python+Click copiados a mano (que obtuvieron **15,5/100** y **1/8 Hard Gates** en la auditoría del Estándar 2026, con arranques de `99–1.144 ms`). **Cli-craft** es un motor único compilado en Rust que cumple **100/100 Gold** y **8/8 Hard Gates**, arranca en **3,3 ms**, prohíbe `shell=True`, tiene **0 telemetría** e incluye el auditor automático y los puentes dinámicos MCP/OpenAPI/App.

### ¿Funciona con Claude Code, Codex, Cursor, OpenCode o Antigravity?
**Sí.** Cualquier agente que pueda correr comandos en terminal puede usar `cli-craft`. Solo apuntalo al archivo [`SKILL.md`](../SKILL.md) (5,8 KB) y el agente descubre cada comando y su JSON Schema exacto bajo demanda.

### ¿Puedo usar `cli-craft` sin internet?
**Sí.** El auditor (`audit`), el validador de rutas (`validate-path`), las apps locales (`app`), los previews (`preview`), el visor Go (`cli-craft-viewer`) y la matriz de capacidades (`matrix --offline`) funcionan 100% sin conexión. Solo necesitan red los comandos que llaman a APIs remotas o servidores MCP en la nube.

### ¿Cómo verifico que mi copia local sigue 100% saludable?
Corré estos tres comandos dentro de la carpeta del repositorio:
```bash
cargo test
./target/release/cli-craft audit run --bin ./target/release/cli-craft --runs 5 --json
cd viewer-go && go test -race ./... && cd ..
```
Deberías ver **78/78 tests de Rust en verde**, **100/100 Gold (8/8 Gates PASS)** y todos los tests de Go en verde.
