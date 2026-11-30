//! Deadpool PostgreSQL Example for Parsql v0.6.0

use std::time::Duration;

use anyhow::Result;
use deadpool_postgres::{Manager, ManagerConfig, RecyclingMethod};
use parsql::deadpool_postgres::prelude::*;
use tokio_postgres::Config;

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

#[derive(Insertable, SqlParams)]
#[table("users")]
#[on_conflict("email", do_update = "name, active")]
struct UpsertUser {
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
    let cfg = if let Ok(url) = std::env::var("DATABASE_URL") {
        url.parse::<Config>()?
    } else {
        let mut cfg = Config::new();
        cfg.host("localhost")
            .user("myuser")
            .password("mypassword")
            .dbname("parsql_test")
            .connect_timeout(Duration::from_secs(5));
        cfg
    };

    let mgr = Manager::from_config(
        cfg,
        NoTls,
        ManagerConfig {
            recycling_method: RecyclingMethod::Fast,
        },
    );
    let pool = Pool::builder(mgr).max_size(16).build()?;

    let mut client = pool.get().await?;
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

    let id: i64 = pool
        .insert_returning(&InsertUser {
            name: "Alice Johnson".into(),
            email: "alice@example.com".into(),
            active: true,
        })
        .await?;

    pool.insert_many(&[UpsertUser {
        name: "Bob Smith".into(),
        email: "bob@example.com".into(),
        active: true,
    }])
    .await?;

    let user = pool.fetch(&GetUserById { id }).await?;
    println!("Fetched: {user:?}");

    pool.update(&UpdateUser {
        id,
        name: "Alice Updated".into(),
        email: "alice@example.com".into(),
    })
    .await?;

    let users = pool
        .filter(&UserFilter {
            active: Some(true),
            sort: Some(SortSpec::asc("name")),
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
