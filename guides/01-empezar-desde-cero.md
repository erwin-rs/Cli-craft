# Creá tu primera CLI independiente

En Linux necesitás Git, Rust estable (1.89+) con Cargo y compilador de C (ya no hace falta CMake ni GNU coreutils). La primera compilación descarga dependencias y las siguientes reutilizan la caché en `$XDG_CACHE_HOME/cli-craft/target`. El proyecto generado queda en tu carpeta personal y podés moverlo a otro repositorio.

```bash
git clone https://github.com/fedeclavero/Cli-craft.git
cd Cli-craft
cargo install --path . --locked
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
cli-craft --version
cli-craft generate --openapi examples/petstore.json --name petstore --install
petstore schema --fields command
petstore pets list --limit 3 --dry-run
```

El ejemplo usa una dirección ficticia. Podés simular las tres operaciones sin mandar solicitudes. Si le pasás texto a `--limit`, el comando falla antes de conectarse.

- El código queda en `~/cli-projects/petstore`.
- El programa se instala en `~/.local/bin/petstore`.
- En el proyecto vas a encontrar `README.md`, `SKILL.md`, `coverage.json`, pruebas y un contrato editable llamado `commands.json`.
- Para elegir otros destinos usá `--output` y `--bin-dir`. Si existen, el generador se detiene para que conserves tu trabajo.

Podés desinstalar Cli-craft y seguir usando el ejecutable. Para hacer solicitudes reales necesitás un servicio compatible y las credenciales que exija. El programa generado incluye su cliente y su contrato.

## Cuando todavía no conocés la herramienta

Pedile al agente que lea [la guía de construcción](../skills/cli-craft/SKILL.md). Primero tiene que observar operaciones reales en un entorno autorizado y registrar qué devuelven. Después contrasta esos resultados con la documentación. Usá REA si hay que estudiar archivos locales y un adaptador propio cuando las funciones requieran lógica adicional.

Probalo sin conexión con respuestas de ejemplo.

```bash
cli-craft research https://api.example.com/v1 \
  --observations examples/observations.json \
  --docs examples/petstore.json --output estudio
cli-craft generate estudio --inventory estudio/inventory.json --name mascotas --install
mascotas schema --fields command
```

Abrí `estudio/research.json` para ver campos y diferencias. Las respuestas contienen un listado exitoso y un error. El alta y la baja aparecen solo en la documentación. Por eso la nueva CLI tiene un comando y quedan dos funciones pendientes en `~/cli-projects/mascotas/coverage.json`.

Seguí con [MCP, programas y REA](02-conectar-mcp-y-apis.md) o la [referencia completa](generation.md).
