use sea_orm_migration::prelude::*;

use crate::database::entity::chunk::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m20261231_000001_add_chunk_dedup_index"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Lets SQLite find chunks by hash without ANALYZE statistics.
        manager
            .create_index(
                Index::create()
                    .name("idx-chunk-dedup")
                    .table(Entity)
                    .col(Column::ChunkHash)
                    .col(Column::State)
                    .col(Column::Compression)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        // Now a prefix of the index above.
        manager
            .drop_index(
                Index::drop()
                    .name("idx-chunk-chunk-hash")
                    .table(Entity)
                    .if_exists()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name("idx-chunk-chunk-hash")
                    .table(Entity)
                    .col(Column::ChunkHash)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .name("idx-chunk-dedup")
                    .table(Entity)
                    .to_owned(),
            )
            .await
    }
}
