//! Synchronous PostgreSQL Example for Parsql v0.6.0

use anyhow::Result;
use parsql::postgres::prelude::*;

#[derive(FromRow, Debug, Clone)]
#[allow(dead_code)]
struct User {
    id: i32,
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
    id: i32,
}

#[derive(Updateable, UpdateParams)]
#[table("users")]
#[update("name, email")]
#[where_clause("id = :id")]
struct UpdateUser {
    id: i32,
    name: String,
    email: String,
}

#[derive(Deletable, SqlParams)]
#[table("users")]
#[where_clause("id = :id")]
struct DeleteUser {
    id: i32,
}

#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[order_by_allowed("id", "name", "email")]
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

fn main() -> Result<()> {
    let conn_str = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "host=localhost user=myuser password=mypassword dbname=parsql_test".to_string()
    });
    let mut client = Client::connect(&conn_str, NoTls)?;

    client.batch_execute(
        "DROP TABLE IF EXISTS users CASCADE;
         CREATE TABLE users (
             id SERIAL PRIMARY KEY,
             name VARCHAR(255) NOT NULL,
             email VARCHAR(255) NOT NULL UNIQUE,
             active BOOLEAN NOT NULL DEFAULT true
         );",
    )?;

    let id: i32 = client.insert_returning(&InsertUser {
        name: "Alice Johnson".into(),
        email: "alice@example.com".into(),
        active: true,
    })?;

    client.insert_many(&[
        UpsertUser {
            name: "Alice Updated".into(),
            email: "alice@example.com".into(),
            active: true,
        },
        UpsertUser {
            name: "Bob Smith".into(),
            email: "bob@example.com".into(),
            active: true,
        },
    ])?;

    let user = client.fetch(&GetUserById { id })?;
    println!("Fetched: {user:?}");

    client.update(&UpdateUser {
        id,
        name: "Alice Renamed".into(),
        email: "alice@example.com".into(),
    })?;

    let filtered = client.filter(&UserFilter {
        name: Some("%alice%".into()),
        active: Some(true),
        sort: Some(SortSpec::asc("name")),
        page: Some(Pagination::page(1, 10)),
    })?;
    println!("Filtered count: {}", filtered.len());

    let mut tx = transactional::begin(&mut client)?;
    tx.delete(&DeleteUser { id })?;
    tx.commit()?;

    Ok(())
}
