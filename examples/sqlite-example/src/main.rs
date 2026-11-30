//! SQLite Example for Parsql v0.6.0
//!
//! Demonstrates:
//! - Static CRUD with `:param` placeholders and separated `#[result(User)]`
//! - `UPSERT` (`#[on_conflict(...)]`) and batch `insert_many`
//! - Runtime dynamic `#[derive(Filterable)]` with `Option<T>`, `SortSpec`, and `Pagination`
//! - Transactions via `CrudOps`

use anyhow::Result;
use parsql::sqlite::prelude::*;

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

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("(name LIKE :q OR email LIKE :q) AND active = :active")]
struct SearchUsers {
    q: String,
    active: bool,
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
#[order_by_allowed("id", "name", "email")]
#[default_order_by("id ASC")]
struct UserFilter {
    #[filter(op = "ilike")]
    name: Option<String>,
    #[filter(op = "eq")]
    active: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
}

#[derive(FromRow, Debug)]
#[allow(dead_code)]
struct UserPostCount {
    id: i64,
    name: String,
    email: String,
    post_count: i64,
}

#[derive(Queryable, SqlParams)]
#[table("users u")]
#[result(UserPostCount)]
#[select("u.id, u.name, u.email, COUNT(p.id) as post_count")]
#[join("LEFT JOIN posts p ON u.id = p.user_id")]
#[where_clause("u.active = :active")]
#[group_by("u.id, u.name, u.email")]
#[order_by("post_count DESC")]
struct GetUserWithPostCount {
    active: bool,
}

fn main() -> Result<()> {
    let mut conn = Connection::open_in_memory()?;
    create_tables(&conn)?;

    println!("=== Batch Insert & Upsert ===");
    demo_batch_and_upsert(&conn)?;

    println!("\n=== Static CRUD & Named Params ===");
    demo_crud(&conn)?;

    println!("\n=== Dynamic Filterable Query ===");
    demo_filterable(&conn)?;

    println!("\n=== Transactions ===");
    demo_transactions(&mut conn)?;

    println!("\n=== Complex Join Query ===");
    demo_complex_queries(&conn)?;

    Ok(())
}

fn create_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL UNIQUE,
            active BOOLEAN NOT NULL DEFAULT 1
        );
        CREATE TABLE posts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id),
            title TEXT NOT NULL,
            content TEXT
        );
        ",
    )?;
    Ok(())
}

fn demo_batch_and_upsert(conn: &Connection) -> Result<()> {
    let batch = vec![
        InsertUser {
            name: "Alice Johnson".into(),
            email: "alice@example.com".into(),
            active: true,
        },
        InsertUser {
            name: "Bob Smith".into(),
            email: "bob@example.com".into(),
            active: true,
        },
        InsertUser {
            name: "Charlie Brown".into(),
            email: "charlie@example.com".into(),
            active: false,
        },
    ];
    let inserted = conn.insert_many(&batch)?;
    println!("Batch inserted {inserted} users");

    let upsert = UpsertUser {
        name: "Alice Updated".into(),
        email: "alice@example.com".into(),
        active: true,
    };
    conn.insert(&upsert)?;
    println!("Upserted alice@example.com");
    Ok(())
}

fn demo_crud(conn: &Connection) -> Result<()> {
    let id: i64 = conn.insert_returning(&InsertUser {
        name: "Diana Prince".into(),
        email: "diana@example.com".into(),
        active: true,
    })?;

    let user = conn.fetch(&GetUserById { id })?;
    println!("Fetched user: {user:?}");

    conn.update(&UpdateUser {
        id,
        name: "Diana Prince (Updated)".into(),
        email: "wonderwoman@example.com".into(),
    })?;

    let matched = conn.fetch_all(&SearchUsers {
        q: "%Alice%".into(),
        active: true,
    })?;
    println!("SearchUsers matched {} row(s)", matched.len());

    conn.delete(&DeleteUser { id })?;
    assert!(conn.fetch_optional(&GetUserById { id })?.is_none());
    Ok(())
}

fn demo_filterable(conn: &Connection) -> Result<()> {
    let filter_query = UserFilter {
        name: Some("%a%".into()),
        active: Some(true),
        sort: Some(SortSpec::desc("name")),
        page: Some(Pagination::page(1, 10)),
    };
    let users = conn.filter(&filter_query)?;
    println!("Filterable returned {} user(s):", users.len());
    for u in users {
        println!("  - {} <{}>", u.name, u.email);
    }
    Ok(())
}

fn demo_transactions(conn: &mut Connection) -> Result<()> {
    let tx = transactional::begin(conn)?;
    let id: i64 = tx.insert_returning(&InsertUser {
        name: "Eve Wilson".into(),
        email: "eve@example.com".into(),
        active: true,
    })?;
    let user = tx.fetch(&GetUserById { id })?;
    println!("In tx fetched: {user:?}");
    tx.commit()?;
    Ok(())
}

fn demo_complex_queries(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "INSERT INTO posts (user_id, title, content) VALUES
         (1, 'First Post', 'Hello World'),
         (1, 'Second Post', 'Another post'),
         (2, 'Bob Post', 'Hi there');",
    )?;
    let stats = conn.fetch_all(&GetUserWithPostCount { active: true })?;
    for s in stats {
        println!("  - {}: {} posts", s.name, s.post_count);
    }
    Ok(())
}
