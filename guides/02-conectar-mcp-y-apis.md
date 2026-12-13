# Integraciones y descubrimiento

Ejecutá estos ejemplos desde el repositorio después de [instalar](01-empezar-desde-cero.md).

## Servidores MCP

```bash
cli-craft mcp register --name notas-demo --transport stdio \
  --command python3 --args "$PWD/examples/notes-server.py"
cli-craft generate --mcp notas-demo --name notas --install
notas count-words --text "hola desde Córdoba"
```

La respuesta es `{"words":3}`. El cliente generado necesita Python y el archivo del servidor. Usa el protocolo MCP directamente. También podés pasar un perfil JSON con los campos command y args, o una URL HTTP con header_env. Los secretos van en variables de entorno.

## Programas y CLIs existentes

```bash
cli-craft generate --cli git --name git-client --install
git-client status -- --short
cli-craft generate --app examples/words.json --name palabras --install
palabras count --file README.md
```

El primer caso analiza la ayuda y permite reenviar argumentos después de `--`. El segundo define un comando específico con parámetros tipados. El manifiesto se compila con el cliente.

## Aplicaciones de escritorio

```bash
cli-craft generate --app blender --install
blender-cli scene create --output escena.blend
blender-cli object add --input escena.blend --output otra.blend --shape sphere --name Bola --x 2
blender-cli scene inspect --input otra.blend
blender-cli render --input otra.blend --output vista.png
```

Para ejecutar estas operaciones necesitás Blender disponible en PATH. Cada cambio escribe un archivo nuevo. La integración incluida cubre cinco comandos.

## Webs y juegos

La [referencia](generation.md) muestra un lector de páginas HTML y un ejemplo de un juego. En el segundo, REA analiza un módulo local y encuentra las funciones exportadas. El agente revisa esas funciones y crea un adaptador de Node que llama al módulo de verdad. El inventario contiene entradas de prueba y las respuestas esperadas.

```bash
export SCOREBOARD_MODULE="$PWD/examples/scoreboard/game.js"
cli-craft research examples/scoreboard --rea javascript --output estudio-juego
cli-craft generate --app examples/scoreboard-app.json --script examples/scoreboard-adapter.js \
  --inventory examples/scoreboard-inventory.json --evidence estudio-juego/rea.json \
  --verify --strict --name puntajes --install
puntajes best --scores '[{"name":"Sol","points":4},{"name":"Paz","points":8}]'
```

Para otro juego o web, el agente debe investigar los flujos permitidos, escribir el adaptador específico y probarlo. No hay garantía de descubrir todas las funciones a partir de una URL o un archivo.
