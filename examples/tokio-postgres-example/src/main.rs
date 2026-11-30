//! Asynchronous Tokio PostgreSQL Example for Parsql v0.6.0

use anyhow::Result;
use parsql::tokio_postgres::prelude::*;

#[derive(FromRow, Debug, Clone)]
#[allow(dead_code)]
struct User {
    id: i64,
    name: String,
    email: String,
    active: bool,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id")]
struct InsertUser {
    name: String,
    email: String,
    active: bool,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("id = :id")]
struct GetUserById {
    id: i64,
}

#[derive(Updateable, UpdateParams)]
#[table("users")]
#[update("name, email")]
#[where_clause("id = :id")]
struct UpdateUser {
    id: i64,
    name: String,
    email: String,
}

#[derive(Deletable, SqlParams)]
#[table("users")]
#[where_clause("id = :id")]
struct DeleteUser {
    id: i64,
}

#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[order_by_allowed("id", "name")]
#[default_order_by("id ASC")]
struct UserFilter {
    #[filter(op = "ilike")]
    name: Option<String>,
    active: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let conn_str = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "host=localhost user=myuser password=mypassword dbname=parsql_test".to_string()
    });
    let (mut client, connection) = tokio_postgres::connect(&conn_str, NoTls).await?;

    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("Connection error: {e}");
        }
    });

    client
        .batch_execute(
            "DROP TABLE IF EXISTS users CASCADE;
             CREATE TABLE users (
                 id BIGSERIAL PRIMARY KEY,
                 name VARCHAR(255) NOT NULL,
                 email VARCHAR(255) NOT NULL UNIQUE,
                 active BOOLEAN NOT NULL DEFAULT true
             );",
        )
        .await?;

    let id: i64 = client
        .insert_returning(&InsertUser {
            name: "Alice Johnson".into(),
            email: "alice@example.com".into(),
            active: true,
        })
        .await?;

    let user = client.fetch(&GetUserById { id }).await?;
    println!("Fetched: {user:?}");

    client
        .update(&UpdateUser {
            id,
            name: "Alice Updated".into(),
            email: "alice@example.com".into(),
        })
        .await?;

    let users = client
        .filter(&UserFilter {
            active: Some(true),
            sort: Some(SortSpec::desc("id")),
            page: Some(Pagination::page(1, 10)),
            ..Default::default()
        })
        .await?;
    println!("Filtered users: {}", users.len());

    let tx = transactional::begin(&mut client).await?;
    tx.delete(&DeleteUser { id }).await?;
    tx.commit().await?;

    Ok(())
}
