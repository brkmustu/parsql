use criterion::{black_box, criterion_group, criterion_main, Criterion};
use parsql_postgres::prelude::*;

#[derive(Insertable, SqlParams)]
#[table("users")]
pub struct InsertUser {
    pub name: String,
    pub email: String,
    pub state: i32,
}

#[derive(FromRow, Debug)]
pub struct UserRow {
    pub id: i32,
    pub name: String,
    pub email: String,
    pub state: i32,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(UserRow)]
#[where_clause("id = :id")]
pub struct GetUser {
    pub id: i32,
}

fn init_connection() -> Client {
    let mut client = Client::connect(
        "host=localhost user=myuser password=mypassword dbname=sample_db",
        NoTls,
    )
    .expect("failed to connect to PostgreSQL");

    let _ = client.batch_execute(
        "CREATE TABLE IF NOT EXISTS users (
            id SERIAL PRIMARY KEY,
            name VARCHAR(100) NOT NULL,
            email VARCHAR(255) NOT NULL,
            state INTEGER NOT NULL
        );",
    );

    client
}

fn criterion_benchmark(c: &mut Criterion) {
    let mut db = init_connection();
    let user = InsertUser {
        name: "SampleName".to_string(),
        email: "SampleEmail".to_string(),
        state: 1,
    };
    let get_user = GetUser { id: 1 };

    c.bench_function("parsql_postgres/insert", |b| {
        b.iter(|| {
            let _ = db.insert(black_box(&user));
        })
    });

    c.bench_function("raw_postgres/insert", |b| {
        b.iter(|| {
            let u = black_box(&user);
            let _ = db.execute(
                "INSERT INTO \"users\" (\"name\", \"email\", \"state\") VALUES ($1, $2, $3)",
                &[&u.name, &u.email, &u.state],
            );
        })
    });

    c.bench_function("parsql_postgres/fetch", |b| {
        b.iter(|| {
            let _ = db.fetch(black_box(&get_user));
        })
    });
}

criterion_group!(benches, criterion_benchmark);
criterion_main!(benches);
