use sea_orm_migration::prelude::*;

use crate::database::entity::nar::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m20261206_000001_restore_nar_nar_hash_index"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // On SQLite, m20230112_000005_drop_old_nar_columns rebuilds the
        // `nar` table and the index created in m20221227_000002 is lost
        // with the old table. Other backends still have it.
        manager
            .create_index(
                Index::create()
                    .name("idx-nar-nar-hash")
                    .table(Entity)
                    .col(Column::NarHash)
                    .if_not_exists()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // The index predates this migration on non-SQLite backends,
        // so leave it alone.
        Ok(())
    }
}
