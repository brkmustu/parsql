//! Live ScramDB integration tests (requires running ScramDB container on port 5432 or 15434).
//!
//! Run with:
//! `SCRAMDB_URL="scramdb://scramdb@127.0.0.1:15434/scramdb?sslmode=disable" cargo test -p parsql-scramdb --all-features --test scramdb_integration_test -- --ignored --test-threads=1`

use parsql_scramdb::prelude::*;

fn scramdb_url() -> String {
    std::env::var("SCRAMDB_URL")
        .unwrap_or_else(|_| "scramdb://scramdb@127.0.0.1:15434/scramdb?sslmode=disable".to_string())
}

#[derive(FromRow, Debug, Clone, PartialEq, Eq)]
struct TestItem {
    id: i64,
    title: String,
    active: bool,
}

#[derive(Insertable, SqlParams)]
#[table("parsql_scram_items")]
#[returning("id")]
struct InsertItem {
    title: String,
    active: bool,
}

#[derive(Insertable, SqlParams)]
#[table("parsql_scram_items")]
#[on_conflict("title", do_update = "active")]
struct UpsertItem {
    title: String,
    active: bool,
}

#[derive(Queryable, SqlParams)]
#[table("parsql_scram_items")]
#[result(TestItem)]
#[where_clause("id = :id")]
struct GetItem {
    id: i64,
}

#[derive(Updateable, UpdateParams)]
#[table("parsql_scram_items")]
#[update("title, active")]
#[where_clause("id = :id")]
struct UpdateItem {
    id: i64,
    title: String,
    active: bool,
}

#[derive(Deletable, SqlParams)]
#[table("parsql_scram_items")]
#[where_clause("id = :id")]
struct DeleteItem {
    id: i64,
}

#[derive(Filterable, Default)]
#[table("parsql_scram_items")]
#[result(TestItem)]
#[order_by_allowed("id", "title")]
#[default_order_by("id ASC")]
struct ItemFilter {
    #[filter(op = "ilike")]
    title: Option<String>,
    active: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
}

#[derive(FromRow, Debug, Clone)]
#[allow(dead_code)]
struct VecDoc {
    id: i64,
    label: String,
}

#[tokio::test]
#[ignore]
async fn test_scramdb_crud_transactions_and_filter() {
    let mut client = connect_url(&scramdb_url())
        .await
        .expect("Failed to connect to ScramDB");

    client
        .batch_execute(
            "DROP TABLE IF EXISTS parsql_scram_items;
             CREATE TABLE parsql_scram_items (
                 id BIGSERIAL PRIMARY KEY,
                 title TEXT NOT NULL UNIQUE,
                 active BOOLEAN NOT NULL DEFAULT true
             );",
        )
        .await
        .expect("Failed to create table");

    let id: i64 = client
        .insert_returning(&InsertItem {
            title: "Alpha".to_string(),
            active: true,
        })
        .await
        .expect("insert_returning failed");

    let fetched = client
        .fetch(&GetItem { id })
        .await
        .expect("fetch failed");
    assert_eq!(fetched.title, "Alpha");
    assert!(fetched.active);

    client
        .insert_many(&[
            UpsertItem {
                title: "Alpha".to_string(),
                active: false,
            },
            UpsertItem {
                title: "Beta Vector".to_string(),
                active: true,
            },
        ])
        .await
        .expect("insert_many with ON CONFLICT failed");

    let updated = client
        .fetch(&GetItem { id })
        .await
        .expect("fetch after upsert failed");
    assert!(!updated.active);

    client
        .update(&UpdateItem {
            id,
            title: "Alpha Updated".to_string(),
            active: true,
        })
        .await
        .expect("update failed");

    let filtered = client
        .filter(&ItemFilter {
            title: Some("%Alpha%".to_string()),
            active: Some(true),
            sort: Some(SortSpec::desc("id")),
            page: Some(Pagination::page(1, 5)),
        })
        .await
        .expect("filter failed");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].title, "Alpha Updated");

    // Transaction rollback leaves row intact
    {
        let tx = client.transaction().await.expect("begin tx failed");
        transactional::tx_delete(&tx, &DeleteItem { id })
            .await
            .expect("tx_delete failed");
        tx.rollback().await.expect("rollback failed");
    }
    assert!(client
        .fetch_optional(&GetItem { id })
        .await
        .expect("fetch_optional failed")
        .is_some());

    // Transaction commit deletes row
    {
        let tx = client.transaction().await.expect("begin tx failed");
        transactional::tx_delete(&tx, &DeleteItem { id })
            .await
            .expect("tx_delete failed");
        tx.commit().await.expect("commit failed");
    }
    assert!(client
        .fetch_optional(&GetItem { id })
        .await
        .expect("fetch_optional after commit failed")
        .is_none());
}

