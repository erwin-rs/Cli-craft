# Guía 2 — Conectar MCP, APIs OpenAPI y Apps locales

En esta guía vas a ver cómo **Cli-craft** reemplaza configuraciones pesadas e inseguras por tres puentes ordenados: **MCP**, **OpenAPI 3.x** y **Apps locales**.

---

## 1. Conectar servidores MCP (sin quemar tu presupuesto de tokens)

### La analogía fácil
Un servidor MCP común le entrega a tu IA una **guía telefónica entera** al principio de cada conversación. Además, muchos wrappers viejos vuelven a abrir Node.js desde cero en cada clic (tardando más de 1 segundo por vez).

**Cli-craft** hace dos cosas distintas:
1. Guarda el perfil del servidor sin guardar contraseñas en texto plano (`mcp register`).
2. Enciende un **asistente silencioso privado** (*daemon* sobre socket Unix con permisos `0700`) para que cada llamada salga en milisegundos y solo pidas las herramientas que realmente necesitás (`--fields`).

### Registrar un servidor MCP en modo ensayo seguro (`--dry-run`)

**Qué escribís:**
```bash
./target/release/cli-craft mcp register \
  --name github \
  --transport stdio \
  --command npx \
  --args -y,@modelcontextprotocol/server-github \
  --dry-run --json
```
**Qué pasa cuando apretás Enter:**  
Como pusimos `--dry-run`, no guarda nada todavía: solo te muestra el plan exacto para que lo revises:
```json
{"dry_run":true,"changed":true,"planned_actions":[{"op":"mcp.register","name":"github","transport":"stdio","command":"npx","args":["-y","@modelcontextprotocol/server-github"],"url":null,"header_env":{},"idle_secs":300}]}
```
Cuando estés conforme, sacás `--dry-run` para registrarlo de verdad.

### Otros comandos útiles de MCP

| Comando | Para qué sirve |
|---|---|
| `cli-craft mcp list --json` | Lista los servidores registrados y si su asistente (*daemon*) está encendido. |
| `cli-craft mcp tools --server github --fields name,description --json` | Trae solo el nombre y resumen de cada herramienta (ahorrando miles de tokens). |
| `cli-craft mcp call --server github --tool list_issues --params '{"state":"open"}' --dry-run --json` | Muestra cómo llamaría a la herramienta antes de ejecutarla. |
| `cli-craft mcp daemon status --json` | Muestra el estado del socket privado `0700` (y con `stop` lo apaga). |

---

## 2. Usar cualquier API OpenAPI 3.x al vuelo

### La analogía fácil
Un archivo `OpenAPI 3.x` (`.json`) es como el **menú de un restaurante**: dice qué platos existen y qué ingredientes acepta cada uno. **Cli-craft** lee ese menú y te deja pedir platos desde la terminal validando todo antes de mandar el pedido.

### Paso A: Creá un menú de ejemplo (`petstore.json`)

**Qué escribís:**
```bash
cat > petstore.json <<'EOF'
{
  "openapi": "3.1.0",
  "info": { "title": "Pets API", "version": "1.0.0" },
  "servers": [{ "url": "https://api.example.com" }],
  "paths": {
    "/pets": {
      "get": {
        "operationId": "listPets",
        "summary": "List pets",
        "parameters": [{ "name": "limit", "in": "query", "schema": { "type": "integer" } }],
        "responses": { "200": { "description": "ok" } }
      }
    }
  }
}
EOF
```

### Paso B: Inspeccioná las operaciones sin ruido

**Qué escribís:**
```bash
./target/release/cli-craft openapi inspect --spec petstore.json --fields id,method,path --json
```
**Qué pasa cuando apretás Enter:**
```json
{"items":[{"id":"listPets","method":"GET","path":"/pets"}],"total":1,"has_more":false,"next_cursor":null}
```

### Paso C: Ensayá una llamada sin enviar tráfico real (`--dry-run`)

**Qué escribís:**
```bash
./target/release/cli-craft openapi call \
  --spec petstore.json \
  --operation listPets \
  --params '{"limit":5}' \
  --dry-run --json
```
**Qué pasa cuando apretás Enter:**  
Cli-craft verifica los parámetros y arma el pedido exacto que enviaría, sin tocar internet:
```json
{"dry_run":true,"operation":"listPets","method":"GET","url":"https://api.example.com/pets","headers":{},"query":{"limit":"5"},"body":null,"destructive":false,"planned_actions":[{"op":"http.request","method":"GET","url":"https://api.example.com/pets"}]}
```

> **Tip de seguridad:** Si la API pide clave, pasás `--auth-env MI_API_KEY` (el **nombre** de la variable de entorno, nunca la clave escrita en el comando). Cli-craft lee la clave en memoria y nunca la muestra en pantalla.

---

## 3. Ejecutar Apps locales sin `shell=True` (y por qué importa)

### ¿Por qué `shell=True` es tan peligroso?
Imaginate darle a alguien una hoja firmada en blanco. Cuando un programa usa `shell=True` (o `sh -c`), si una IA escribe mal un nombre de archivo o mete un punto y coma (`; rm -rf`), la computadora obedece la orden entera sin preguntar.

**Cli-craft prohíbe `shell=True` de forma tajante (Regla `G7`).** En su lugar, usás un **Manifiesto declarativo** que:
1. Ejecuta el programa directamente con lista cerrada de argumentos (`argv[]`).
2. Revisa que cada parámetro cumpla su tipo (`path`, `enum`, `integer`, etc.).
3. Corta la ejecución si tarda más que `timeout_ms`.
4. Comprueba que el archivo final sea real mirando sus primeros bytes (*magic bytes*, por ejemplo que un `.png` sea de verdad una imagen PNG).

### Ejemplo seguro (`manifest-ok.json`)

```json
{
  "schema_version": "1.0",
  "name": "ffmpeg-safe",
  "binary": "ffmpeg",
  "no_shell": true,
  "timeout_ms": 15000,
  "commands": {
    "export": {
      "summary": "Export PNG frame",
      "argv": ["-i", "{input}", "{output}"],
      "params": {
        "input": { "type": "path", "required": true },
        "output": { "type": "path", "required": true }
      },
      "verify_output": { "param": "output", "expected_magic": "png" }
    }
  }
}
```

**Qué escribís para validarlo:**
```bash
./target/release/cli-craft app validate --manifest manifest-ok.json --json
```
**Qué pasa cuando apretás Enter:**
```json
{"valid":true,"manifest":"manifest-ok.json","app":"ffmpeg-safe","binary":"ffmpeg","command_count":1,"no_shell":true}
```

### Qué pasa si alguien intenta colar `"shell": true`

Cli-craft lo bloquea al instante con **código de salida `3`**:
```json
{"ok":false,"error":{"type":"urn:cli-craft:error:validation","code":"SHELL_EXECUTION_FORBIDDEN","category":"validation","message":"App manifest 'unsafe-app' sets shell=true, which is forbidden by Gate G7","retryable":false,"retry_after_ms":null,"details":{"manifest":"manifest-shell.json","app":"unsafe-app"},"recovery_hint":"Remove 'shell: true' and use direct argv[] templates with explicit parameter allowlists.","next_actions":["cli-craft schema app.validate --json"]}}
```

---

👉 **Siguiente paso:** [Guía 3 — Auditar y certificar cualquier CLI (Las 8 Reglas Críticas)](./03-auditar-y-certificar-clis.md)
