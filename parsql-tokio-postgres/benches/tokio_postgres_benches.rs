use criterion::{black_box, criterion_group, criterion_main, Criterion};
use parsql_tokio_postgres::prelude::*;

#[derive(Insertable, SqlParams)]
#[table("users")]
pub struct InsertUser {
    pub name: String,
    pub email: String,
    pub state: i32,
}

async fn init_connection() -> Client {
    let connection_str = "host=localhost user=myuser password=mypassword dbname=sample_db";
    let (client, connection) = tokio_postgres::connect(connection_str, NoTls)
        .await
        .expect("failed to connect to PostgreSQL");

    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("connection error: {e}");
        }
    });

    let _ = client
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS users (
                id SERIAL PRIMARY KEY,
                name VARCHAR(100) NOT NULL,
                email VARCHAR(255) NOT NULL,
                state INTEGER NOT NULL
            );",
        )
        .await;

    client
}

fn criterion_benchmark(c: &mut Criterion) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let db = rt.block_on(init_connection());
    let insert_user = InsertUser {
        name: "Ali".to_string(),
        email: "ali@veli".to_string(),
        state: 1,
    };

    c.bench_function("parsql_tokio_postgres/insert", |b| {
        b.to_async(&rt).iter(|| async {
            let _ = insert(&db, black_box(&insert_user)).await;
        })
    });

    c.bench_function("raw_tokio_postgres/insert", |b| {
        b.to_async(&rt).iter(|| async {
            let u = black_box(&insert_user);
            let _ = db
                .execute(
                    "INSERT INTO \"users\" (\"name\", \"email\", \"state\") VALUES ($1, $2, $3)",
                    &[&u.name, &u.email, &u.state],
                )
                .await;
        })
    });
}

criterion_group!(benches, criterion_benchmark);
criterion_main!(benches);
