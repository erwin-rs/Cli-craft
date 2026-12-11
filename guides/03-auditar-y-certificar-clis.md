# Guía 3 — Auditar y certificar cualquier CLI (Las 8 Reglas Críticas)

¿Cómo sabés si un programa de consola está listo para que una inteligencia artificial lo use sin quedarse trabada ni meter la pata?

Pensalo como la **revisión técnica vehicular (VTV / ITV) de un auto**:
- Antes de mirar si la pintura brilla, el inspector revisa **8 puntos obligatorios** (frenos, cinturones, luces, dirección).
- Si falla **uno solo**, el auto **no sale a la calle**, aunque el resto sea perfecto.

En **Cli-craft**, esos 8 puntos obligatorios se llaman **Hard Gates (`G1` a `G8`)**.

---

## Las 8 Reglas Obligatorias (`G1`–`G8`) explicadas fácil

| Regla | Nombre técnico | Explicación sencilla | Qué pasa si falta |
|---|---|---|---|
| **`G1`** | `ZERO_BLOCK_HEADLESS` | **Nunca se queda congelado.** Si no hay una persona mirando, jamás espera que aprietes una tecla. | La IA se queda esperando para siempre hasta que se corta la sesión. |
| **`G2`** | `STDOUT_JSON_PURITY` | **Habla limpio.** Cuando pedís JSON, entrega solo JSON válido, sin colores ANSI ni dibujos metidos en el medio. | El lector JSON se rompe y la IA no entiende la respuesta. |
| **`G3`** | `EXIT_CODE_TRUTHFULNESS` | **Dice la verdad con su código.** `0` = salió bien; `2` = mal escrito; `3` = dato inválido; `6` = no existe. | El programa falla pero dice "todo bien (`0`)", y la IA sigue adelante sobre un error. |
| **`G4`** | `SECRET_HYGIENE` | **Nunca muestra contraseñas.** Si hay una clave o token en el ambiente, jamás se escapa en la pantalla ni en los errores. | Tus contraseñas terminan pegadas en el historial de la IA o en logs públicos. |
| **`G5`** | `EXECUTION_INTEGRITY` | **Cero respuestas inventadas.** Si falta un archivo o programa real, falla con honestidad en vez de simular un éxito falso. | La IA cree que exportó tu archivo, pero en realidad no existe o está vacío. |
| **`G6`** | `FAIL_LOUD_UNKNOWN_FLAGS` | **Avisa cuando escribiste una opción que no existe.** No ignora errores en silencio. | La IA inventa una opción `--hacer-magia` y nunca se entera de que fue ignorada. |
| **`G7`** | `BASIC_INPUT_SECURITY` | **Frena rutas tramposas y comandos peligrosos.** Bloquea `../../etc/passwd`, escapes de carpeta y `shell=True`. | Una alucinación de la IA puede leer o tocar archivos privados fuera del proyecto. |
| **`G8`** | `REPRODUCIBLE_HEADLESS_RUN` | **Funciona igual en cualquier equipo sin pantalla.** `--help` y `--version` responden limpio sin pedir configuraciones manuales. | No podés usarlo en servidores, CI ni contenedores automáticos. |

---

## Cómo auditar cualquier CLI con un solo comando

Cli-craft crea una **carpeta aislada temporal** (una "caja de arena") para que la prueba nunca toque tus archivos reales, corre las pruebas y te devuelve el puntaje del **0 al 100**.

### Ver la lista de reglas que revisa el auditor

**Qué escribís:**
```bash
./target/release/cli-craft audit list-rules --kind gate --json
```
**Qué pasa cuando apretás Enter:**  
Te muestra las 8 reglas bloqueantes (`G1` a `G8`). Si sacás `--kind gate`, ves las **33 reglas totales** (8 Hard Gates + 25 criterios puntuados en 7 dimensiones).

### Correr la auditoría real sobre un programa

**Qué escribís:**
```bash
./target/release/cli-craft audit run --bin ./target/release/cli-craft --runs 5 --json
```
**Qué pasa cuando apretás Enter:**  
Ves el boletín completo en JSON:
- `band`: la medalla obtenida (`Gold`, `Silver`, `Bronze` o `Non-Compliant`).
- `score`: puntaje de `0` a `100` (sumando las 7 dimensiones `D1`–`D7`).
- `gates_passed`: cuántas de las 8 reglas críticas pasaron (`8` de `8` en `cli-craft`).
- `cold_start_ms`: velocidad de arranque medida en 5 corridas (`min_ms: 3.3`, `median_ms: 4.23`).
- `home_pollution`: confirma si el programa ensució tu carpeta personal (`"clean": true`).

> Si querés auditar otro programa instalado en tu computadora (por ejemplo `git` o una herramienta tuya), solo cambiá `--bin ./target/release/cli-craft` por el nombre o ruta de ese programa.

---

## Cómo se leen las medallas (Bandas)

| Medalla | Qué necesita | Qué significa |
|---|---|---|
| 🥇 **Gold** | `90–100` puntos **y** `8/8` Gates PASS | Nivel de referencia. Lista para agentes autónomos en producción. |
| 🥈 **Silver** | `75–89` puntos **y** `8/8` Gates PASS | Apta para producción con mejoras menores pendientes. |
| 🥉 **Bronze** | `60–74` puntos **y** `8/8` Gates PASS | Funcional en transición; conviene mejorar economía de tokens o introspección. |
| ⛔ **Non-Compliant** | Menos de `60` puntos **o** fallar al menos 1 Gate | **Bloqueada.** Puede colgarse, filtrar secretos o engañar a la IA. |

**Dato real de auditoría:**
- **Cli-craft:** `100 / 100` · `8 / 8` Gates PASS → **Gold**.
- **HKUDS/CLI-Anything:** `15,5 / 100` · `1 / 8` Gates PASS → **Non-Compliant**.

---

👉 **Siguiente paso:** [Guía 4 — Previews con huella SHA-256 y Visor Web Go](./04-previews-y-visor-go.md)
