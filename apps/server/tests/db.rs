use sqlx::PgPool;
use yapp_server::db::{MIGRATOR, pending_migrations};

#[sqlx::test(migrations = false)]
async fn a_database_behind_the_code_lists_what_it_is_missing(pool: PgPool) {
    let all: Vec<i64> = MIGRATOR.iter().map(|m| m.version).collect();
    assert_eq!(
        pending_migrations(&pool).await.unwrap(),
        all,
        "a new database"
    );
    MIGRATOR.run(&pool).await.unwrap();
    assert!(pending_migrations(&pool).await.unwrap().is_empty());
}
