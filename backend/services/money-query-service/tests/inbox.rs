#[test]
fn the_inbox_table_is_the_one_the_outlast_inbox_crate_creates() {
    assert_eq!(
        include_str!("../migrations/0002_durably_inbox.sql"),
        outlast::inbox::MIGRATIONS[0].replace("outlast", "durably")
    );
    assert_eq!(
        include_str!("../migrations/0004_durably_inbox_index.sql"),
        outlast::inbox::MIGRATIONS[1].replace("outlast", "durably")
    );
    assert_eq!(outlast::inbox::MIGRATIONS.len(), 2);
}
