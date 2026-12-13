# Verificá el resultado

`cli-craft generate --check` compila y ejecuta pruebas del contrato. `--install` también realiza esas comprobaciones. Confirman que el programa entiende sus comandos. Para verificar lo que realmente hace, agregá un inventario con casos de prueba.

- Con `--inventory archivo.json`, cada comando debe estar representado. Una capacidad pendiente tiene command igual a null.
- Con `--verify`, se ejecutan los casos declarados. Si la salida difiere de la esperada se frena la instalación.
- Con `--strict`, además se exige una prueba aprobada para cada entrada. Una función sin mapear o sin prueba queda pendiente.
- Leé `coverage.json`. El alcance está limitado al inventario que revisaste.

[Ejemplo de inventario](../examples/scoreboard-inventory.json) · [Plan de pruebas](../tests/TEST.md)

El auditor histórico sigue disponible para revisar cómo se comporta un ejecutable en una terminal. Ejecutalo solo sobre programas de confianza.

```bash
cli-craft audit run --bin "$(command -v cli-craft)" --runs 5 --json
```

El puntaje corresponde a las reglas internas del repositorio. No certifica que toda la aplicación esté cubierta, que el backend funcione ni que una IA consuma cierta cantidad de tokens.
