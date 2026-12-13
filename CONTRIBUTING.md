# Cómo colaborar en Cli-craft

¡Gracias por querer mejorar **Cli-craft**! Esta guía explica de forma simple cómo hacer cambios ordenados y verificados.

## Reglas de oro del proyecto

1. **Cero código inseguro en Rust:** `src/` mantiene `#![forbid(unsafe_code)]`.
2. **Cero `shell=True` y cero fugas de secretos:** todo cambio debe seguir pasando las 8 reglas críticas (`G1`–`G8`) y lograr `100/100 Gold` en la auto-auditoría.
3. **Cero dependencias externas en Go:** `viewer-go/` usa únicamente la librería estándar de Go (`go 1.23.6`).
4. **Aprobación humana de especificaciones:** si cambiás `spec/SPEC.md` o `spec/cases/*.toml`, solo una persona humana debe ejecutar `rust-anything spec approve`. Nunca automatices esa aprobación.
5. Si agregás un comando o cambiás una salida, actualizá los ejemplos en inglés en `README.md` y `site/`, y en español en `guides/`.

---

## Paso a paso para enviar un cambio

### 1. Prepará tu copia local

```bash
git clone https://github.com/fedeclavero/Cli-craft.git
cd Cli-craft
git checkout -b mi-mejora
```

### 2. Verificá el núcleo Rust (`cli-craft`)

Antes de subir un cambio, corré estas 4 comprobaciones. Todas deben salir limpias:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
python3 tests/standalone.py ./target/release/cli-craft
```

Después corré la auto-auditoría del estándar 2026:

```bash
./target/release/cli-craft audit run --bin ./target/release/cli-craft --runs 5 --json
```

Verificá que el resultado incluya `"band":"Gold"`, `"score":100` y `"gates_passed":8`.

Si tenés `rust-anything` instalado:

```bash
rust-anything spec check
```

### 3. Verificá el visor opcional en Go (`viewer-go/`)

Si tocaste archivos dentro de `viewer-go/`:

```bash
cd viewer-go
gofmt -l .
go vet ./...
go test -race ./...
cd ..
```

Si tenés `go-anything` instalado, validá también la compuerta de paridad:

```bash
cd viewer-go && go-anything gate && cd ..
```

### 4. Actualizá `SKILL.md` si cambiaste comandos

Si agregaste o modificaste comandos del registro interno, regenerá el resumen oficial desde la única fuente de verdad:

```bash
./target/release/cli-craft skill render --json
```

### 5. Abrí tu Pull Request

- Contá en 2 o 3 líneas **qué problema resuelve** tu cambio.
- Pegá la salida real de los tests que corriste.
- Mantené los commits pequeños y enfocados en una sola tarea.
