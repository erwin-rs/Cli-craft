# Integraciones, ingeniería inversa con REA y adaptadores

Después de [preparar Cli-craft](01-empezar-desde-cero.md), podés construir CLIs independientes para cualquier tipo de objetivo sin necesidad de compilar Rust.

## Ingeniería inversa con REA (`morluto/rea`) cuando no existe CLI ni API

Cuando una aplicación, web, binario o juego no ofrece una CLI ni una API documentada, el agente usa **[REA](https://github.com/morluto/rea)** para inspeccionar su estructura, endpoints, exportaciones o protocolos y construir una CLI nueva desde cero:

```sh
# 1. Revisar si REA (`rea` o `npx rea-agents`) está disponible
cli-craft env check --for rea --json

# 2. Investigar con cualquier preset de REA (artifact, javascript, desktop, contract, dotnet, jvm, apk, sqlite)
cli-craft research examples/scoreboard --rea javascript --output estudio-juego

# O ejecutar cualquier subcomando de REA directamente
cli-craft research ./mi-programa.exe --rea-cmd inspect-artifact --output estudio-bin

# O importar evidencia JSON generada previamente con REA MCP / CLI y combinarla con respuestas reales
cli-craft research https://api.ejemplo.com \
  --rea-evidence ./evidencia-rea.json \
  --observations examples/observations.json \
  --output estudio-combinado
```

Con la evidencia revisada y el inventario reconciliado, construís y verificás la CLI:

```sh
export SCOREBOARD_MODULE="$PWD/examples/scoreboard/game.js"
cli-craft generate --app examples/scoreboard-app.json --script examples/scoreboard-adapter.js \
  --inventory examples/scoreboard-inventory.json --evidence estudio-juego/rea.json \
  --verify --strict --name puntajes --install
puntajes best --scores '[{"name":"Sol","points":4},{"name":"Paz","points":8}]'
```

## Adaptadores sin dependencias extra (nativos del SO)

Para lógica personalizada, Cli-craft soporta scripts integrados en el propio sistema operativo antes de pedir Python o Node:
- **Windows (cero instalaciones)**: `binary: "powershell"` (o `"pwsh"`) con `--script adapter.ps1`.
- **Linux / macOS (cero instalaciones)**: `binary: "sh"` con `--script adapter.sh`.
- **Multiplataforma opcional**: `binary: "python3"` (detecta automáticamente `python3`, `python` o `py -3` en Windows) con `--script adapter.py`, o `binary: "node"` con `--script adapter.js`.

## Servidores MCP (funciona en Windows, macOS y Linux)

```sh
cli-craft mcp register --name notas-demo --transport stdio \
  --command python3 --args "$PWD/examples/notes-server.py"
cli-craft generate --mcp notas-demo --name notas --install
notas count-words --text "hola desde Córdoba"
```

El cliente generado embebe su propio cliente MCP (stdio o Streamable HTTP). En Windows, `cli-craft mcp tools` y `cli-craft mcp call` usan invocación directa automáticamente (en Linux/macOS aprovechan el daemon Unix socket).

## APIs con OpenAPI o Swagger

```sh
cli-craft generate --openapi https://petstore3.swagger.io/api/v3/openapi.json --name tienda --install
cli-craft generate --openapi api.yaml --credential-env api_key=MI_CLAVE --name mi-api --install
```

Acepta un archivo o una dirección HTTPS, en OpenAPI 3 o Swagger 2.0. Una operación que no se puede convertir queda en `gap_details` y el resto funciona. Si la API usa OAuth 2, vos aportás el token de acceso en una variable de entorno.

## Qué comandos piden permiso

Cada comando informa su efecto en `schema COMANDO`:

- `destructive: true`: puede cambiar o borrar datos y pide `--yes`. Vale para POST, PUT, PATCH, DELETE y para las herramientas MCP que no declaran ser seguras.
- `destructive: false`: solo lee o agrega, según una declaración.
- `destructive: null`: nadie declaró el efecto. No lo tomes como seguro.

Después de revisar un comando, corregilo con `--read-only NOMBRE` (solo lee) o `--confirm NOMBRE` (gasta, envía o publica). En un manifiesto, escribí `"read_only": true` o `"destructive": true` en cada comando.

## Repositorios GitHub (sin instalar `git`)

```sh
cli-craft generate https://github.com/owner/repo --name mi-cli --install
```

Cli-craft descarga el archivo del repositorio público directamente por HTTPS y lo descomprime en Rust puro sin necesitar `git`.

## Aplicaciones locales, Blender y CLIs existentes

```sh
cli-craft generate --app blender --install
cli-craft generate --app examples/words.json --name palabras --install
cli-craft generate --cli git --name git-client --install
```
