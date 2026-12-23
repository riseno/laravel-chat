use laravel::db::Transaction;

// What an application's own migration does, as the README shows.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for table in laravel_chat::TABLES {
        laravel_organization::rls::enable(tx, table).await?;
    }
    Ok(())
}
