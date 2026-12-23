use laravel::db::Transaction;

// Support agents, with UUID keys, and customers, keyed by their email: participants whose keys
// aren't integers.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("agents", |table| {
            table.uuid("id").primary();
            table.string("name");
            table.boolean("moderator").default(false);
            table.timestamps();
        })
        .await?;
    tx.schema()
        .create("customers", |table| {
            table.string("email").primary();
            table.string("name");
            table.timestamps();
        })
        .await
}
