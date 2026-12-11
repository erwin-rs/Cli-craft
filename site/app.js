(() => {
  'use strict';

  const prefersReducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
  let motionPaused = prefersReducedMotion.matches;

  /* ========================================================================
     1. VERIFIED REAL CLI OUTPUTS (Captured from ./target/release/cli-craft)
     ======================================================================== */
  const COMMANDS = {
    'audit-rules': {
      supportsFormat: true,
      exitCode: 0,
      exitLabel: 'EXIT 0 · OK',
      explain: 'En vez de volcar las 33 reglas enteras, Cli-craft entrega solo 3 filas y 3 columnas filtradas. Con TOON ahorrás 27% de bytes frente a JSON.',
      formats: {
        toon: {
          cmd: './target/release/cli-craft audit list-rules --limit 3 --fields id,code,title --format toon',
          out: `items[3]{id,code,title}:\n  G1,ZERO_BLOCK_HEADLESS,Zero-Block Headless Execution\n  G2,STDOUT_JSON_PURITY,Structured stdout Purity\n  G3,EXIT_CODE_TRUTHFULNESS,Exit Code Truthfulness\ntotal: 33\nhas_more: true\nnext_cursor: offset:3`,
          saving: 'Ahorro TOON vs JSON: -27% bytes'
        },
        json: {
          cmd: './target/release/cli-craft audit list-rules --limit 3 --fields id,code,title --format json',
          out: `{\n  "items": [\n    { "id": "G1", "code": "ZERO_BLOCK_HEADLESS", "title": "Zero-Block Headless Execution" },\n    { "id": "G2", "code": "STDOUT_JSON_PURITY", "title": "Structured stdout Purity" },\n    { "id": "G3", "code": "EXIT_CODE_TRUTHFULNESS", "title": "Exit Code Truthfulness" }\n  ],\n  "total": 33,\n  "has_more": true,\n  "next_cursor": "offset:3"\n}`,
          saving: 'JSON compacto real: 294 bytes (sin llaves repetidas con TOON baja a 215 bytes)'
        },
        ndjson: {
          cmd: './target/release/cli-craft audit list-rules --limit 3 --fields id,code,title --format ndjson',
          out: `{"id":"G1","code":"ZERO_BLOCK_HEADLESS","title":"Zero-Block Headless Execution"}\n{"id":"G2","code":"STDOUT_JSON_PURITY","title":"Structured stdout Purity"}\n{"id":"G3","code":"EXIT_CODE_TRUTHFULNESS","title":"Exit Code Truthfulness"}`,
          saving: 'NDJSON: 1 registro por línea para streaming de listas largas'
        }
      }
    },
    'audit-run': {
      supportsFormat: false,
      exitCode: 0,
      exitLabel: 'EXIT 0 · GOLD 100/100',
      cmd: './target/release/cli-craft audit run --bin ./target/release/cli-craft --runs 5 --json',
      out: `{\n  "target": "./target/release/cli-craft",\n  "band": "Gold",\n  "score": 100,\n  "max_score": 100,\n  "gates_passed": 8,\n  "gates_total": 8,\n  "cold_start_ms": { "runs": 5, "min_ms": 3.3, "median_ms": 4.23, "max_ms": 4.84, "timed_out": false },\n  "home_pollution": { "clean": true, "entries": [] },\n  "checks": { "ansi_leaks": 0, "json_parse_failures": 0, "canary_leaks": 0, "sandbox_escapes": [] }\n}`,
      saving: 'Verificado en sandbox aislado · 8/8 Hard Gates PASS',
      explain: 'Cli-craft se audita a sí mismo en una carpeta aislada: mide 5 arranques (mínimo 3,3 ms), cero colores ANSI filtrados y cero archivos fuera de lugar.'
    },
    'version': {
      supportsFormat: false,
      exitCode: 0,
      exitLabel: 'EXIT 0 · OK',
      cmd: './target/release/cli-craft --version --json',
      out: `{\n  "name": "cli-craft",\n  "version": "0.1.0",\n  "schema_version": "1.0",\n  "standard": "agent-first-cli/2026",\n  "milestones": [\n    "m1-core-introspect-audit",\n    "m2-mcp-daemon",\n    "m3-openapi-app-manifests",\n    "m4-preview-matrix"\n  ]\n}`,
      saving: 'Contrato determinista en 3,3 ms',
      explain: 'Con --json en cualquier posición, tu agente sabe exactamente qué versión y qué módulos están disponibles sin adivinar.'
    },
    'schema': {
      supportsFormat: false,
      exitCode: 0,
      exitLabel: 'EXIT 0 · SCHEMA 2020-12',
      cmd: './target/release/cli-craft schema mcp.call --json',
      out: `{\n  "$schema": "https://json-schema.org/draft/2020-12/schema",\n  "command": "mcp.call",\n  "summary": "Invoke a remote or local MCP tool through the persistent 0700 Unix socket session daemon.",\n  "annotations": { "read_only": false, "destructive": false, "idempotent": false, "requires_network": true },\n  "input_schema": { "type": "object", "required": ["server", "tool"], "properties": { "server": { "type": "string" }, "tool": { "type": "string" }, "params": { "type": "object" } } },\n  "exit_codes": { "0": "ok", "1": "operational", "2": "usage", "3": "validation", "5": "transient", "6": "not_found" }\n}`,
      saving: 'Generado desde el binario compilado (Zero Schema Drift)',
      explain: 'La IA solo consulta el esquema del comando que va a usar en ese segundo, en vez de cargar 500 páginas al principio.'
    },
    'validate-path': {
      supportsFormat: false,
      exitCode: 3,
      exitLabel: 'EXIT 3 · VALIDATION BLOCK',
      cmd: './target/release/cli-craft validate-path ../../etc/passwd --json',
      out: `{\n  "ok": false,\n  "error": {\n    "type": "urn:cli-craft:error:validation",\n    "code": "PATH_TRAVERSAL",\n    "category": "validation",\n    "message": "Path traversal segment '..' is forbidden",\n    "retryable": false,\n    "details": { "input": "../../etc/passwd" },\n    "recovery_hint": "Provide a relative path inside the workspace root without '..' segments.",\n    "next_actions": ["cli-craft schema validate-path --json"]\n  }\n}`,
      saving: 'Gate G7 activo · Error RFC 9457 con recovery_hint',
      explain: 'Si una IA alucina una ruta con ".." para salir de la carpeta del proyecto, Cli-craft la frena con código 3 y le explica cómo corregirla.'
    },
    'openapi': {
      supportsFormat: false,
      exitCode: 0,
      exitLabel: 'EXIT 0 · DRY-RUN PLAN',
      cmd: './target/release/cli-craft openapi call --spec petstore.json --operation listPets --params \'{"limit":5}\' --dry-run --json',
      out: `{\n  "dry_run": true,\n  "operation": "listPets",\n  "method": "GET",\n  "url": "https://api.example.com/pets",\n  "headers": {},\n  "query": { "limit": "5" },\n  "body": null,\n  "destructive": false,\n  "planned_actions": [\n    { "op": "http.request", "method": "GET", "url": "https://api.example.com/pets" }\n  ]\n}`,
      saving: 'Ensayo seguro sin tráfico de red',
      explain: 'Antes de mandar un pedido HTTP a una API real, --dry-run muestra la URL exacta y los parámetros validados para aprobar sin riesgo.'
    },
    'matrix': {
      supportsFormat: false,
      exitCode: 3,
      exitLabel: 'EXIT 3 · GAP DETECTED',
      cmd: './target/release/cli-craft matrix preflight --registry matrix.json --matrix media --json',
      out: `{\n  "matrix": "media",\n  "covered": 1,\n  "total": 2,\n  "gaps": 1,\n  "capabilities": [\n    { "id": "audit", "covered": true, "available_providers": ["cli-craft"], "missing_providers": [] },\n    { "id": "render", "covered": false, "missing_providers": [{ "name": "blender", "missing_binaries": ["blender-missing-demo"], "install_hint": "apt install blender" }] }\n  ],\n  "next_actions": ["apt install blender"]\n}`,
      saving: 'Chequeo previo offline con pista exacta de instalación',
      explain: 'matrix preflight revisa si tenés todo instalado antes de arrancar un flujo largo; si falta un programa, devuelve código 3 y cómo instalarlo.'
    },
    'app-shell': {
      supportsFormat: false,
      exitCode: 3,
      exitLabel: 'EXIT 3 · SHELL FORBIDDEN',
      cmd: './target/release/cli-craft app validate --manifest manifest-shell.json --json',
      out: `{\n  "ok": false,\n  "error": {\n    "type": "urn:cli-craft:error:validation",\n    "code": "SHELL_EXECUTION_FORBIDDEN",\n    "category": "validation",\n    "message": "App manifest 'unsafe-app' sets shell=true, which is forbidden by Gate G7",\n    "retryable": false,\n    "recovery_hint": "Remove 'shell: true' and use direct argv[] templates with explicit parameter allowlists.",\n    "next_actions": ["cli-craft schema app.validate --json"]\n  }\n}`,
      saving: 'Gate G7 bloquea inyección de shell por diseño',
      explain: 'Cualquier manifiesto local que intente activar shell=true queda bloqueado antes de ejecutarse. Solo se permite argv[] directo.'
    }
  };

  /* ========================================================================
     2. 8 HARD GATES TACTICAL DATA
     ======================================================================== */
  const GATES = {
    G1: {
      code: 'G1 · ZERO_BLOCK_HEADLESS',
      title: 'Nunca se queda congelado esperando teclado',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Cuando no hay un humano delante de la pantalla, el programa jamás abre un menú interactivo ni espera que aprietes una tecla.',
      risk: 'El agente de IA se queda congelado esperando una respuesta humana hasta que la sesión muere por timeout.',
      proof: 'Cli-craft completó invocación vacía headless en 9,69 ms (exit 0). CLI-Anything abre REPL interactivo por defecto y llegó a colgarse.'
    },
    G2: {
      code: 'G2 · STDOUT_JSON_PURITY',
      title: 'Salida JSON 100% limpia, sin colores ni basura',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Cuando pedís datos en JSON, la salida estándar entrega solo JSON puro y válido; cualquier aviso va separado por stderr.',
      risk: 'Si se cuela un dibujo, emoji o código de color ANSI, el lector JSON falla y la IA no puede leer la respuesta.',
      proof: 'Cli-craft registró 0 fugas ANSI y 0 errores de parseo JSON. En CLI-Anything se filtraron secuencias ANSI incluso con NO_COLOR=1.'
    },
    G3: {
      code: 'G3 · EXIT_CODE_TRUTHFULNESS',
      title: 'Códigos de salida honestos y predecibles',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Cada número de salida dice la verdad: 0 es éxito, 2 es error de uso, 3 es validación bloqueada, 4 es permisos, 5 es temporal, 6 es no encontrado.',
      risk: 'Si un programa falla pero devuelve 0 ("todo bien"), la IA sigue trabajando sobre un archivo que nunca se creó.',
      proof: 'Cli-craft verificó --help=0, flag desconocido=2, recurso inexistente=6. CLI-Anything devolvió exit 0 en fallos reales y colapsó errores a exit 1.'
    },
    G4: {
      code: 'G4 · SECRET_HYGIENE',
      title: 'Cero filtración de contraseñas o tokens',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Las claves se leen por nombre de variable de entorno, nunca se guardan en texto plano ni se imprimen en pantalla o errores.',
      risk: 'Tus claves de API terminan pegadas en el chat de la IA, en logs de CI o en la lista de procesos del sistema.',
      proof: 'El auditor inyecta un secreto canario y confirmó 0 fugas en stdout y stderr. En CLI-Anything se hallaron tokens expuestos en argv.'
    },
    G5: {
      code: 'G5 · EXECUTION_INTEGRITY',
      title: 'Cero respuestas simuladas ni fallbacks falsos',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Si falta el programa real o un archivo no existe, falla con honestidad en vez de inventar un resultado falso para "quedar bien".',
      risk: 'La IA te avisa que tu imagen o documento está listo, pero en realidad generó un archivo vacío o falso.',
      proof: 'Cli-craft falla con exit 6 ante objetivos inexistentes y verifica encabezados binarios (magic bytes) en artefactos.'
    },
    G6: {
      code: 'G6 · FAIL_LOUD_UNKNOWN_FLAGS',
      title: 'Rechazo ruidoso de opciones inventadas',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: PASS',
      simple: 'Si la IA se inventa un flag que no existe (como --hacer-todo), Cli-craft frena al instante con código 2 y sugiere --help y schema.',
      risk: 'Ignorar flags desconocidos en silencio hace que la IA crea que activó un filtro o modo seguro que nunca corrió.',
      proof: 'Cli-craft devuelve código 2 con JSON RFC 9457 (UNKNOWN_FLAG) y next_actions exactos.'
    },
    G7: {
      code: 'G7 · BASIC_INPUT_SECURITY',
      title: 'Escudo contra rutas tramposas y shell=True',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Bloquea escapes con "..", caracteres de control, rutas fuera del workspace y prohíbe shell=True en manifiestos de apps locales.',
      risk: 'Una alucinación del modelo o un prompt malicioso puede leer archivos privados (/etc/passwd, ~/.ssh) o ejecutar comandos arbitrarios.',
      proof: 'Cli-craft rechazó ../../etc/passwd con exit 3 (PATH_TRAVERSAL) y bloqueó shell=true con SHELL_EXECUTION_FORBIDDEN.'
    },
    G8: {
      code: 'G8 · REPRODUCIBLE_HEADLESS_RUN',
      title: 'Instalable y reproducible sin pantallas ni wizards',
      craft: 'Cli-craft: PASS',
      other: 'CLI-Anything: FAIL',
      simple: 'Un solo binario compilado que corre igual en tu notebook, en un servidor remoto o en GitHub Actions sin asistentes visuales.',
      risk: 'Dependencias rotas, instalaciones que cuelgan o configuraciones atadas a una sesión gráfica frenan toda automatización.',
      proof: 'Binario Rust único de 3,9 MB, 78/78 tests, 32/32 spec cases aprobados y CI automatizado en Linux.'
    }
  };

  /* ========================================================================
     3. LIVE TERMINAL INTERACTIVITY
     ======================================================================== */
  const cmdButtons = document.querySelectorAll('.cmd-btn');
  const fmtSwitcher = document.getElementById('format-switcher');
  const fmtButtons = document.querySelectorAll('.fmt-btn');
  const termCmdEl = document.getElementById('term-command');
  const termOutEl = document.getElementById('term-output');
  const termExitEl = document.getElementById('term-exit');
  const termBytesEl = document.getElementById('term-bytes');
  const termTokensEl = document.getElementById('term-tokens');
  const termSavingEl = document.getElementById('term-saving');
  const termExplainEl = document.getElementById('term-explain');
  const termCopyBtn = document.getElementById('term-copy-btn');

  let activeCmdKey = 'audit-rules';
  let activeFmt = 'toon';
  let typingTimer = null;

  function renderTerminal(animate) {
    const entry = COMMANDS[activeCmdKey];
    if (!entry) return;

    const payload = entry.supportsFormat ? entry.formats[activeFmt] : entry;
    fmtSwitcher.classList.toggle('is-hidden', !entry.supportsFormat);

    termCmdEl.textContent = payload.cmd;
    termExitEl.textContent = entry.exitLabel;
    termExitEl.classList.toggle('is-err', entry.exitCode !== 0);

    const text = payload.out;
    const byteLen = new TextEncoder().encode(text).length;
    termBytesEl.textContent = String(byteLen);
    termTokensEl.textContent = String(Math.max(1, Math.round(byteLen / 4)));
    termSavingEl.textContent = payload.saving;
    termExplainEl.innerHTML = '<strong>Qué pasó:</strong> ' + entry.explain;

    if (typingTimer) {
      window.clearInterval(typingTimer);
      typingTimer = null;
    }

    if (!animate || motionPaused) {
      termOutEl.textContent = text;
      return;
    }

    let idx = 0;
    const step = Math.max(14, Math.ceil(text.length / 22));
    termOutEl.textContent = '';
    typingTimer = window.setInterval(() => {
      idx = Math.min(text.length, idx + step);
      termOutEl.textContent = text.slice(0, idx);
      if (idx >= text.length) {
        window.clearInterval(typingTimer);
        typingTimer = null;
      }
    }, 16);
  }

  cmdButtons.forEach((btn) => {
    btn.addEventListener('click', () => {
      activeCmdKey = btn.dataset.cmd;
      cmdButtons.forEach((b) => {
        const on = b === btn;
        b.classList.toggle('is-active', on);
        b.setAttribute('aria-selected', String(on));
      });
      renderTerminal(true);
    });
  });

  fmtButtons.forEach((btn) => {
    btn.addEventListener('click', () => {
      activeFmt = btn.dataset.fmt;
      fmtButtons.forEach((b) => {
        const on = b === btn;
        b.classList.toggle('is-active', on);
        b.setAttribute('aria-pressed', String(on));
      });
      renderTerminal(true);
    });
  });

  /* ========================================================================
     4. INTERACTIVE TOKEN-BURN & LATENCY SIMULATOR
     ======================================================================== */
  const sliderTools = document.getElementById('slider-tools');
  const sliderTurns = document.getElementById('slider-turns');
  const outTools = document.getElementById('out-tools');
  const outTurns = document.getElementById('out-turns');
  const simMultiplier = document.getElementById('sim-multiplier');
  const simSummary = document.getElementById('sim-summary');
  const barMcpVal = document.getElementById('bar-mcp-val');
  const barMcpFill = document.getElementById('bar-mcp-fill');
  const barMcpMeta = document.getElementById('bar-mcp-meta');
  const barAnyVal = document.getElementById('bar-anything-val');
  const barAnyFill = document.getElementById('bar-anything-fill');
  const barCraftVal = document.getElementById('bar-craft-val');
  const barCraftFill = document.getElementById('bar-craft-fill');

  const nf = new Intl.NumberFormat('es-AR');

  function updateSimulator() {
    const tools = Number(sliderTools.value);
    const turns = Number(sliderTurns.value);

    outTools.textContent = tools + ' herramientas';
    outTurns.textContent = turns + (turns === 1 ? ' turno' : ' turnos');

    // Empirical calibrated model:
    // - Traditional Eager MCP: ~690 tokens/tool schema carried across every turn + ~450 tok payload/turn
    const mcpTokens = tools * 690 * turns + turns * 450;
    // - HKUDS/CLI-Anything: static 21.5K catalog dump + unfiltered ~2,400 tok/turn + ~450 ms avg cold-start
    const anythingTokens = Math.round(14500 + tools * 320 + turns * 2400);
    const anythingSec = (turns * 0.45).toFixed(1).replace('.', ',');
    // - Cli-craft: 1,450 tok Level-0 SKILL once + ~220 tok selective schema/TOON per turn + 4.23 ms median
    const craftTokens = Math.round(1450 + turns * 260 + Math.min(tools, 25) * 35);
    const craftSec = (turns * 0.00423).toFixed(2).replace('.', ',');

    const ratio = (mcpTokens / craftTokens).toFixed(1).replace('.', ',');
    const saved = Math.max(0, mcpTokens - craftTokens);

    simMultiplier.textContent = ratio + '× menos tokens';
    simSummary.innerHTML =
      'Liberás <strong>' + nf.format(saved) + ' tokens</strong> de contexto frente a MCP crudo y bajás el tiempo muerto de arranque a <strong>' + craftSec + ' s</strong> en toda la sesión.';

    barMcpVal.textContent = nf.format(mcpTokens) + ' tokens';
    barMcpMeta.textContent = '~690 tokens × ' + tools + ' tools × ' + turns + ' turnos';
    barMcpFill.style.transform = 'scaleX(1)';

    const anyScale = Math.max(0.06, Math.min(1, anythingTokens / mcpTokens));
    barAnyVal.textContent = nf.format(anythingTokens) + ' tokens · ' + anythingSec + ' s arranque';
    barAnyFill.style.transform = 'scaleX(' + anyScale.toFixed(3) + ')';

    const craftScale = Math.max(0.03, Math.min(1, craftTokens / mcpTokens));
    barCraftVal.textContent = nf.format(craftTokens) + ' tokens · ' + craftSec + ' s arranque';
    barCraftFill.style.transform = 'scaleX(' + craftScale.toFixed(3) + ')';
  }

  sliderTools.addEventListener('input', updateSimulator);
  sliderTurns.addEventListener('input', updateSimulator);

  /* ========================================================================
     5. 8 HARD GATES TACTICAL INSPECTOR
     ======================================================================== */
  const gateCards = document.querySelectorAll('.gate-card');
  const giCode = document.getElementById('gi-code');
  const giTitle = document.getElementById('gi-title');
  const giCraft = document.getElementById('gi-craft');
  const giOther = document.getElementById('gi-other');
  const giSimple = document.getElementById('gi-simple');
  const giRisk = document.getElementById('gi-risk');
  const giProof = document.getElementById('gi-proof');

  function selectGate(id) {
    const g = GATES[id];
    if (!g) return;
    giCode.textContent = g.code;
    giTitle.textContent = g.title;
    giCraft.textContent = g.craft;
    giOther.textContent = g.other;
    giSimple.textContent = g.simple;
    giRisk.textContent = g.risk;
    giProof.textContent = g.proof;
  }

  gateCards.forEach((card) => {
    card.addEventListener('click', () => {
      gateCards.forEach((c) => {
        const on = c === card;
        c.classList.toggle('is-active', on);
        c.setAttribute('aria-selected', String(on));
      });
      selectGate(card.dataset.gate);
    });
  });

  /* ========================================================================
     6. CLIPBOARD COPY + ACCESSIBLE TOAST
     ======================================================================== */
  const toastEl = document.getElementById('toast');
  let toastTimer = null;

  function showToast(msg) {
    toastEl.textContent = msg;
    toastEl.classList.add('is-shown');
    if (toastTimer) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toastEl.classList.remove('is-shown');
    }, 2400);
  }

  async function copyText(str) {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(str);
      } else {
        const ta = document.createElement('textarea');
        ta.value = str;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        ta.remove();
      }
      showToast('Comando copiado al portapapeles');
    } catch {
      showToast('No se pudo copiar automáticamente');
    }
  }

  termCopyBtn.addEventListener('click', () => copyText(termCmdEl.textContent || ''));
  document.querySelectorAll('.btn-copy-step').forEach((btn) => {
    btn.addEventListener('click', () => copyText(btn.dataset.copy || ''));
  });

  /* ========================================================================
     7. GOTHAM NOCTURNE RAIN CANVAS + SPOTLIGHT (GPU-safe, auto-pausing)
     ======================================================================== */
  const canvas = document.getElementById('nocturne-canvas');
  const heroSection = document.querySelector('.hero');
  const spotlight = document.getElementById('spotlight-cone');
  const motionToggle = document.getElementById('motion-toggle');
  const motionLabel = motionToggle.querySelector('.motion-toggle-label');

  let heroVisible = true;
  let rafId = null;
  const ctx = canvas ? canvas.getContext('2d') : null;
  let drops = [];
  let cw = 0;
  let ch = 0;

  function resizeCanvas() {
    if (!canvas || !heroSection || !ctx) return;
    const rect = heroSection.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    cw = Math.max(1, Math.floor(rect.width));
    ch = Math.max(1, Math.floor(rect.height));
    canvas.width = Math.floor(cw * dpr);
    canvas.height = Math.floor(ch * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const count = Math.min(95, Math.max(36, Math.floor(cw / 16)));
    drops = Array.from({ length: count }, (_, i) => ({
      x: Math.random() * cw,
      y: Math.random() * ch,
      len: 16 + Math.random() * 28,
      speed: 3.4 + Math.random() * 4.4,
      alpha: 0.06 + Math.random() * 0.14,
      tint: i % 9 === 0 ? 'crimson' : i % 11 === 0 ? 'cyan' : 'silver'
    }));

    drawStaticFrame();
  }

  function drawStaticFrame() {
    if (!ctx) return;
    ctx.clearRect(0, 0, cw, ch);
    for (let i = 0; i < drops.length; i++) {
      const d = drops[i];
      ctx.beginPath();
      ctx.moveTo(d.x, d.y);
      ctx.lineTo(d.x - d.len * 0.22, d.y + d.len);
      if (d.tint === 'crimson') {
        ctx.strokeStyle = 'rgba(255, 30, 60, ' + (d.alpha * 1.45).toFixed(3) + ')';
      } else if (d.tint === 'cyan') {
        ctx.strokeStyle = 'rgba(0, 229, 255, ' + (d.alpha * 1.25).toFixed(3) + ')';
      } else {
        ctx.strokeStyle = 'rgba(220, 232, 250, ' + d.alpha.toFixed(3) + ')';
      }
      ctx.lineWidth = 1;
      ctx.stroke();
    }
  }

  function stepRain() {
    if (motionPaused || !heroVisible || document.hidden || !ctx) {
      rafId = null;
      return;
    }
    for (let i = 0; i < drops.length; i++) {
      const d = drops[i];
      d.y += d.speed;
      d.x -= d.speed * 0.22;
      if (d.y > ch + d.len || d.x < -30) {
        d.y = -d.len - Math.random() * 80;
        d.x = Math.random() * (cw + 120);
      }
    }
    drawStaticFrame();
    rafId = window.requestAnimationFrame(stepRain);
  }

  function syncMotionState() {
    document.body.classList.toggle('motion-paused', motionPaused);
    motionToggle.setAttribute('aria-label', motionPaused ? 'Reanudar animación de fondo' : 'Pausar animación de fondo');
    if (motionLabel) {
      motionLabel.textContent = motionPaused ? 'Reanudar lluvia' : 'Pausar lluvia';
    }
    if (motionPaused && rafId) {
      window.cancelAnimationFrame(rafId);
      rafId = null;
    } else if (!motionPaused && heroVisible && !document.hidden && !rafId) {
      rafId = window.requestAnimationFrame(stepRain);
    }
  }

  motionToggle.addEventListener('click', () => {
    motionPaused = !motionPaused;
    syncMotionState();
  });

  prefersReducedMotion.addEventListener('change', (ev) => {
    motionPaused = ev.matches;
    syncMotionState();
  });

  if (heroSection && 'IntersectionObserver' in window) {
    const heroObs = new IntersectionObserver((entries) => {
      heroVisible = entries[0] ? entries[0].isIntersecting : false;
      if (heroVisible && !motionPaused && !document.hidden && !rafId) {
        rafId = window.requestAnimationFrame(stepRain);
      } else if (!heroVisible && rafId) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
    }, { threshold: 0.05 });
    heroObs.observe(heroSection);
  }

  document.addEventListener('visibilitychange', () => {
    if (document.hidden && rafId) {
      window.cancelAnimationFrame(rafId);
      rafId = null;
    } else if (!document.hidden && !motionPaused && heroVisible && !rafId) {
      rafId = window.requestAnimationFrame(stepRain);
    }
  });

  if (heroSection && spotlight) {
    heroSection.addEventListener('pointermove', (e) => {
      if (motionPaused) return;
      const rect = heroSection.getBoundingClientRect();
      const xPct = (((e.clientX - rect.left) / rect.width) * 100).toFixed(1) + '%';
      const yPct = (((e.clientY - rect.top) / rect.height) * 100).toFixed(1) + '%';
      spotlight.style.setProperty('--mx', xPct);
      spotlight.style.setProperty('--my', yPct);
    }, { passive: true });
  }

  /* ========================================================================
     8. SCROLL PROGRESS FALLBACK + STAGGERED REVEALS + COUNTERS
     ======================================================================== */
  const progressBar = document.getElementById('scroll-progress');
  if (progressBar && (!window.CSS || !CSS.supports('animation-timeline', 'scroll()'))) {
    const updateProgress = () => {
      const scrollable = document.documentElement.scrollHeight - window.innerHeight;
      const ratio = scrollable > 0 ? Math.min(1, Math.max(0, window.scrollY / scrollable)) : 0;
      progressBar.style.transform = 'scaleX(' + ratio.toFixed(4) + ')';
    };
    window.addEventListener('scroll', updateProgress, { passive: true });
    updateProgress();
  }

  if (!motionPaused && 'IntersectionObserver' in window) {
    const revealTargets = document.querySelectorAll('.band .section-head, .analogy-card, .power-card, .arch-panel, .step-card');
    const revObs = new IntersectionObserver((entries, obs) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          entry.target.classList.add('is-visible');
          obs.unobserve(entry.target);
        }
      });
    }, { threshold: 0.02, rootMargin: '0px 0px 40px 0px' });

    revealTargets.forEach((el) => {
      const rect = el.getBoundingClientRect();
      if (rect.top < window.innerHeight + 40) {
        el.classList.add('is-visible');
      } else {
        el.classList.add('reveal-ready');
        revObs.observe(el);
      }
    });

    // Animated hero numeric counters (runs once on load)
    document.querySelectorAll('.stat-value[data-count]').forEach((el) => {
      const target = Number(el.dataset.count);
      const decimals = Number(el.dataset.decimals || 0);
      const suffix = el.dataset.suffix || '';
      if (target === 0) return;
      const start = performance.now();
      const dur = 850;
      const tick = (now) => {
        const p = Math.min(1, (now - start) / dur);
        const eased = 1 - Math.pow(1 - p, 3);
        el.textContent = (target * eased).toFixed(decimals) + suffix;
        if (p < 1) window.requestAnimationFrame(tick);
      };
      window.requestAnimationFrame(tick);
    });
  }

  /* ========================================================================
     9. INIT
     ======================================================================== */
  renderTerminal(false);
  updateSimulator();
  resizeCanvas();
  syncMotionState();
  window.addEventListener('resize', resizeCanvas, { passive: true });
})();
