# Verificá el resultado

`cli-craft generate --check` compila y ejecuta pruebas del contrato. `--install` también realiza esas comprobaciones. Confirman que el programa entiende sus comandos. Para verificar lo que realmente hace, agregá un inventario con casos de prueba.

- Con `--inventory archivo.json`, cada comando debe estar representado. Una capacidad pendiente tiene command igual a null.
- Con `--verify`, se ejecutan los casos declarados. Si la salida difiere de la esperada se frena la instalación.
- Con `--strict`, además se exige una prueba aprobada para cada entrada. Una función sin mapear o sin prueba queda pendiente.
- Leé `coverage.json`. El alcance está limitado al inventario que revisaste.

[Ejemplo de inventario](../examples/scoreboard-inventory.json) · [Plan de pruebas](../tests/TEST.md)

## Auditoría

```bash
cli-craft audit run --bin "$(command -v petstore)" --runs 5 --json
```

El campo `certifies` dice qué se probó:

- `interface+behavior`: es un cliente HTTP generado. La auditoría levantó un servidor local y comprobó que la credencial llega, que no se filtra, que los datos vuelven intactos, que cada error usa su código y que ninguna escritura sale sin `--yes`.
- `interface`: solo se revisó cómo responde el programa. No demuestra que haga su trabajo.

El programa auditado recibe un entorno limpio, sin tus tokens. Igual corre con tus permisos: usalo solo con programas de confianza.
