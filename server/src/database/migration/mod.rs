//! Database migrations.

pub use sea_orm_migration::*;

mod m20221227_000001_create_cache_table;
mod m20221227_000002_create_nar_table;
mod m20221227_000003_create_object_table;
mod m20221227_000004_add_object_last_accessed;
mod m20221227_000005_add_cache_retention_period;
mod m20230103_000001_add_object_created_by;
mod m20230112_000001_add_chunk_table;
mod m20230112_000002_add_chunkref_table;
mod m20230112_000003_add_nar_num_chunks;
mod m20230112_000004_migrate_nar_remote_files_to_chunks;
mod m20230112_000005_drop_old_nar_columns;
mod m20230112_000006_add_nar_completeness_hint;
mod m20260508_000001_add_chunk_state_holders_index;
mod m20260611_000001_add_nar_state_holders_index;
mod m20260624_000001_remove_chunk_recovery;
mod m20261231_000001_add_chunk_dedup_index;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20221227_000001_create_cache_table::Migration),
            Box::new(m20221227_000002_create_nar_table::Migration),
            Box::new(m20221227_000003_create_object_table::Migration),
            Box::new(m20221227_000004_add_object_last_accessed::Migration),
            Box::new(m20221227_000005_add_cache_retention_period::Migration),
            Box::new(m20230103_000001_add_object_created_by::Migration),
            Box::new(m20230112_000001_add_chunk_table::Migration),
            Box::new(m20230112_000002_add_chunkref_table::Migration),
            Box::new(m20230112_000003_add_nar_num_chunks::Migration),
            Box::new(m20230112_000004_migrate_nar_remote_files_to_chunks::Migration),
            Box::new(m20230112_000005_drop_old_nar_columns::Migration),
            Box::new(m20230112_000006_add_nar_completeness_hint::Migration),
            Box::new(m20260508_000001_add_chunk_state_holders_index::Migration),
            Box::new(m20260611_000001_add_nar_state_holders_index::Migration),
            Box::new(m20260624_000001_remove_chunk_recovery::Migration),
            Box::new(m20261231_000001_add_chunk_dedup_index::Migration),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use sea_orm::{ConnectOptions, ConnectionTrait, Database, Statement};

    /// SQLite must find chunks by hash without `ANALYZE` statistics.
    #[tokio::test]
    async fn sqlite_chunk_lookup_uses_dedup_index() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1);
        let db = Database::connect(options).await.unwrap();
        <Migrator as MigratorTrait>::up(&db, None).await.unwrap();

        let plan = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                r#"EXPLAIN QUERY PLAN SELECT "id" FROM "chunk"
                   WHERE "chunk_hash" = 'x' AND "state" = 'V' AND "compression" = 'zstd' LIMIT 1"#,
            ))
            .await
            .unwrap()
            .unwrap();
        let detail: String = plan.try_get("", "detail").unwrap();
        assert!(detail.contains("idx-chunk-dedup"), "{detail}");

        // Rerunning must work when the indexes were already changed by hand.
        <Migrator as MigratorTrait>::down(&db, Some(1))
            .await
            .unwrap();
        db.execute_unprepared(
            r#"CREATE INDEX "idx-chunk-dedup" ON "chunk" ("chunk_hash", "state", "compression");
               DROP INDEX "idx-chunk-chunk-hash";"#,
        )
        .await
        .unwrap();
        <Migrator as MigratorTrait>::up(&db, None).await.unwrap();
    }
}
