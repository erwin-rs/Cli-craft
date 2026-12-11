# Política de Seguridad de Cli-craft

La seguridad es una pieza central de **Cli-craft**. Cuando una inteligencia artificial opera en una computadora, una sola entrada mal armada puede causar daño si el programa no tiene frenos firmes.

---

## Cómo te protege Cli-craft por diseño

1. **Memoria segura en Rust (`#![forbid(unsafe_code)]`):** el binario principal prohíbe bloques `unsafe` en tiempo de compilación.
2. **Escudo contra escape de carpetas (Gate `G7`):** `validate-path` y todos los comandos que leen o escriben archivos rechazan rutas con `..`, caracteres de control (`< 0x20`), escapes fuera de la raíz (`ROOT_ESCAPE`), doble codificación (`%`) y trucos con `?` o `#`.
3. **Prohibición estricta de `shell=True` (Gate `G7`):** `app validate` y `app run` rechazan cualquier manifiesto que intente abrir un shell (`sh -c`, `shell: true`). Solo permiten listas cerradas de argumentos directos (`argv[]`), con `timeout` obligatorio y verificación real de encabezados binarios (*magic bytes*).
4. **Higiene absoluta de secretos (Gate `G4`):** las contraseñas y tokens no se guardan en texto plano dentro de perfiles MCP ni se imprimen en `stdout` o `stderr`. La autenticación se lee por variables de entorno y se oculta automáticamente en salidas de diagnóstico.
5. **Daemon MCP privado (`0700`):** el socket Unix del daemon de sesiones se crea dentro del directorio de runtime con permisos exclusivos del usuario (`0700`), evitando acceso de otros usuarios locales.
6. **Simulación antes de actuar (`--dry-run`):** los comandos con efectos secundarios permiten ver el plan exacto en JSON antes de tocar archivos o enviar solicitudes HTTP.
7. **Visor Go confinado a `127.0.0.1`:** `cli-craft-viewer` escucha solo en loopback local (`127.0.0.1`), aplica `X-Content-Type-Options: nosniff` y `Cache-Control: no-store`, valida symlinks con `EvalSymlinks` y bloquea intentos de traversal en la ruta cruda antes de normalizar el pedido HTTP.
8. **Cero telemetría:** Cli-craft no llama a servidores externos por su cuenta y respeta `DO_NOT_TRACK=1`.

---

## Versiones soportadas

| Versión | Estado de soporte de seguridad |
|---|---|
| `0.1.x` (`main`) | Soportada activamente |

---

## Cómo reportar una vulnerabilidad

Si encontrás un fallo de seguridad:

1. **No abras un Issue público** con los detalles para explotarlo.
2. Usá la función **Security Advisories (Report a vulnerability)** del repositorio en GitHub:  
   `https://github.com/fedeclavero/Cli-craft/security/advisories/new`
3. Incluí en tu reporte:
   - Qué comando y versión usaste (`cli-craft --version --json`).
   - Los pasos mínimos para reproducir el problema.
   - Qué esperabas que pasara y qué pasó realmente.

Responderemos lo antes posible para confirmar el problema, publicar un parche verificado con tests y dar crédito si así lo deseás.
