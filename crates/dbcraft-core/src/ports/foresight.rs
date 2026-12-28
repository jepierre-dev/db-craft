/// Rows of other tables that go or change with the ones that a statement deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideEffect {
    /// From zero.
    pub statement: usize,
    /// The table that the statement names.
    pub table: String,
    /// Tables that lose rows.
    pub deletes_in: Vec<String>,
    /// Tables whose rows stay, but no longer point to the ones that are gone.
    pub detaches_in: Vec<String>,
}

/// What is known of a proposed change before running it, only by looking at the structure of the
/// database. Finding nothing does not mean that nothing else will change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Foresight {
    pub effects: Vec<SideEffect>,
    /// Why it will not be run, in Spanish, so that the user is not even asked.
    pub refusal: Option<String>,
    /// The rehearsal could not be finished, so `effects` may be short. The user and the agent are
    /// told, and the number of rows is never presented as complete.
    pub incomplete: bool,
}

impl SideEffect {
    /// Without a full stop and starting in lowercase, to go inside other texts.
    pub fn description(&self) -> String {
        let names = |tables: &[String]| {
            let quoted: Vec<_> = tables.iter().map(|t| format!("«{t}»")).collect();
            quoted.join(", ")
        };
        let mut parts = Vec::new();
        if !self.deletes_in.is_empty() {
            parts.push(format!(
                "se borran también las filas que dependen de ellas en {}",
                names(&self.deletes_in)
            ));
        }
        if !self.detaches_in.is_empty() {
            parts.push(format!(
                "las que las nombran en {} pierden esa referencia",
                names(&self.detaches_in)
            ));
        }
        format!(
            "al quitar filas de «{}», {}",
            self.table,
            parts.join(", y ")
        )
    }

    /// For an agent that deletes a whole table, mostly to make it again with other columns. Like
    /// every reason, without its last full stop.
    pub fn refusal_to_drop(&self) -> String {
        format!(
            "{}. Volver a crear la tabla no las devuelve. Para cambiar columnas usa ALTER TABLE \
             con ADD, RENAME o DROP COLUMN. Si hay que rehacerla entera, pide al usuario que use el \
             editor de tablas de DB Craft, que conserva las demás. Si esas filas sobran de verdad, \
             proponlo antes con un DELETE o un UPDATE aparte",
            self.description()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_names_every_table_that_changes() {
        let mut effect = SideEffect {
            statement: 0,
            table: "cliente".to_string(),
            deletes_in: vec!["pedido".to_string(), "línea".to_string()],
            detaches_in: Vec::new(),
        };
        assert_eq!(
            effect.description(),
            "al quitar filas de «cliente», se borran también las filas que dependen de ellas en \
             «pedido», «línea»"
        );
        effect.detaches_in = vec!["nota".to_string()];
        assert!(effect
            .description()
            .ends_with(", y las que las nombran en «nota» pierden esa referencia"));
        assert!(effect.refusal_to_drop().contains("ALTER TABLE"));
    }
}
