# Empezar desde cero (Windows, macOS y Linux — sin instalar compiladores)

Cli-craft (`0.5.0`) es un **constructor de CLIs independientes** diseñado para funcionar de forma nativa (**native-first**) en Windows, macOS y Linux **sin tener que instalar Rust, compilador C, Git, Node.js ni Python**.

Solo cuando una tarea puntual realmente exige una herramienta externa (por ejemplo Node.js para hacer ingeniería inversa con REA, o Rust si querés compilar código Rust personalizado), Cli-craft te avisa claramente y te da las dos opciones: instalarla globalmente o temporalmente en una carpeta local/temporal (`.cli-craft-tools/`).

## 1. Descargá Cli-craft (con herramientas que ya trae tu sistema)

### En Windows (PowerShell integrado en Windows 10/11)

```powershell
irm https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.ps1 -OutFile get-cli-craft.ps1
.\get-cli-craft.ps1 -AddToPath
# ¿Preferís no tocar el sistema global? Usá: .\get-cli-craft.ps1 -Local   (o -Temp)
```

### En Linux o macOS (`curl` y `tar` integrados)

```sh
curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.sh | sh
# ¿Preferís una carpeta local o temporal?
# curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.sh | CLI_CRAFT_INSTALL_DIR="$PWD/.cli-craft-tools/bin" sh
```

Esto instala juntos **`cli-craft`** y **`cli-craft-runtime`**, lo que permite empaquetar CLIs nativas en milisegundos sin compilar nada. Verificá tu entorno:

```sh
cli-craft env check --json
```

## 2. Creá tu primera CLI independiente (sin compilador)

```sh
cli-craft generate --openapi examples/petstore.json --name petstore --install
petstore schema --fields command
petstore pets list --limit 3 --dry-run
```

- El proyecto queda en `~/cli-projects/petstore` (Windows: `%USERPROFILE%\cli-projects\petstore`).
- El ejecutable queda en `~/.local/bin/petstore` (Windows: `%LOCALAPPDATA%\cli-craft\bin\petstore.exe`).
- Podés borrar Cli-craft después y **`petstore` sigue funcionando solo**.
- Si preferís mantener el ejecutable runtime sin modificar (por políticas de antivirus/SmartScreen), agregá `--bundle sidecar`.

## 3. Cuando NO existe CLI ni API pública: ingeniería inversa con REA

Si querés crear una CLI desde cero para una aplicación, web, juego o binario que no tiene CLI ni documentación oficial, Cli-craft se apoya en **[REA (Reverse Engineer Anything)](https://github.com/morluto/rea)** (sin copiar su código adentro del repo):

```sh
# Verificá si REA está disponible (si falta, Cli-craft te avisa cómo instalar Node/REA global o temporalmente)
cli-craft env check --for rea --json

# Analizá un artefacto, app JS/Electron, app desktop, APK, .NET o cualquier comando de REA
cli-craft research ./mi-app --rea artifact --output estudio
cli-craft research ./mi-app --rea-cmd analyze-javascript-application --output estudio-js
```

También podés combinar el análisis de REA con tráfico real observado (`--observations` / `--get`) y documentación (`--docs`) en un mismo workspace, o importar evidencia JSON que el agente haya capturado directo con REA (`--rea-evidence`).

Seguí con [Integraciones y REA](02-conectar-mcp-y-apis.md) o la [referencia completa](generation.md).
