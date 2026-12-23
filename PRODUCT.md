# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Personas que saben SQL y necesitan consultar, revisar o corregir datos en PostgreSQL y SQLite. No se limita a un perfil: sirve igual a quien desarrolla, analiza datos o administra bases.

Está abierto a cualquiera, pero se diseña para quien ya sabe SQL. Quien empieza puede usarlo; enseñar SQL no es su trabajo.

## Product Purpose

DB Craft es un cliente de bases de datos de escritorio, nativo y de código abierto. Existe como alternativa liviana a los clientes hechos con JVM o Electron.

Cumple su propósito cuando alguien que viene de DataGrip abre DB Craft, trabaja sin reaprender nada y nota que es más ligero.

## Positioning

La ligereza es la diferencia principal: aplicación 100% Rust, sin JVM ni Electron, que solo repinta cuando algo cambia y nunca carga en memoria más filas de las pedidas. Si una función la pone en riesgo, gana la ligereza.

## Operating Context

- Aplicación de escritorio para Windows, Linux y macOS. Se usa con teclado y ratón, en ventana, a menudo junto a un editor de código.
- Una misma persona suele tener conexiones a entornos distintos (local, desarrollo, staging, producción) y salta entre ellos. Un error en producción cuesta caro.
- Flujo habitual: elegir conexión, escribir SQL o abrir una tabla, leer resultados, exportarlos o editar filas revisando antes el SQL generado.
- Se compara directamente con DataGrip, que es la referencia de manejo.

## Capabilities and Constraints

**Qué hace hoy**
- Motores: PostgreSQL y SQLite. La arquitectura permite añadir otros; no hay ninguno más comprometido.
- Consolas SQL con sesión y transacción propias, cancelación real en el servidor, `EXPLAIN`, historial y búsqueda global.
- Edición de filas con vista previa del SQL, aplicada todo o nada. Confirmación antes de sentencias que pueden destruir datos.
- Exportación a CSV, JSON e `INSERT`.
- Conexiones PostgreSQL a otros equipos cifradas y verificadas por defecto.

**Restricciones técnicas**
- La interfaz es `egui`/`eframe`, no HTML ni CSS. El valor `web` de arriba es el único del esquema que no impone una guía móvil: las herramientas de navegador, el modo `live` y las recetas CSS no aplican.
- Nunca hay trabajo bloqueante en el hilo de la interfaz ni lecturas sin límite de filas.
- Las contraseñas solo se guardan en el llavero del sistema.
- Los decimales se muestran exactos, sin convertirlos a coma flotante.
- La interfaz no contiene lógica específica de un motor.
- Las reglas completas están en `AGENTS.md`.

**Terminología de la interfaz**: conexión, consola, explorador, resultados, estructura, historial, mensajes, cifrado.

**Sin decidir**
- Cuándo se traducirá la interfaz y a qué idiomas. Hoy está solo en español. La documentación mezcla inglés (README, CONTRIBUTING, CHANGELOG) y español (`AGENTS.md`, `docs/ARCHITECTURE.md`).
- Qué motores vendrán después.
- Qué funciones de DataGrip se descartan expresamente por ligereza.

## Brand Commitments

- Nombre: DB Craft. Logotipo en `assets/branding/logo.svg` y `logo.png`; icono de la app en `crates/dbcraft-ui/assets/branding/icon_64.png`.
- **La familiaridad con DataGrip es un compromiso**: organización en paneles, atajos y colores. Quien venga de allí debe sentirse en casa, y los cambios no se apartan de ese modelo.
- Los iconos de la interfaz están dibujados en el código, tomando como modelo los de JetBrains.
- El logotipo es propio: un cilindro de base de datos hecho con dos piezas unidas en cola de milano. Une el oficio («craft») con el `JOIN` de SQL. Su trazado está en `logo.svg` y, con las mismas coordenadas, en `crates/dbcraft-ui/src/theme/brand.rs`.
- El compromiso con DataGrip es sobre el manejo de la app, no sobre su marca: no se imitan los logotipos de JetBrains.
- Textos de la interfaz en español. Los errores dicen qué pasó y cómo resolverlo.

## Evidence on Hand

- Código, pruebas y `CHANGELOG.md` respaldan las funciones descritas arriba.
- `docs/PERFORMANCE.md` recoge las mediciones de tamaño, arranque, memoria y CPU en reposo, hechas en Windows con `scripts/measure.ps1`.
- **No hay comparaciones** con DataGrip, DBeaver ni TablePlus, ni mediciones en Linux o macOS: no publicar cifras hasta tenerlas.
- No hay testimonios, usuarios citables, cifras de descargas ni prensa. No inventarlos.
- No hay capturas de pantalla en el repositorio.

## Product Principles

1. **Ligero antes que completo.** Una función nueva se justifica por lo que aporta frente a lo que pesa.
2. **Como en DataGrip, salvo buena razón.** Ante la duda, la respuesta es la que ya espera quien viene de allí.
3. **Para quien sabe SQL.** Se muestra el SQL real en lugar de esconderlo, sin explicar lo básico.
4. **Difícil romper datos por error.** Siempre se ve en qué base se está trabajando, y lo destructivo se confirma.
5. **Nunca bloquear.** La interfaz responde mientras la base de datos trabaja, y toda consulta se puede cancelar.

## Accessibility & Inclusion

- Implementado: contraste de texto de al menos 4.5:1 en los temas oscuro y claro, comprobado con una prueba automática, y uso con teclado de la búsqueda, las consolas y la tabla de resultados.
- Sin decidir: si se persigue un estándar formal, como WCAG AA, y el soporte de lectores de pantalla, que no se ha probado.
