# Preguntas frecuentes

## ¿Necesito instalar Rust, compilador C, Git, Node o Python en Windows?

**No.** Con los binarios precompilados de GitHub Releases (`cli-craft.exe` + `cli-craft-runtime.exe`), Cli-craft funciona en una PC Windows 10/11 recién salida de fábrica usando solo PowerShell integrado. Empaqueta CLIs nativas independientes en milisegundos sin compilador.

Solo te avisa e indica qué instalar (globalmente o en una carpeta local/temporal como `.cli-craft-tools/`) si el objetivo puntual lo exige estrictamente: por ejemplo Node.js para hacer ingeniería inversa con REA, o Rust si editás código fuente Rust y pedís `--build-mode compile`.

## ¿Qué queda instalado?

Una CLI nativa independiente con su contrato embebido (`commands.json`), más una carpeta de proyecto con `SKILL.md`, `coverage.json`, pruebas y código fuente auditable. Podés desinstalar Cli-craft y la CLI creada sigue funcionando sola contra su servicio o programa real.

## ¿Cómo se integra REA (`morluto/rea`)?

Cli-craft no copia ni duplica el código de REA. En cambio, enlaza e invoca a [REA](https://github.com/morluto/rea) bajo demanda (`rea` en PATH o `npx -y rea-agents`) para hacer ingeniería inversa de apps, webs, binarios o juegos sin CLI ni API pública, e importa esa evidencia directo al workspace de construcción.

## ¿Cómo la usa una IA?

El agente solo necesita acceso a la terminal. Puede empezar ejecutando `cli-craft env check --json`, consultar `NOMBRE schema`, pedir `NOMBRE schema COMANDO` y leer el `SKILL.md` generado. La salida JSON se acota con `--fields`, `--page-size`, `--offset`, `--max-bytes` y `--result-file`.

## ¿Qué significa que una capacidad esté verificada?

Que se ejecutó un caso real del inventario contra el ejecutable construido y devolvió lo esperado (`--verify`). Una operación que falló (por ejemplo HTTP 403) o un símbolo descubierto por REA sin probar todavía queda marcado como `gap` hasta ser verificado.

## ¿Cómo actualizo un cliente?

Para rehacerlo desde cero, repetí el comando original con `--replace`. El proyecto y el programa anteriores quedan en `.cli-craft-backups/`. Para renovar solo el motor y conservar tus cambios, usá `cli-craft generate --update PROYECTO --output CARPETA_NUEVA`.

## ¿Por qué veo `[REDACTED]`?

Ese campo contiene una credencial. Si la necesitás, agregá `--show-secrets --result-file archivo.json` y queda en un archivo privado. Los tokens de paginación, los identificadores `key` y los contadores no se ocultan.
