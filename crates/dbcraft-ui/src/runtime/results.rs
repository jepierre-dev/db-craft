use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use dbcraft_core::{
    summarize, write_export, DbError, ExportFormat, InsertTarget, PendingRows, ResultSet, RowPage,
    Selection, TxState,
};
use uuid::Uuid;

use crate::runtime::sessions::Sessions;
use crate::runtime::worker::Emitter;
use crate::runtime::{AppEvent, CopyFormat, Epoch};
use crate::state::{Level, SummaryKey};

/// More than this freezes the program that receives the paste.
const MAX_CLIPBOARD: usize = 64 * 1024 * 1024;

/// Reads the next page of a result.
pub(super) async fn fetch_more(
    sessions: &Sessions,
    epoch: Epoch,
    tab_id: Uuid,
    read_id: u64,
    max_rows: usize,
) -> (Result<RowPage, DbError>, TxState) {
    let session = match sessions.for_tab(epoch, tab_id).await {
        Ok(session) => session,
        Err(err) => return (Err(err), TxState::Idle),
    };
    let (result, tx_state) = {
        let mut session = session.lock().await;
        let result = session.fetch_more(read_id, max_rows).await;
        (result, session.tx_state())
    };
    if matches!(result, Err(DbError::Connection(_))) {
        sessions.discard_tab(epoch, tab_id).await;
    }
    (result, tx_state)
}

pub(super) async fn load_rows(rows: PendingRows, out: &Emitter) {
    match tokio::task::spawn_blocking(move || rows.load()).await {
        Ok(Ok(())) => out.repaint(),
        Ok(Err(err)) => out.notice(
            Level::Error,
            format!(
                "Algunas filas no se pueden mostrar porque falló la lectura del archivo \
                 temporal. Vuelve a ejecutar la consulta para recuperarlas. ({err})"
            ),
        ),
        Err(err) => tracing::error!("falló la lectura del archivo temporal: {err}"),
    }
}

pub(super) async fn copy(selection: Selection, format: CopyFormat, out: &Emitter) {
    let rows = selection.range.rows.len();
    let text = run_blocking(move || match format {
        CopyFormat::Tsv { headers } => selection.to_tsv(headers, MAX_CLIPBOARD),
        CopyFormat::Json => selection.to_json(MAX_CLIPBOARD),
    });
    match text.await {
        Ok(text) => out.emit(AppEvent::TextReady { text, rows }),
        Err(err) => out.notice(Level::Error, format!("No se pudo copiar. {err}")),
    }
}

pub(super) async fn summary(tab_id: Uuid, key: SummaryKey, selection: Selection, out: &Emitter) {
    let result = run_blocking(move || summarize(&selection)).await;
    out.emit(AppEvent::SummaryReady {
        tab_id,
        key,
        result: result.map_err(|e| e.to_string()),
    });
}

pub(super) async fn export(
    result: ResultSet,
    format: ExportFormat,
    target: InsertTarget,
    path: PathBuf,
    out: &Emitter,
) {
    let display = path.display().to_string();
    let rows = result.rows.len();
    let partial = result.truncated;
    let written = tokio::task::spawn_blocking(move || {
        let mut file = BufWriter::new(File::create(&path)?);
        write_export(&result, format, &target, &mut file)?;
        file.flush()
    });
    match written.await {
        Ok(Ok(())) if partial => out.notice(
            Level::Warning,
            format!(
                "Exportado a {display}. Solo contiene las {rows} filas leídas: la consulta \
                 devuelve más."
            ),
        ),
        Ok(Ok(())) => out.notice(Level::Success, format!("Exportado a {display}")),
        Ok(Err(e)) => out.notice(
            Level::Error,
            format!("No se pudo escribir «{display}», que puede estar incompleto: {e}"),
        ),
        Err(e) => out.notice(Level::Error, format!("Error interno al exportar: {e}")),
    }
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, DbError> + Send + 'static,
) -> Result<T, DbError> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(DbError::Internal(e.to_string())))
}
