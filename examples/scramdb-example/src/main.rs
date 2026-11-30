//! ScramDB Example for Parsql v0.6.0
//!
//! Demonstrates CRUD macros, dynamic filtering, transactions, instant zero-copy
//! database branching, and ANODE vector similarity search on ScramDB.

use anyhow::Result;
use parsql::scramdb::prelude::*;

#[derive(FromRow, Debug, Clone)]
#[allow(dead_code)]
struct Document {
    id: i64,
    title: String,
    category: String,
}

#[derive(Insertable, SqlParams)]
#[table("documents")]
#[returning("id")]
struct InsertDocument {
    title: String,
    category: String,
}

#[derive(Queryable, SqlParams)]
#[table("documents")]
#[result(Document)]
#[where_clause("id = :id")]
struct GetDocument {
    id: i64,
}

#[derive(Filterable, Default)]
#[table("documents")]
#[result(Document)]
#[order_by_allowed("id", "title")]
#[default_order_by("id ASC")]
struct DocumentFilter {
    #[filter(op = "ilike")]
    title: Option<String>,
    category: Option<String>,
    #[sort]
    sort: Option<SortSpec>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let url = std::env::var("SCRAMDB_URL")
        .unwrap_or_else(|_| "scramdb://scramdb@localhost:5432/scramdb".to_string());
    let cfg = ScramDbConfig::from_url(url);

    let mut client = connect(&cfg).await?;

    client
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS documents (
                id BIGSERIAL PRIMARY KEY,
                title TEXT NOT NULL,
                category TEXT NOT NULL,
                embedding VECTOR(3) NOT NULL DEFAULT '[0.0,0.0,0.0]'
            );",
        )
        .await?;

    create_anode_index(
        &client,
        "documents",
        "embedding",
        Some("idx_documents_embedding"),
        DistanceMetric::Cosine,
    )
    .await?;

    let tx = client.transaction().await?;
    let id: i64 = transactional::tx_insert_returning(
        &tx,
        &InsertDocument {
            title: "ScramDB UTAP Overview".into(),
            category: "docs".into(),
        },
    )
    .await?;
    tx.commit().await?;

    let doc = client.fetch(&GetDocument { id }).await?;
    println!("Fetched document: {doc:?}");

    let filtered = client
        .filter(&DocumentFilter {
            title: Some("%ScramDB%".into()),
            ..Default::default()
        })
        .await?;
    println!("Filtered docs: {}", filtered.len());

    let search = VectorSearchQuery::new("documents", "embedding")
        .select_columns(&["id", "title", "category"])
        .metric(DistanceMetric::Cosine)
        .limit(5);
    let nearest: Vec<Document> = vector_search(&client, &search, &[0.1, 0.8, 0.2]).await?;
    println!("Nearest vector matches: {nearest:?}");

    // Instant copy-on-write database branching
    create_branch(&client, "docs_preview", "scramdb").await?;
    drop_branch_if_exists(&client, "docs_preview").await?;

    Ok(())
}
