//! Which errors make a console open another session, without running anything again.
use super::schema_read::tests::{run, sessions, Engine};
use super::*;

#[test]
fn a_session_that_may_have_saved_is_not_used_again() {
    run(async {
        let sessions = sessions(&Engine::new());
        let config = ConnectionConfig::sqlite_file("prueba", "prueba.db");
        let session = sessions.registry().open_session(&config).await.unwrap();
        let epoch = sessions.activate(config, session).await;
        let tab = Uuid::new_v4();
        let current = || async { sessions.for_tab(epoch, tab).await.unwrap() };

        for (error, is_kept) in [
            (DbError::Query("sintaxis".into()), true),
            (DbError::Unconfirmed("se cortó".into()), false),
            (DbError::Connection("se cortó".into()), false),
        ] {
            let before = current().await;
            let told = error.to_string();
            let result = sessions.check_lost::<()>(epoch, tab, Err(error)).await;
            assert_eq!(result.unwrap_err().to_string(), told);
            assert_eq!(Arc::ptr_eq(&before, &current().await), is_kept, "{told}");
        }
    });
}
