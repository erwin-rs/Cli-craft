# Preguntas frecuentes

## ¿Qué queda instalado?

Una CLI Rust con contrato propio. Si generaste un cliente de una API, sigue necesitando el servicio. Si creaste una integración de Blender, necesitás Blender. El generador no participa en las llamadas.

## ¿Cómo la usa una IA?

El agente necesita acceso a una terminal con permisos adecuados. Puede ejecutar `NOMBRE schema`, consultar `NOMBRE schema COMANDO` y leer el SKILL.md del proyecto. La salida JSON se puede filtrar con --fields. Las listas admiten --page-size y --offset.

## ¿Cuánto se ahorra?

Depende del modelo, la tarea y el tamaño de las respuestas. Para medirlo, compará dos ejecuciones equivalentes con el mismo tokenizador. Incluí el descubrimiento, las llamadas y los reintentos. La estimación de mcp tools divide bytes por cuatro y compara dos representaciones del catálogo.

## ¿Qué significa que una capacidad esté verificada?

Se ejecutó un caso del inventario contra el cliente compilado y respondió lo esperado. Una operación observada con error, por ejemplo HTTP 403, queda pendiente si nunca dio una respuesta exitosa. Una función encontrada por REA necesita revisión y pruebas.

## ¿Qué pasa si cambia la aplicación?

Repetí la investigación para la nueva versión en una carpeta distinta. Compará los inventarios y los contratos en commands.json. Conservá cambios manuales y volvé a probar antes de actualizar el ejecutable.
