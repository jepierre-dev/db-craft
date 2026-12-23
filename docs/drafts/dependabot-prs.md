# Borrador: qué hacer con los PR de Dependabot

> Revisado el 2026-12-23. No se ha mezclado ni cerrado ninguno. Todos pasan la CI salvo el #6 y el #10. `main` exige además una revisión.

**Primero, mezclar la nueva configuración de Dependabot.** Con ella propondrá un solo PR para las Actions y otro para egui, y los sueltos sobrarán.

| PR | Cambio | Recomendación | Motivo |
|---|---|---|---|
| #1 | download-artifact 4.3.0 → 8.0.2 | Sustituir por el PR agrupado | Debe ir junto al #7. Desde la v8, un archivo dañado detiene la publicación, que es lo deseable |
| #2 | checkout 4.4.0 → 7.0.1 | Sustituir por el PR agrupado | Sin riesgo aparente: el cambio que rompe afecta a `pull_request_target` y `workflow_run`, que no usamos. La CI ya lo prueba |
| #3 | directories 5 → 6 | Mezclar tras una prueba | Quita 9 paquetes de `Cargo.lock`. Antes, comprobar que la app sigue encontrando los datos guardados, porque esta biblioteca decide la carpeta |
| #5 | action-gh-release 2.6.2 → 3.1.0 | Sustituir por el PR agrupado | Solo cambia a Node 24, según sus notas. Es la única Action con permiso de escritura |
| #6 | eframe 0.31 → 0.38 | Cerrar y migrar a mano | No compila solo: necesita egui y egui_extras a la vez, y además cambió la interfaz de `eframe::App` |
| #7 | upload-artifact 4.6.2 → 7.0.2 | Sustituir por el PR agrupado | Debe ir junto al #1 |
| #8 | rusqlite 0.41 → 0.44 | Mezclar | Sigue siendo útil: `main` tiene la 0.41.1, y las siguientes corrigen errores de memoria (use-after-free) y traen SQLite 3.55.0. Marca chrono como obsoleto, sin romper nada |
| #9 | rfd 0.15 → 0.18 | Mezclar tras probarlo en Linux | Quita 14 paquetes, pero la 0.17 reescribió los diálogos de Linux y sus autores piden probarlos. Exportar un resultado basta |
| #10 | egui_extras 0.31 → 0.38 | Cerrar junto con el #6 | No compila solo, por la misma razón |

## A tener en cuenta

- **La CI en verde no prueba los #1, #5 y #7**: solo cambian `release.yml`, que se ejecuta al ensayar o publicar una versión. Con el ensayo de [release-0.2.0.md](./release-0.2.0.md) se prueban #1 y #7 sin publicar nada. El #5 solo se ejecuta al publicar de verdad.
- Las Actions están fijadas por hash. En los cuatro PR, el hash propuesto coincide con el de la etiqueta oficial.
- La migración de egui es la más valiosa: elimina `quick-xml` 0.30, que tiene dos vulnerabilidades conocidas (RUSTSEC-2026-0194 y 0195). Hoy solo se usa al compilar y probar en Linux. El usuario aprobó las excepciones de `deny.toml`; al terminar la migración hay que borrar esas dos.
- Las alertas de vulnerabilidades de Dependabot ya están activadas. Al revisarlo no había ninguna abierta, pero se acababan de activar: conviene volver a mirar. Las actualizaciones automáticas de seguridad siguen desactivadas, así que una alerta no abrirá un PR por sí sola.
- El PR #12 (tamaño del ejecutable) no es de Dependabot y no entra en esta lista.