#[tokio::test]
#[ignore]
async fn test_scramdb_branching_lifecycle() {
    let url = scramdb_url();
    let root_client = connect_url(&url)
        .await
        .expect("Failed to connect to root ScramDB");

    root_client
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS parsql_branch_seed (
                 id BIGINT PRIMARY KEY,
                 note TEXT NOT NULL
             );
             DELETE FROM parsql_branch_seed;
             INSERT INTO parsql_branch_seed (id, note) VALUES (1, 'base');",
        )
        .await
        .expect("Failed to seed base table");

    drop_branch_if_exists(&root_client, "parsql_branch_test")
        .await
        .expect("pre-clean branch failed");

    create_branch(&root_client, "parsql_branch_test", "scramdb")
        .await
        .expect("create_branch failed");

    let mut branch_cfg = ScramDbConfig::from_url(url).branch("parsql_branch_test");
    branch_cfg = branch_cfg.ssl_mode(ScramDbSslMode::Disable);
    // Preserve host/port if custom SCRAMDB_URL specifies non-default port
    if let Ok(env_url) = std::env::var("SCRAMDB_URL") {
        let normalized = normalize_scramdb_url(&env_url);
        if let Some((prefix, _db_and_query)) = normalized.rsplit_once('/') {
            let suffix = normalized
                .split_once('?')
                .map_or("", |(_, q)| q);
            let branch_url = if suffix.is_empty() {
                format!("{prefix}/parsql_branch_test")
            } else {
                format!("{prefix}/parsql_branch_test?{suffix}")
            };
            branch_cfg = ScramDbConfig::from_url(branch_url);
        }
    }

    let branch_client = connect(&branch_cfg)
        .await
        .expect("Failed to connect to cloned branch");

    branch_client
        .execute(
            "INSERT INTO parsql_branch_seed (id, note) VALUES (2, 'branch_only')",
            &[],
        )
        .await
        .expect("insert in branch failed");

    let branch_count: i64 = branch_client
        .query_one("SELECT COUNT(*) FROM parsql_branch_seed", &[])
        .await
        .expect("count in branch failed")
        .get(0);
    assert_eq!(branch_count, 2);

    let root_count: i64 = root_client
        .query_one("SELECT COUNT(*) FROM parsql_branch_seed", &[])
        .await
        .expect("count in root failed")
        .get(0);
    assert_eq!(root_count, 1, "Branch write must remain isolated from root");

    drop(branch_client);
    drop_branch(&root_client, "parsql_branch_test")
        .await
        .expect("drop_branch failed");
}

#[tokio::test]
#[ignore]
async fn test_scramdb_anode_vector_search() {
    let client = connect_url(&scramdb_url())
        .await
        .expect("Failed to connect to ScramDB");

    client
        .batch_execute(
            "DROP TABLE IF EXISTS parsql_vec_docs;
             CREATE TABLE parsql_vec_docs (
                 id BIGINT PRIMARY KEY,
                 label TEXT NOT NULL,
                 embedding VECTOR(3) NOT NULL
             );",
        )
        .await
        .expect("Failed to create vector table");

    create_anode_index(
        &client,
        "parsql_vec_docs",
        "embedding",
        Some("idx_parsql_vec_docs_l2"),
        DistanceMetric::L2,
    )
    .await
    .expect("create_anode_index failed");

    client
        .batch_execute(
            "INSERT INTO parsql_vec_docs (id, label, embedding) VALUES
             (1, 'origin', '[0.0,0.0,0.0]'),
             (2, 'near', '[0.1,0.1,0.1]'),
             (3, 'far', '[10.0,10.0,10.0]');",
        )
        .await
        .expect("Failed to insert vectors");

    let query = VectorSearchQuery::new("parsql_vec_docs", "embedding")
        .select_columns(&["id", "label"])
        .metric(DistanceMetric::L2)
        .limit(2);

    let results: Vec<VecDoc> = vector_search(&client, &query, &[0.05, 0.05, 0.05])
        .await
        .expect("vector_search failed");

    assert_eq!(results.len(), 2);
    assert!(
        results.iter().any(|r| r.label == "origin" || r.label == "near"),
        "Nearest neighbors should contain close vectors: {results:?}"
    );
}

#[cfg(feature = "pool")]
#[tokio::test]
#[ignore]
async fn test_scramdb_pool_crud() {
    let cfg = ScramDbConfig::from_url(scramdb_url());
    let pool = create_pool(&cfg).expect("create_pool failed");
    let client = pool.get().await.expect("pool.get() failed");
    let one: i32 = client
        .query_one("SELECT 1", &[])
        .await
        .expect("SELECT 1 via pool failed")
        .get(0);
    assert_eq!(one, 1);
}
