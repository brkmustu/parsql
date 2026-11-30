use criterion::{black_box, criterion_group, criterion_main, Criterion};
use parsql_sqlite::prelude::*;

#[derive(FromRow, Debug)]
#[allow(dead_code)]
struct BenchUser {
    id: i64,
    name: String,
    email: String,
    state: i64,
}

#[derive(FromRow, Debug)]
#[from_row(by_index)]
#[allow(dead_code)]
struct BenchUserByIndex {
    id: i64,
    name: String,
    email: String,
    state: i64,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
struct InsertUser {
    name: String,
    email: String,
    state: i64,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(BenchUser)]
#[where_clause("id = :id")]
struct GetUserById {
    id: i64,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(BenchUserByIndex)]
#[select("id, name, email, state")]
#[where_clause("id = :id")]
struct GetUserByIdIndex {
    id: i64,
}

#[derive(Filterable, Default)]
#[table("users")]
#[result(BenchUser)]
#[order_by_allowed("id", "state")]
struct UserFilter {
    state: Option<i64>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
}

fn init_connection() -> Connection {
    let conn = Connection::open_in_memory().expect("failed to open in-memory sqlite db");
    conn.execute_batch(
        "
        CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL,
            state INTEGER NOT NULL
        );
        ",
    )
    .expect("failed to create users table");

    for i in 1..=200 {
        conn.execute(
            "INSERT INTO users (name, email, state) VALUES (?1, ?2, ?3)",
            rusqlite::params![format!("User {i}"), format!("user{i}@example.com"), i % 3],
        )
        .unwrap();
    }
    conn
}

fn criterion_benchmark(c: &mut Criterion) {
    let db = init_connection();

    let insert_user = InsertUser {
        name: "SampleName".to_string(),
        email: "SampleEmail".to_string(),
        state: 1,
    };

    c.bench_function("parsql_sqlite/insert", |b| {
        b.iter(|| {
            let _ = db.insert(black_box(&insert_user)).unwrap();
        })
    });

    c.bench_function("raw_rusqlite/insert_prepare_cached", |b| {
        b.iter(|| {
            let mut stmt = db
                .prepare_cached("INSERT INTO \"users\" (\"name\", \"email\", \"state\") VALUES (?1, ?2, ?3)")
                .unwrap();
            let u = black_box(&insert_user);
            let _ = stmt.execute(rusqlite::params![&u.name, &u.email, &u.state]).unwrap();
        })
    });

    let batch: Vec<InsertUser> = (0..100)
        .map(|i| InsertUser {
            name: format!("Batch {i}"),
            email: format!("batch{i}@example.com"),
            state: 1,
        })
        .collect();

    c.bench_function("parsql_sqlite/insert_many_100", |b| {
        b.iter(|| {
            let _ = db.insert_many(black_box(&batch)).unwrap();
        })
    });

    let get_user = GetUserById { id: 1 };
    c.bench_function("parsql_sqlite/fetch", |b| {
        b.iter(|| {
            let u = db.fetch(black_box(&get_user)).unwrap();
            black_box(u);
        })
    });

    let get_user_by_index = GetUserByIdIndex { id: 1 };
    c.bench_function("parsql_sqlite/fetch_by_index", |b| {
        b.iter(|| {
            let u = db.fetch(black_box(&get_user_by_index)).unwrap();
            black_box(u);
        })
    });

    c.bench_function("raw_rusqlite/fetch_prepare_cached", |b| {
        b.iter(|| {
            let mut stmt = db
                .prepare_cached("SELECT * FROM \"users\" WHERE id = ?1")
                .unwrap();
            let u = stmt
                .query_row([black_box(1i64)], |row| {
                    Ok(BenchUser {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        email: row.get(2)?,
                        state: row.get(3)?,
                    })
                })
                .unwrap();
            black_box(u);
        })
    });

    let filter_query = UserFilter {
        state: Some(1),
        sort: Some(SortSpec::desc("id")),
        page: Some(Pagination::page(1, 20)),
    };

    c.bench_function("parsql_sqlite/filter_dynamic", |b| {
        b.iter(|| {
            let rows = db.filter(black_box(&filter_query)).unwrap();
            black_box(rows);
        })
    });
}

criterion_group!(
    name = benches;
    config = Criterion::default()
        .measurement_time(std::time::Duration::from_secs(5))
        .sample_size(100);
    targets = criterion_benchmark
);
criterion_main!(benches);
