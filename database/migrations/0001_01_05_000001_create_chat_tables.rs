use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // `organization_id` is 0 outside an organization. A participant is any model: its morph name
    // and its key as text, so i64, UUID and string keys all fit.
    tx.schema()
        .create("chat_threads", |table| {
            table.uuid("id").primary();
            table.big_integer("organization_id").default(0);
            table.string("name").nullable();
            table.json("meta");
            // The number of the thread's latest change: every send, edit, delete and reaction
            // takes the next one, under a lock on this row.
            table.big_integer("seq").default(0);
            table.string("created_by_type").length(100).nullable();
            table.string("created_by_id").nullable();
            table.timestamp("active_at");
            table.timestamps();
            table.index(["organization_id", "active_at"]);
        })
        .await?;
    tx.schema()
        .create("chat_participants", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            table
                .foreign_uuid("thread_id")
                .references("chat_threads")
                .cascade_on_delete();
            table.string("participant_type").length(100);
            table.string("participant_id");
            table.big_integer("read_seq").default(0);
            table.timestamp("joined_at");
            table.timestamp("left_at").nullable();
            table.timestamps();
            // Named, as MySQL takes at most 64 characters...
            table
                .unique(["thread_id", "participant_type", "participant_id"])
                .name("chat_participants_member_unique");
            table
                .index(["participant_type", "participant_id"])
                .name("chat_participants_participant_index");
        })
        .await?;
    tx.schema()
        .create("chat_messages", |table| {
            table.uuid("id").primary();
            table.big_integer("organization_id").default(0);
            table
                .foreign_uuid("thread_id")
                .references("chat_threads")
                .cascade_on_delete();
            table.string("author_type").length(100);
            table.string("author_id");
            // Its place in the thread, taken when it was sent, and the number of its latest
            // change, which catching up reads.
            table.big_integer("seq");
            table.big_integer("changed_seq");
            table.uuid("reply_to_id").nullable();
            // NULL once deleted: the row stays as a tombstone.
            table.text("body").nullable();
            table.timestamp("edited_at").nullable();
            table.timestamp("deleted_at").nullable();
            table.timestamps();
            table.unique(["thread_id", "seq"]);
            table.index(["thread_id", "changed_seq"]);
        })
        .await?;
    tx.schema()
        .create("chat_reactions", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            table
                .foreign_uuid("message_id")
                .references("chat_messages")
                .cascade_on_delete();
            table.string("participant_type").length(100);
            table.string("participant_id");
            table.string("emoji").length(64);
            table.timestamp("created_at");
            table
                .unique(["message_id", "participant_type", "participant_id", "emoji"])
                .name("chat_reactions_unique");
        })
        .await?;
    tx.schema()
        .create("chat_attachments", |table| {
            table.uuid("id").primary();
            table.big_integer("organization_id").default(0);
            table
                .foreign_uuid("message_id")
                .references("chat_messages")
                .cascade_on_delete();
            table.string("name");
            table.string("content_type").length(100);
            table.big_integer("size");
            // `CHAT_DISK` when it was written, NULL for the default disk.
            table.string("disk").length(100).nullable();
            table.string("path");
            table.json("meta");
            // Its place among the message's files.
            table.integer("position");
            table.timestamp("created_at");
            table.index("message_id");
        })
        .await
}
