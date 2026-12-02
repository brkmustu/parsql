use parsql_core::traits::{DynamicQuery, SqlCommand, SqlQuery};
use parsql_sqlite::prelude::*;

#[derive(FromRow, Debug, Clone, PartialEq, Eq)]
struct User {
    id: i64,
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
struct InsertUser {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id")]
struct InsertUserReturning {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[on_conflict("email", do_update = "name, active, score")]
struct UpsertUser {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[on_conflict("email", do_nothing)]
struct InsertIgnoreUser {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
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
#[order_by("id ASC")]
struct SearchUsers {
    q: String,
    active: bool,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("id = :id::bigint")]
struct CastQuery {
    id: i64,
}

#[derive(Updateable, UpdateParams)]
#[table("users")]
#[update("name, score")]
#[where_clause("id = :id")]
struct UpdateUser {
    id: i64,
    name: String,
    score: i64,
}

#[derive(Deletable, SqlParams)]
#[table("users")]
#[where_clause("id = :id")]
struct DeleteUserById {
    id: i64,
}

#[derive(Deletable, SqlParams)]
#[table("users")]
#[allow_full_table]
struct DeleteAllUsers;

#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[order_by_allowed("id", "name", "score")]
#[default_order_by("id ASC")]
struct UserFilter {
    #[filter(op = "ilike")]
    name: Option<String>,
    #[filter(op = "eq")]
    active: Option<bool>,
    #[filter(op = "gte", column = "score")]
    min_score: Option<i64>,
    #[filter(op = "in", column = "name")]
    names_in: Option<Vec<String>>,
    #[filter(op = "is_null", column = "deleted_at")]
    only_not_deleted: Option<bool>,
    #[filter(op = "is_not_null", column = "deleted_at")]
    only_deleted: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
    #[skip]
    _ignored_note: String,
}

fn setup_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL UNIQUE,
            active BOOLEAN NOT NULL DEFAULT 1,
            score INTEGER NOT NULL DEFAULT 0,
            deleted_at TEXT NULL
        );
        ",
    )
    .unwrap();
    conn
}

#[test]
fn test_multi_dialect_sql_generation() {
    assert_eq!(
        <GetUserById as SqlQuery<Postgres>>::SQL,
        "SELECT * FROM \"users\" WHERE id = $1"
    );
    assert_eq!(
        <GetUserById as SqlQuery<Sqlite>>::SQL,
        "SELECT * FROM \"users\" WHERE id = ?1"
    );
    assert_eq!(
        <SearchUsers as SqlQuery<Postgres>>::SQL,
        "SELECT * FROM \"users\" WHERE (name LIKE $1 OR email LIKE $1) AND active = $2 ORDER BY id ASC"
    );
    assert_eq!(
        <SearchUsers as SqlQuery<Sqlite>>::SQL,
        "SELECT * FROM \"users\" WHERE (name LIKE ?1 OR email LIKE ?1) AND active = ?2 ORDER BY id ASC"
    );
    assert_eq!(
        <CastQuery as SqlQuery<Postgres>>::SQL,
        "SELECT * FROM \"users\" WHERE id = $1::bigint"
    );
    assert_eq!(
        <UpdateUser as SqlCommand<Postgres>>::SQL,
        "UPDATE \"users\" SET \"name\" = $1, \"score\" = $2 WHERE id = $3"
    );
    assert_eq!(
        <UpdateUser as SqlCommand<Sqlite>>::SQL,
        "UPDATE \"users\" SET \"name\" = ?1, \"score\" = ?2 WHERE id = ?3"
    );
    assert_eq!(
        <DeleteUserById as SqlCommand<Sqlite>>::SQL,
        "DELETE FROM \"users\" WHERE id = ?1"
    );
}

#[test]
fn test_crud_and_not_found_and_optional() {
    let conn = setup_db();

    // insert_returning without #[returning] uses last_insert_rowid()
    let id1: i64 = conn
        .insert_returning(&InsertUser {
            name: "Alice".into(),
            email: "alice@example.com".into(),
            active: true,
            score: 10,
            deleted_at: None,
        })
        .unwrap();
    assert_eq!(id1, 1);

    // insert_returning with #[returning("id")]
    let id2: i64 = conn
        .insert_returning(&InsertUserReturning {
            name: "Bob".into(),
            email: "bob@example.com".into(),
            active: false,
            score: 20,
            deleted_at: Some("2026-01-01".into()),
        })
        .unwrap();
    assert_eq!(id2, 2);

    // fetch & fetch_optional
    let alice = conn.fetch(&GetUserById { id: id1 }).unwrap();
    assert_eq!(alice.name, "Alice");
    assert_eq!(alice.score, 10);

    let missing_opt = conn.fetch_optional(&GetUserById { id: 999 }).unwrap();
    assert!(missing_opt.is_none());

    let missing_err = conn.fetch(&GetUserById { id: 999 }).unwrap_err();
    assert!(matches!(missing_err, ParsqlError::NotFound));

    // named param reuse (:q appears twice)
    let search = conn
        .fetch_all(&SearchUsers {
            q: "%alice%".into(),
            active: true,
        })
        .unwrap();
    assert_eq!(search.len(), 1);
    assert_eq!(search[0].id, id1);

    // update
    let updated = conn
        .update(&UpdateUser {
            id: id1,
            name: "Alice Updated".into(),
            score: 99,
        })
        .unwrap();
    assert_eq!(updated, 1);
    assert_eq!(conn.fetch(&GetUserById { id: id1 }).unwrap().score, 99);

    // select & select_all
    let count: i64 = conn
        .select(&GetUserById { id: id1 }, |row| {
            row.get::<_, i64>("score")
                .map_err(|e| ParsqlError::Database(e.to_string()))
        })
        .unwrap();
    assert_eq!(count, 99);

    // delete
    let deleted = conn.delete(&DeleteUserById { id: id2 }).unwrap();
    assert_eq!(deleted, 1);
    assert!(conn.fetch_optional(&GetUserById { id: id2 }).unwrap().is_none());

    // delete all without WHERE clause
    let deleted_all = conn.delete(&DeleteAllUsers).unwrap();
    assert_eq!(deleted_all, 1);
    assert!(conn.fetch_optional(&GetUserById { id: id1 }).unwrap().is_none());
}

#[test]
fn test_insert_many_and_upsert() {
    let conn = setup_db();

    // Empty slice
    assert_eq!(conn.insert_many::<InsertUser>(&[]).unwrap(), 0);

    // Single element
    assert_eq!(
        conn.insert_many(&[InsertUser {
            name: "Single".into(),
            email: "single@example.com".into(),
            active: true,
            score: 1,
            deleted_at: None,
        }])
        .unwrap(),
        1
    );

    // Large batch
    let batch: Vec<InsertUser> = (0..120)
        .map(|i| InsertUser {
            name: format!("User {i}"),
            email: format!("user{i}@example.com"),
            active: i % 2 == 0,
            score: i,
            deleted_at: None,
        })
        .collect();
    assert_eq!(conn.insert_many(&batch).unwrap(), 120);

    // Upsert do_update
    conn.insert(&UpsertUser {
        name: "User 0 Updated".into(),
        email: "user0@example.com".into(),
        active: false,
        score: 777,
        deleted_at: None,
    })
    .unwrap();
    let updated = conn
        .fetch(&GetUserById { id: 2 })
        .unwrap();
    assert_eq!(updated.name, "User 0 Updated");
    assert_eq!(updated.score, 777);

    // Upsert do_nothing
    let affected = conn
        .insert(&InsertIgnoreUser {
            name: "Ignored".into(),
            email: "user0@example.com".into(),
            active: true,
            score: 0,
            deleted_at: None,
        })
        .unwrap();
    assert_eq!(affected, 0);
}

#[test]
fn test_filterable_dynamic_queries_and_order_by_whitelist() {
    let conn = setup_db();
    conn.insert_many(&[
        InsertUser {
            name: "Alice".into(),
            email: "a@x.com".into(),
            active: true,
            score: 10,
            deleted_at: None,
        },
        InsertUser {
            name: "Bob".into(),
            email: "b@x.com".into(),
            active: true,
            score: 50,
            deleted_at: None,
        },
        InsertUser {
            name: "Charlie".into(),
            email: "c@x.com".into(),
            active: false,
            score: 80,
            deleted_at: Some("2026-01-01".into()),
        },
    ])
    .unwrap();

    // ILIKE on SQLite + min_score + is_null + SortSpec + Pagination
    let res = conn
        .filter(&UserFilter {
            name: Some("%o%".into()),
            active: Some(true),
            min_score: Some(20),
            only_not_deleted: Some(true),
            sort: Some(SortSpec::desc("score")),
            page: Some(Pagination::page(1, 10)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].name, "Bob");

    // Empty IN -> 1 = 0 -> empty result without SQL error
    let empty_in = conn
        .filter(&UserFilter {
            names_in: Some(vec![]),
            ..Default::default()
        })
        .unwrap();
    assert!(empty_in.is_empty());

    // Multi IN
    let multi_in = conn
        .filter(&UserFilter {
            names_in: Some(vec!["Alice".into(), "Charlie".into()]),
            sort: Some(SortSpec::asc("name")),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(multi_in.len(), 2);
    assert_eq!(multi_in[0].name, "Alice");
    assert_eq!(multi_in[1].name, "Charlie");

    // Whitelist rejection
    let bad_sort = UserFilter {
        sort: Some(SortSpec::asc("email")),
        ..Default::default()
    };
    let err = conn.filter(&bad_sort).unwrap_err();
    assert!(matches!(err, ParsqlError::InvalidOrderBy { .. }));

    // Verify dynamic SQL buffer output on SQLite
    let filter_spec = UserFilter {
        name: Some("%a%".into()),
        active: Some(true),
        ..Default::default()
    };
    let (sql, params) =
        DynamicQuery::<Sqlite, dyn SqliteToSql>::build_query(&filter_spec).unwrap();
    assert_eq!(
        sql,
        "SELECT * FROM \"users\" WHERE LOWER(\"name\") LIKE LOWER(?1) AND \"active\" = ?2 ORDER BY id ASC"
    );
    assert_eq!(params.len(), 2);
}

#[test]
fn test_transactions_commit_and_rollback() {
    let mut conn = setup_db();

    {
        let tx = transactional::begin(&mut conn).unwrap();
        tx.insert(&InsertUser {
            name: "RolledBack".into(),
            email: "rb@x.com".into(),
            active: true,
            score: 1,
            deleted_at: None,
        })
        .unwrap();
        tx.rollback().unwrap();
    }

    assert!(conn
        .filter(&UserFilter::default())
        .unwrap()
        .is_empty());

    {
        let tx = transactional::begin(&mut conn).unwrap();
        let id: i64 = tx
            .insert_returning(&InsertUser {
                name: "Committed".into(),
                email: "ok@x.com".into(),
                active: true,
                score: 42,
                deleted_at: None,
            })
            .unwrap();
        assert_eq!(tx.fetch(&GetUserById { id }).unwrap().name, "Committed");
        tx.commit().unwrap();
    }

    assert_eq!(conn.filter(&UserFilter::default()).unwrap().len(), 1);
}

#[derive(FromRow, Debug, Clone, PartialEq, Eq)]
#[from_row(by_index)]
struct UserByIndex {
    id: i64,
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(UserByIndex)]
#[select("id, name, email, active, score, deleted_at")]
#[where_clause("id = :id")]
struct GetUserByIndex {
    id: i64,
}

#[derive(SqlParams)]
#[allow(dead_code)]
struct ManyParams17 {
    p1: i64,
    p2: i64,
    p3: i64,
    p4: i64,
    p5: i64,
    p6: i64,
    p7: i64,
    p8: i64,
    p9: i64,
    p10: i64,
    p11: i64,
    p12: i64,
    p13: i64,
    p14: i64,
    p15: i64,
    p16: i64,
    p17: i64,
}

#[test]
fn test_from_row_by_index_and_zero_alloc_params() {
    let conn = setup_db();

    let id: i64 = conn
        .insert_returning(&InsertUser {
            name: "Indexed".into(),
            email: "indexed@example.com".into(),
            active: true,
            score: 77,
            deleted_at: None,
        })
        .unwrap();

    let user = conn.fetch(&GetUserByIndex { id }).unwrap();
    assert_eq!(user.id, id);
    assert_eq!(user.name, "Indexed");
    assert_eq!(user.score, 77);

    let all = conn.fetch_all(&GetUserByIndex { id }).unwrap();
    assert_eq!(all, vec![user]);

    // 0 params -> Params::Empty
    let empty_del = DeleteAllUsers;
    let empty_params = SqlParams::params(&empty_del).unwrap();
    assert!(matches!(empty_params, Params::Empty));
    assert!(empty_params.is_empty());

    // 1..=16 params -> stack Params::N*
    let one = GetUserByIndex { id };
    let one_params = SqlParams::params(&one).unwrap();
    assert!(matches!(one_params, Params::N1(_)));
    assert_eq!(one_params.len(), 1);

    // >16 params -> Params::Heap and write_params
    let many = ManyParams17 {
        p1: 1,
        p2: 2,
        p3: 3,
        p4: 4,
        p5: 5,
        p6: 6,
        p7: 7,
        p8: 8,
        p9: 9,
        p10: 10,
        p11: 11,
        p12: 12,
        p13: 13,
        p14: 14,
        p15: 15,
        p16: 16,
        p17: 17,
    };
    let heap_params = SqlParams::params(&many).unwrap();
    assert!(matches!(heap_params, Params::Heap(_)));
    assert_eq!(heap_params.len(), 17);

    let mut buf = ParamBatch::default();
    SqlParams::write_params(&many, &mut buf).unwrap();
    assert_eq!(buf.len(), 17);
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id")]
struct BorrowedInsertUser<'a> {
    name: &'a str,
    email: &'a str,
    active: bool,
    score: i64,
    deleted_at: Option<&'a str>,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("email = :email AND active = :active")]
struct BorrowedGetByEmail<'a> {
    email: &'a str,
    active: bool,
}

#[derive(Updateable, UpdateParams)]
#[table("users")]
#[update("name")]
#[where_clause("email = :email")]
struct BorrowedRenameUser<'a> {
    email: &'a str,
    name: &'a str,
}

#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[order_by_allowed("id", "name")]
struct BorrowedUserFilter<'a> {
    #[filter(op = "ilike")]
    name: Option<&'a str>,
    active: Option<bool>,
    #[filter(op = "in", column = "id")]
    ids: Option<&'a [i64]>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
}

#[test]
fn test_zero_copy_lifetimes_count_exists_and_inline_sql() {
    let conn = setup_db();

    let name_buf = String::from("Grace Hopper");
    let email_buf = String::from("grace@example.com");
    let id1: i64 = conn
        .insert_returning(&BorrowedInsertUser {
            name: &name_buf,
            email: &email_buf,
            active: true,
            score: 100,
            deleted_at: None,
        })
        .unwrap();
    let id2: i64 = conn
        .insert_returning(&BorrowedInsertUser {
            name: "Ada Lovelace",
            email: "ada@example.com",
            active: false,
            score: 90,
            deleted_at: Some("2026-05-01"),
        })
        .unwrap();

    // Borrowed Queryable + Updateable
    let fetched = conn
        .fetch(&BorrowedGetByEmail {
            email: &email_buf,
            active: true,
        })
        .unwrap();
    assert_eq!(fetched.id, id1);

    let updated = conn
        .update(&BorrowedRenameUser {
            email: &email_buf,
            name: "Rear Admiral Grace",
        })
        .unwrap();
    assert_eq!(updated, 1);

    // Borrowed Filterable + count() + exists()
    let ids_slice = [id1, id2];
    let f = BorrowedUserFilter {
        name: Some("%grace%"),
        active: Some(true),
        ids: Some(&ids_slice),
        sort: Some(SortSpec::desc("id")),
        page: Some(Pagination::page(1, 10)),
    };
    assert_eq!(conn.count(&f).unwrap(), 1);
    assert!(conn.exists(&f).unwrap());
    let rows = conn.filter(&f).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "Rear Admiral Grace");

    let empty_f = BorrowedUserFilter {
        active: Some(true),
        ids: Some(&[]),
        ..Default::default()
    };
    assert_eq!(conn.count(&empty_f).unwrap(), 0);
    assert!(!conn.exists(&empty_f).unwrap());

    // Inline sql_query! & sql_exec!
    let target_email = "ada@example.com";
    let scalar_score: i64 = conn
        .fetch_scalar(&sql_query!(
            "SELECT score FROM users WHERE email = :email" => i64,
            email = target_email
        ))
        .unwrap();
    assert_eq!(scalar_score, 90);

    let found_ada = conn
        .fetch_exists(&sql_query!(
            "SELECT 1 FROM users WHERE email = :target_email AND score >= :min_score",
            target_email,
            min_score = 80i64
        ))
        .unwrap();
    assert!(found_ada);

    let missing_ada = conn
        .fetch_exists(&sql_query!(
            "SELECT 1 FROM users WHERE email = :target_email AND score >= :min_score",
            target_email,
            min_score = 999i64
        ))
        .unwrap();
    assert!(!missing_ada);

    let q_inline = sql_query!(
        "SELECT id, name, email, active, score, deleted_at FROM users WHERE (name LIKE :q OR email LIKE :q)" => User,
        q = "%Grace%"
    );
    let matched_user = conn.fetch(&q_inline).unwrap();
    assert_eq!(matched_user.id, id1);

    let delta = 5i64;
    let exec_rows = conn
        .exec(&sql_exec!(
            "UPDATE users SET score = score + :delta WHERE id = :id",
            delta,
            id = id2
        ))
        .unwrap();
    assert_eq!(exec_rows, 1);
    let new_score: i64 = conn
        .fetch_scalar(&sql_query!("SELECT score FROM users WHERE id = :id" => i64, id = id2))
        .unwrap();
    assert_eq!(new_score, 95);
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeviceMeta {
    os: String,
    rev: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceStatus {
    Active,
    Revoked,
}

impl DeviceStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }

    fn parse(raw: &str) -> std::result::Result<Self, String> {
        match raw {
            "active" => Ok(Self::Active),
            "revoked" => Ok(Self::Revoked),
            other => Err(format!("unknown status: {other}")),
        }
    }
}

#[derive(Insertable, SqlParams, FromRow, Debug, PartialEq, Eq)]
#[table("devices")]
struct DeviceModel {
    id: String,
    #[column(try_from = "String", parse = "DeviceStatus::parse", into = "DeviceStatus::as_str")]
    status: DeviceStatus,
    #[column(try_from = "String", parse = "DeviceStatus::parse", into = "DeviceStatus::as_str")]
    prev_status: Option<DeviceStatus>,
    #[column(json)]
    meta: DeviceMeta,
    #[column(json)]
    extra: Option<DeviceMeta>,
}

#[derive(Queryable, SqlParams)]
#[table("devices")]
#[result(DeviceModel)]
#[where_clause("id = :id")]
struct GetDeviceById<'a> {
    id: &'a str,
}

#[derive(Updateable, UpdateParams)]
#[table("devices")]
#[update("status, meta")]
#[where_clause("id = :id")]
struct UpdateDevice<'a> {
    id: &'a str,
    #[column(into = "DeviceStatus::as_str")]
    status: DeviceStatus,
    #[column(json)]
    meta: DeviceMeta,
}

#[test]
fn test_column_json_and_enum_transforms() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE devices (
            id TEXT PRIMARY KEY,
            status TEXT NOT NULL,
            prev_status TEXT NULL,
            meta TEXT NOT NULL,
            extra TEXT NULL
        );
        ",
    )
    .unwrap();

    let d1 = DeviceModel {
        id: "dev-1".into(),
        status: DeviceStatus::Active,
        prev_status: Some(DeviceStatus::Revoked),
        meta: DeviceMeta {
            os: "linux".into(),
            rev: 1,
        },
        extra: Some(DeviceMeta {
            os: "backup".into(),
            rev: 0,
        }),
    };
    let d2 = DeviceModel {
        id: "dev-2".into(),
        status: DeviceStatus::Revoked,
        prev_status: None,
        meta: DeviceMeta {
            os: "macos".into(),
            rev: 2,
        },
        extra: None,
    };

    assert_eq!(conn.insert_many(&[d1, d2]).unwrap(), 2);

    let got = conn.fetch(&GetDeviceById { id: "dev-1" }).unwrap();
    assert_eq!(got.status, DeviceStatus::Active);
    assert_eq!(got.prev_status, Some(DeviceStatus::Revoked));
    assert_eq!(got.meta.os, "linux");
    assert_eq!(got.extra.as_ref().map(|m| m.rev), Some(0));

    conn.update(&UpdateDevice {
        id: "dev-1",
        status: DeviceStatus::Revoked,
        meta: DeviceMeta {
            os: "linux".into(),
            rev: 2,
        },
    })
    .unwrap();

    let got_updated = conn.fetch(&GetDeviceById { id: "dev-1" }).unwrap();
    assert_eq!(got_updated.status, DeviceStatus::Revoked);
    assert_eq!(got_updated.meta.rev, 2);

    let got2 = conn.fetch(&GetDeviceById { id: "dev-2" }).unwrap();
    assert_eq!(got2.prev_status, None);
    assert_eq!(got2.extra, None);
}

#[derive(Updateable, UpdateParams)]
#[table("jobs")]
#[update_expr("retry_count = retry_count + 1")]
#[update_expr("attempts = attempts + :step")]
#[where_clause("id = :id AND rev = :expected_rev")]
struct BumpJobRetry {
    id: i64,
    step: i64,
    expected_rev: i64,
}

#[derive(Insertable, SqlParams)]
#[table("local_chunks")]
#[on_conflict("chunk_id", do_update = "payload", do_update_expr = "synced = MAX(local_chunks.synced, excluded.synced)")]
struct UpsertChunk<'a> {
    chunk_id: &'a str,
    payload: &'a str,
    synced: i64,
}

#[test]
fn test_update_expr_on_conflict_expr_and_error_classification() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        PRAGMA foreign_keys = ON;
        CREATE TABLE jobs (
            id INTEGER PRIMARY KEY,
            retry_count INTEGER NOT NULL DEFAULT 0,
            attempts INTEGER NOT NULL DEFAULT 0,
            rev INTEGER NOT NULL DEFAULT 1,
            parent_id INTEGER NULL REFERENCES jobs(id),
            code TEXT NOT NULL UNIQUE,
            CHECK (attempts >= 0)
        );
        CREATE TABLE local_chunks (
            chunk_id TEXT PRIMARY KEY,
            payload TEXT NOT NULL,
            synced INTEGER NOT NULL
        );
        ",
    )
    .unwrap();

    conn.exec(&sql_exec!(
        "INSERT INTO jobs (id, retry_count, attempts, rev, code) VALUES (:id, 0, 1, 1, :code)",
        id = 1i64,
        code = "job-a"
    ))
    .unwrap();

    // Standalone update_expr + optimistic locking via require_affected
    let affected = conn
        .update(&BumpJobRetry {
            id: 1,
            step: 3,
            expected_rev: 1,
        })
        .unwrap();
    ParsqlError::require_affected(affected, "job rev").unwrap();

    let (retries, attempts): (i64, i64) = conn
        .select(
            &sql_query!("SELECT retry_count, attempts FROM jobs WHERE id = :id", id = 1i64),
            |r| Ok((r.get(0).unwrap(), r.get(1).unwrap())),
        )
        .unwrap();
    assert_eq!((retries, attempts), (1, 4));

    let stale = conn
        .update(&BumpJobRetry {
            id: 1,
            step: 1,
            expected_rev: 99,
        })
        .unwrap();
    let conflict_err = ParsqlError::require_affected(stale, "stale revision").unwrap_err();
    assert!(conflict_err.is_conflict());
    assert_eq!(conflict_err.kind(), Some(DbErrorKind::Conflict));

    // on_conflict do_update_expr preserves higher synced flag
    conn.insert(&UpsertChunk {
        chunk_id: "c1",
        payload: "v1",
        synced: 10,
    })
    .unwrap();
    conn.insert(&UpsertChunk {
        chunk_id: "c1",
        payload: "v2",
        synced: 5,
    })
    .unwrap();
    let synced_val: i64 = conn
        .fetch_scalar(&sql_query!(
            "SELECT synced FROM local_chunks WHERE chunk_id = :id" => i64,
            id = "c1"
        ))
        .unwrap();
    assert_eq!(synced_val, 10);

    // UniqueViolation
    let dup_err = conn
        .exec(&sql_exec!(
            "INSERT INTO jobs (id, code) VALUES (:id, :code)",
            id = 2i64,
            code = "job-a"
        ))
        .unwrap_err();
    assert!(dup_err.is_unique_violation());
    assert!(dup_err.is_conflict());

    // ForeignKeyViolation
    let fk_err = conn
        .exec(&sql_exec!(
            "INSERT INTO jobs (id, parent_id, code) VALUES (:id, :parent, :code)",
            id = 3i64,
            parent = 999i64,
            code = "job-fk"
        ))
        .unwrap_err();
    assert!(fk_err.is_foreign_key_violation());

    // CheckViolation
    let chk_err = conn
        .exec(&sql_exec!(
            "INSERT INTO jobs (id, attempts, code) VALUES (:id, :attempts, :code)",
            id = 4i64,
            attempts = -1i64,
            code = "job-chk"
        ))
        .unwrap_err();
    assert_eq!(chk_err.kind(), Some(DbErrorKind::CheckViolation));
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_async_sqlite_pool_crud_and_transactions() {
    let pool = AsyncSqlitePool::open_in_memory().await.unwrap();
    pool.interact(|conn| {
        conn.execute_batch(
            "
            CREATE TABLE users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                email TEXT NOT NULL UNIQUE,
                active BOOLEAN NOT NULL DEFAULT 1,
                score INTEGER NOT NULL DEFAULT 0,
                deleted_at TEXT NULL
            );
            ",
        )
        .map_err(|e| ParsqlError::Database(e.to_string()))
    })
    .await
    .unwrap();

    let id: i64 = pool
        .insert_returning(InsertUser {
            name: "Async Alice".into(),
            email: "async@example.com".into(),
            active: true,
            score: 55,
            deleted_at: None,
        })
        .await
        .unwrap();

    let u = pool.fetch(GetUserById { id }).await.unwrap();
    assert_eq!(u.name, "Async Alice");

    let count = pool
        .count(UserFilter {
            active: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert!(pool
        .exists(UserFilter {
            active: Some(true),
            ..Default::default()
        })
        .await
        .unwrap());

    let filtered = pool
        .filter(UserFilter {
            active: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);

    let scalar: i64 = pool
        .fetch_scalar(sql_query!("SELECT score FROM users WHERE id = :id" => i64, id))
        .await
        .unwrap();
    assert_eq!(scalar, 55);

    // Transaction rollback then commit
    let rb = pool
        .transaction(move |tx| {
            tx.exec(&sql_exec!("UPDATE users SET score = 999 WHERE id = :id", id))?;
            Err::<(), _>(ParsqlError::Other("force rollback".into()))
        })
        .await;
    assert!(rb.is_err());
    assert_eq!(
        pool.fetch(GetUserById { id }).await.unwrap().score,
        55
    );

    pool.transaction(move |tx| {
        tx.exec(&sql_exec!("UPDATE users SET score = 888 WHERE id = :id", id))
    })
    .await
    .unwrap();
    assert_eq!(
        pool.fetch(GetUserById { id }).await.unwrap().score,
        888
    );
}

mod infallible_parse_no_warn {
    #![deny(unreachable_code)]
    use crate::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct WrappedI64(i64);

    fn wrap_infallible(v: i64) -> std::result::Result<WrappedI64, std::convert::Infallible> {
        Ok(WrappedI64(v))
    }

    #[derive(FromRow, Debug, PartialEq, Eq)]
    struct WrappedRow {
        id: i64,
        #[column(try_from = "i64", parse = "wrap_infallible")]
        score: WrappedI64,
        #[column(try_from = "i64", parse = "wrap_infallible")]
        opt_score: Option<WrappedI64>,
    }

    #[test]
    fn test_infallible_parse_has_no_unreachable_code_warning() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE wr (id INTEGER PRIMARY KEY, score INTEGER NOT NULL, opt_score INTEGER);",
        )
        .unwrap();
        conn.execute("INSERT INTO wr (id, score, opt_score) VALUES (1, 42, NULL)", [])
            .unwrap();
        let row: WrappedRow = conn
            .fetch(&sql_query!(
                "SELECT :cols(WrappedRow) FROM wr WHERE id = :id" => WrappedRow,
                id = 1i64
            ))
            .unwrap();
        assert_eq!(row.id, 1);
        assert_eq!(row.score, WrappedI64(42));
        assert_eq!(row.opt_score, None);
        assert_eq!(WrappedRow::COLUMNS, "\"id\", \"score\", \"opt_score\"");
        assert_eq!(WrappedRow::COLUMN_NAMES, &["id", "score", "opt_score"]);
    }
}

#[derive(Insertable, SqlParams, FromRow, Debug, PartialEq, Eq)]
#[table("flags")]
struct FlagRecord {
    id: i64,
    #[column(bool_int)]
    enabled: bool,
    #[column(bool_int)]
    archived: Option<bool>,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[select_columns]
#[where_clause("id = :id")]
struct GetUserProjected {
    id: i64,
}

#[test]
fn test_bool_int_columns_projection_fetch_opts_and_pragmas() {
    let conn = setup_db();
    conn.execute_batch(
        "CREATE TABLE flags (id INTEGER PRIMARY KEY, enabled INTEGER NOT NULL, archived INTEGER);",
    )
    .unwrap();

    conn.insert(&FlagRecord {
        id: 1,
        enabled: true,
        archived: Some(false),
    })
    .unwrap();
    conn.insert(&FlagRecord {
        id: 2,
        enabled: false,
        archived: None,
    })
    .unwrap();

    let f1: FlagRecord = conn
        .fetch(&sql_query!("SELECT :cols(FlagRecord) FROM flags WHERE id = 1" => FlagRecord))
        .unwrap();
    assert_eq!(
        f1,
        FlagRecord {
            id: 1,
            enabled: true,
            archived: Some(false),
        }
    );
    let f2: FlagRecord = conn
        .fetch(&sql_query!("SELECT :cols(FlagRecord) FROM flags WHERE id = 2" => FlagRecord))
        .unwrap();
    assert_eq!(
        f2,
        FlagRecord {
            id: 2,
            enabled: false,
            archived: None,
        }
    );

    // Queryable #[select_columns] + HasColumns + :cols(User)
    assert_eq!(
        <GetUserProjected as SqlQuery<Sqlite>>::SQL,
        "SELECT \"id\", \"name\", \"email\", \"active\", \"score\", \"deleted_at\" FROM \"users\" WHERE id = ?1"
    );
    let uid: i64 = conn
        .insert_returning(&InsertUser {
            name: "Projected".into(),
            email: "proj@example.com".into(),
            active: true,
            score: 77,
            deleted_at: None,
        })
        .unwrap();
    let projected = conn.fetch(&GetUserProjected { id: uid }).unwrap();
    assert_eq!(projected.email, "proj@example.com");

    // fetch_scalar_opt & fetch_one_opt (sync + tx)
    let found_score: Option<i64> = conn
        .fetch_scalar_opt(&sql_query!("SELECT score FROM users WHERE id = :id" => i64, id = uid))
        .unwrap();
    assert_eq!(found_score, Some(77));
    let missing_score: Option<i64> = conn
        .fetch_scalar_opt(&sql_query!("SELECT score FROM users WHERE id = :id" => i64, id = 999_999i64))
        .unwrap();
    assert_eq!(missing_score, None);
    assert!(conn
        .fetch_one_opt(&GetUserProjected { id: 999_999 })
        .unwrap()
        .is_none());

    let mut conn_mut = setup_db();
    let tx = transactional::begin(&mut conn_mut).unwrap();
    let tx_none: Option<i64> =
        transactional::tx_fetch_scalar_opt(&tx, &sql_query!("SELECT score FROM users WHERE id = 999999" => i64))
            .unwrap();
    assert_eq!(tx_none, None);
    assert!(transactional::tx_fetch_one_opt(&tx, &GetUserById { id: 999_999 })
        .unwrap()
        .is_none());
    tx.commit().unwrap();

    // SqlitePragmas::hardened()
    let hardened_conn = Connection::open_in_memory().unwrap();
    SqlitePragmas::hardened().apply(&hardened_conn).unwrap();
    let fk: i64 = hardened_conn
        .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
        .unwrap();
    let timeout: i64 = hardened_conn
        .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
        .unwrap();
    let sec_del: i64 = hardened_conn
        .query_row("PRAGMA secure_delete;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fk, 1);
    assert_eq!(timeout, 5000);
    assert_eq!(sec_del, 1);
    assert!(SqlitePragmas::new().journal_mode("INVALID;DROP").to_sql().is_err());
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_async_sqlite_pragmas_batch_and_fetch_opts() {
    let dir = std::env::temp_dir().join(format!(
        "parsql_pragmas_test_{}.db",
        std::process::id()
    ));
    let pool = AsyncSqlitePool::open_with_pragmas(dir.clone(), SqlitePragmas::hardened())
        .await
        .unwrap();
    pool.batch_execute(
        "CREATE TABLE kv (k TEXT PRIMARY KEY, v INTEGER NOT NULL);
         INSERT INTO kv (k, v) VALUES ('alpha', 10);",
    )
    .await
    .unwrap();

    let hit: Option<i64> = pool
        .fetch_scalar_opt(sql_query!("SELECT v FROM kv WHERE k = :k" => i64, k = "alpha"))
        .await
        .unwrap();
    assert_eq!(hit, Some(10));

    let miss: Option<i64> = pool
        .fetch_scalar_opt(sql_query!("SELECT v FROM kv WHERE k = :k" => i64, k = "missing"))
        .await
        .unwrap();
    assert_eq!(miss, None);

    let row_miss: Option<User> = pool
        .fetch_one_opt(sql_query!("SELECT 1 AS id, 'x' AS name, 'x' AS email, 1 AS active, 0 AS score, NULL AS deleted_at WHERE 1 = 0" => User))
        .await
        .unwrap();
    assert!(row_miss.is_none());

    let mode: String = pool
        .interact(|c| {
            c.query_row("PRAGMA journal_mode;", [], |r| r.get(0))
                .map_err(|e| ParsqlError::Database(e.to_string()))
        })
        .await
        .unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    drop(pool);
    let _ = std::fs::remove_file(&dir);
    let _ = std::fs::remove_file(dir.with_extension("db-wal"));
    let _ = std::fs::remove_file(dir.with_extension("db-shm"));
}

#[cfg(feature = "tokio")]
#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[select_columns]
#[order_by_allowed("id")]
struct ProjectedUserFilter {
    active: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
}

#[cfg(feature = "tokio")]
#[derive(Filterable, Default)]
#[table("users u")]
#[result(User)]
#[select_columns("u")]
struct AliasedProjectedUserFilter {
    #[filter(column = "u.active")]
    active: Option<bool>,
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_owned_inline_sql_inferred_scalar_and_filterable_select_columns() {
    let pool = AsyncSqlitePool::open_in_memory_with_pragmas(SqlitePragmas::hardened())
        .await
        .unwrap();
    pool.batch_execute(
        "
        CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL UNIQUE,
            active BOOLEAN NOT NULL DEFAULT 1,
            score INTEGER NOT NULL DEFAULT 0,
            deleted_at TEXT NULL
        );
        ",
    )
    .await
    .unwrap();

    // Non-'static &str and Option<&str> passed straight into AsyncSqlitePool via `owned`!
    let local_name = String::from("Owned Grace");
    let local_email = "owned.grace@example.com";
    let local_deleted: Option<&str> = None;

    let inserted = pool
        .exec(sql_exec!(
            owned "INSERT INTO users (name, email, active, score, deleted_at) VALUES (:name, :email, :active, :score, :deleted)",
            name = local_name.as_str(),
            email = local_email,
            active = true,
            score = 84i64,
            deleted = local_deleted
        ))
        .await
        .unwrap();
    assert_eq!(inserted, 1);

    // Per-binding `owned` modifier + literal parameter named `owned`
    let upd = pool
        .exec(sql_exec!(
            "UPDATE users SET score = score + :owned WHERE email = :email",
            owned = 6i64,
            owned email = local_email
        ))
        .await
        .unwrap();
    assert_eq!(upd, 1);

    // Zero turbofish / zero type annotation on fetch_scalar & fetch_scalar_opt!
    let inferred_score = pool
        .fetch_scalar(sql_query!(
            owned "SELECT score FROM users WHERE email = :email" => i64,
            email = local_email
        ))
        .await
        .unwrap();
    assert_eq!(inferred_score, 90i64);

    let inferred_opt = pool
        .fetch_scalar_opt(sql_query!(
            owned "SELECT score FROM users WHERE email = :email" => i64,
            email = "missing@example.com"
        ))
        .await
        .unwrap();
    assert_eq!(inferred_opt, None);

    // Filterable #[select_columns] & #[select_columns("u")]
    let pf = ProjectedUserFilter {
        active: Some(true),
        sort: Some(SortSpec::asc("id")),
    };
    let (pf_sql, _) = pf.build_query().unwrap();
    assert_eq!(
        pf_sql,
        "SELECT \"id\", \"name\", \"email\", \"active\", \"score\", \"deleted_at\" FROM \"users\" WHERE \"active\" = ?1 ORDER BY \"id\" ASC"
    );
    let rows = pool.filter(pf).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].score, 90);

    let af = AliasedProjectedUserFilter { active: Some(true) };
    let (af_sql, _) = af.build_query().unwrap();
    assert_eq!(
        af_sql,
        "SELECT \"u\".\"id\", \"u\".\"name\", \"u\".\"email\", \"u\".\"active\", \"u\".\"score\", \"u\".\"deleted_at\" FROM \"users\" AS \"u\" WHERE \"u\".\"active\" = ?1"
    );
    let aliased_rows = pool.filter(af).await.unwrap();
    assert_eq!(aliased_rows.len(), 1);
    assert_eq!(aliased_rows[0].email, "owned.grace@example.com");
}

mod hygienic_inline_only {
    pub fn build_query_and_exec() -> usize {
        let q = parsql_sqlite::sql_query!("SELECT id FROM devices WHERE id = :id" => i64, id = 1i64);
        let e = parsql_sqlite::sql_exec!("DELETE FROM devices WHERE id = :id", id = 1i64);
        let _ = (&q, &e);
        2
    }
}

#[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[sql_enum(rename_all = "snake_case")]
enum DeviceState {
    PendingApproval,
    Active,
    #[sql_enum(rename = "revoked_by_admin")]
    Revoked,
}

#[derive(FromRow, Debug, PartialEq, Eq)]
#[allow(dead_code)]
struct VaultDeviceRow {
    id: i64,
    label: String,
    #[column(sql_enum)]
    state: DeviceState,
    #[column(sql_enum)]
    prev_state: Option<DeviceState>,
    revision: i64,
}

#[derive(Insertable, SqlParams)]
#[table("vault_devices")]
#[returning("id")]
struct InsertVaultDevice {
    label: String,
    #[column(sql_enum)]
    state: DeviceState,
    #[column(sql_enum)]
    prev_state: Option<DeviceState>,
    revision: i64,
}

#[derive(Updateable, UpdateParams)]
#[table("vault_devices")]
#[update("label, state")]
#[where_clause("id = :id")]
struct UpdateVaultDevice {
    id: i64,
    label: String,
    #[column(sql_enum)]
    state: DeviceState,
    #[version]
    revision: i64,
}

#[test]
fn test_sql_enum_optimistic_version_returning_and_hygienic_inline_sql() {
    assert_eq!(hygienic_inline_only::build_query_and_exec(), 2);
    assert_eq!(DeviceState::PendingApproval.as_str(), "pending_approval");
    assert_eq!(DeviceState::Revoked.as_str(), "revoked_by_admin");
    assert_eq!(
        "revoked_by_admin".parse::<DeviceState>().unwrap(),
        DeviceState::Revoked
    );

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE vault_devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            label TEXT NOT NULL,
            state TEXT NOT NULL,
            prev_state TEXT NULL,
            revision INTEGER NOT NULL
        );
        ",
    )
    .unwrap();

    let id: i64 = conn
        .insert_returning(&InsertVaultDevice {
            label: "Phone".into(),
            state: DeviceState::PendingApproval,
            prev_state: Some(DeviceState::Active),
            revision: 1,
        })
        .unwrap();

    // Update succeeds with matching revision and bumps revision to 2
    conn.update_optimistic(&UpdateVaultDevice {
        id,
        label: "Phone Pro".into(),
        state: DeviceState::Active,
        revision: 1,
    })
    .unwrap();

    // Stale revision returns ParsqlError::Conflict
    let err = conn
        .update_optimistic(&UpdateVaultDevice {
            id,
            label: "Stale".into(),
            state: DeviceState::Revoked,
            revision: 1,
        })
        .unwrap_err();
    assert!(err.is_conflict());

    // Atomic UPDATE ... RETURNING :cols(VaultDeviceRow) with owned SqlEnum
    let updated: VaultDeviceRow = conn
        .fetch(&sql_query!(
            owned "UPDATE vault_devices SET state = :state WHERE id = :id RETURNING :cols(VaultDeviceRow)" => VaultDeviceRow,
            state = DeviceState::Revoked,
            id = id
        ))
        .unwrap();
    assert_eq!(updated.label, "Phone Pro");
    assert_eq!(updated.state, DeviceState::Revoked);
    assert_eq!(updated.prev_state, Some(DeviceState::Active));
    assert_eq!(updated.revision, 2);

    // Filter with sql_query!(owned ...) directly on SqlEnum ref
    let found_id = conn
        .fetch_scalar(&sql_query!(
            owned "SELECT id FROM vault_devices WHERE state = :state" => i64,
            state = &DeviceState::Revoked
        ))
        .unwrap();
    assert_eq!(found_id, id);
}

mod zero_import_hygiene_test {
    use parsql_sqlite::{
        fetch, fetch_all, insert, sql_exec, sql_query, Connection, Deletable, Filterable, FromRow,
        Insertable, Queryable, SqlEnum, SqlParams, UpdateParams, Updateable,
    };

    #[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
    enum HygState {
        Ready,
        Archived,
    }

    #[derive(FromRow, Debug, PartialEq, Eq)]
    struct HygItem {
        id: i64,
        title: String,
        #[column(sql_enum)]
        state: HygState,
    }

    #[derive(Insertable, SqlParams)]
    #[table("hyg_items")]
    struct InsertHygItem<'a> {
        title: &'a str,
        #[column(sql_enum)]
        state: HygState,
    }

    #[derive(Queryable, SqlParams)]
    #[table("hyg_items")]
    #[result(HygItem)]
    #[where_clause("id = :id")]
    struct GetHygItem {
        id: i64,
    }

    #[derive(Updateable, UpdateParams)]
    #[table("hyg_items")]
    #[update("title")]
    #[where_clause("id = :id")]
    struct RenameHygItem<'a> {
        id: i64,
        title: &'a str,
    }

    #[derive(Deletable, SqlParams)]
    #[table("hyg_items")]
    #[where_clause("id = :id")]
    struct DeleteHygItem {
        id: i64,
    }

    #[derive(Filterable, Default)]
    #[table("hyg_items")]
    #[result(HygItem)]
    #[select_columns]
    struct HygFilter {
        title: Option<String>,
    }

    #[test]
    fn test_zero_import_hygiene_end_to_end() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE hyg_items (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, state TEXT NOT NULL);",
        )
        .unwrap();

        insert(
            &conn,
            &InsertHygItem {
                title: "first",
                state: HygState::Ready,
            },
        )
        .unwrap();

        let item = fetch(&conn, &GetHygItem { id: 1 }).unwrap();
        assert_eq!(item.title, "first");
        assert_eq!(item.state, HygState::Ready);

        let via_inline = fetch(
            &conn,
            &sql_query!(
                "SELECT :cols(HygItem) FROM hyg_items WHERE title = :title" => HygItem,
                title = "first"
            ),
        )
        .unwrap();
        assert_eq!(via_inline, item);

        let rows = fetch_all(
            &conn,
            &sql_query!(
                "SELECT :cols(HygItem) FROM hyg_items ORDER BY id" => HygItem
            ),
        )
        .unwrap();
        assert_eq!(rows.len(), 1);

        parsql_sqlite::update(
            &conn,
            &RenameHygItem {
                id: 1,
                title: "second",
            },
        )
        .unwrap();
        parsql_sqlite::exec(
            &conn,
            &sql_exec!(
                "UPDATE hyg_items SET state = :state WHERE id = :id",
                state = HygState::Archived.as_str(),
                id = 1i64
            ),
        )
        .unwrap();
        let _filter = HygFilter {
            title: Some("second".into()),
        };
        let _del = DeleteHygItem { id: 1 };
    }

    #[derive(parsql_sqlite::Updateable, parsql_sqlite::UpdateParams)]
    #[table("hyg_items")]
    #[update("title, state")]
    #[where_clause("id = :id")]
    struct PatchHygItem<'a> {
        id: i64,
        #[coalesce]
        title: Option<&'a str>,
        #[column(coalesce)]
        state: Option<&'a str>,
    }

    #[test]
    fn sqlite_tuple_from_row_and_coalesce_update_work_end_to_end() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE hyg_items (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, state TEXT NOT NULL);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO hyg_items (title, state) VALUES ('initial', 'draft')",
            [],
        )
        .unwrap();

        let affected = parsql_sqlite::update(
            &conn,
            &PatchHygItem {
                id: 1,
                title: Some("renamed"),
                state: None,
            },
        )
        .unwrap();
        assert_eq!(affected, 1);

        let tuple_row = parsql_sqlite::fetch(
            &conn,
            &parsql_sqlite::sql_query!(
                "SELECT id, title, state FROM hyg_items WHERE id = :id" => (i64, String, String),
                id = 1i64
            ),
        )
        .unwrap();
        assert_eq!(tuple_row, (1, "renamed".to_string(), "draft".to_string()));
    }
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id, name, email, active, score, deleted_at")]
#[result(User)]
struct InsertUserReturningRow {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Updateable, UpdateParams)]
#[table("users")]
#[update("name")]
#[update_expr("score = score + :bonus")]
#[where_clause("id = :id")]
#[returning("id, name, score")]
#[result((i64, String, i64))]
struct PatchUserScoreReturning<'a> {
    id: i64,
    #[coalesce]
    name: Option<&'a str>,
    bonus: i64,
}

#[derive(Updateable, UpdateParams)]
#[table("users")]
#[update("name, score")]
#[where_clause("id = :id")]
#[returning("id, name, email, active, score, deleted_at")]
#[result(User)]
struct UpdateUserReturningRow {
    id: i64,
    name: String,
    score: i64,
}

#[derive(Deletable, SqlParams)]
#[table("users")]
#[where_clause("id = :id")]
#[returning("id, name, email, active, score, deleted_at")]
#[result(User)]
struct DeleteUserReturningRow {
    id: i64,
}

#[test]
fn test_sync_insert_update_delete_returning_and_update_returning_opt() {
    let mut conn = setup_db();

    let inserted: User = conn
        .fetch(&InsertUserReturningRow {
            name: "Grace".into(),
            email: "grace.ret@example.com".into(),
            active: true,
            score: 10,
            deleted_at: None,
        })
        .unwrap();
    assert_eq!(inserted.name, "Grace");
    assert_eq!(inserted.score, 10);

    // update_returning matching row (tuple result + coalesce + update_expr)
    let patched: (i64, String, i64) = update_returning(
        &conn,
        &PatchUserScoreReturning {
            id: inserted.id,
            name: None,
            bonus: 5,
        },
    )
    .unwrap();
    assert_eq!(patched, (inserted.id, "Grace".to_string(), 15));

    // update_returning non-matching row -> ParsqlError::NotFound
    let miss_err = update_returning(
        &conn,
        &PatchUserScoreReturning {
            id: 999_999,
            name: Some("Ghost"),
            bonus: 1,
        },
    )
    .unwrap_err();
    assert!(matches!(miss_err, ParsqlError::NotFound));

    // update_returning_opt matching and non-matching
    let opt_hit = update_returning_opt(
        &conn,
        &UpdateUserReturningRow {
            id: inserted.id,
            name: "Grace Hopper".into(),
            score: 42,
        },
    )
    .unwrap();
    assert_eq!(opt_hit.as_ref().map(|u| u.name.as_str()), Some("Grace Hopper"));
    assert_eq!(opt_hit.as_ref().map(|u| u.score), Some(42));

    let opt_miss = update_returning_opt(
        &conn,
        &UpdateUserReturningRow {
            id: 999_999,
            name: "Nobody".into(),
            score: 0,
        },
    )
    .unwrap();
    assert!(opt_miss.is_none());

    // Transactional update_returning & update_returning_opt
    {
        let tx = transactional::begin(&mut conn).unwrap();
        let tx_row = transactional::tx_update_returning(
            &tx,
            &PatchUserScoreReturning {
                id: inserted.id,
                name: Some("Grace Tx"),
                bonus: 8,
            },
        )
        .unwrap();
        assert_eq!(tx_row, (inserted.id, "Grace Tx".to_string(), 50));

        let tx_none = transactional::tx_update_returning_opt(
            &tx,
            &PatchUserScoreReturning {
                id: 999_999,
                name: None,
                bonus: 1,
            },
        )
        .unwrap();
        assert!(tx_none.is_none());
        tx.commit().unwrap();
    }

    // Deletable with #[returning] + #[result] executed via fetch_optional
    let deleted = conn
        .fetch_optional(&DeleteUserReturningRow { id: inserted.id })
        .unwrap();
    assert_eq!(deleted.as_ref().map(|u| u.name.as_str()), Some("Grace Tx"));
    assert_eq!(deleted.as_ref().map(|u| u.score), Some(50));

    let deleted_again = conn
        .fetch_optional(&DeleteUserReturningRow { id: inserted.id })
        .unwrap();
    assert!(deleted_again.is_none());
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_async_sqlite_pool_update_returning_and_deletable_returning() {
    let pool = AsyncSqlitePool::open_in_memory().await.unwrap();
    pool.batch_execute(
        "CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL UNIQUE,
            active BOOLEAN NOT NULL DEFAULT 1,
            score INTEGER NOT NULL DEFAULT 0,
            deleted_at TEXT NULL
        );",
    )
    .await
    .unwrap();

    let inserted: User = pool
        .fetch(InsertUserReturningRow {
            name: "Async Ada".into(),
            email: "async.ada@example.com".into(),
            active: true,
            score: 20,
            deleted_at: None,
        })
        .await
        .unwrap();

    let updated: User = pool
        .update_returning(UpdateUserReturningRow {
            id: inserted.id,
            name: "Async Ada v2".into(),
            score: 35,
        })
        .await
        .unwrap();
    assert_eq!(updated.name, "Async Ada v2");
    assert_eq!(updated.score, 35);

    let miss_err = pool
        .update_returning(UpdateUserReturningRow {
            id: 424_242,
            name: "Missing".into(),
            score: 0,
        })
        .await
        .unwrap_err();
    assert!(matches!(miss_err, ParsqlError::NotFound));

    let opt_hit = pool
        .update_returning_opt(UpdateUserReturningRow {
            id: inserted.id,
            name: "Async Ada v3".into(),
            score: 99,
        })
        .await
        .unwrap();
    assert_eq!(opt_hit.as_ref().map(|u| u.score), Some(99));

    let opt_miss = pool
        .update_returning_opt(UpdateUserReturningRow {
            id: 424_242,
            name: "Missing".into(),
            score: 0,
        })
        .await
        .unwrap();
    assert!(opt_miss.is_none());

    let del_hit = pool
        .fetch_optional(DeleteUserReturningRow { id: inserted.id })
        .await
        .unwrap();
    assert_eq!(del_hit.as_ref().map(|u| u.name.as_str()), Some("Async Ada v3"));

    let del_miss = pool
        .fetch_optional(DeleteUserReturningRow { id: inserted.id })
        .await
        .unwrap();
    assert!(del_miss.is_none());
}

#[tokio::test]
async fn test_direct_one_step_inline_sql_in_send_async_fn() {
    fn assert_send<F: std::future::Future + Send>(_: F) {}

    #[allow(clippy::needless_lifetimes)]
    async fn probe_query<'p, P>(query: &'p P) -> ParsqlResult<(&'static str, usize)>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn SqliteToSql + 'p> + Sync,
    {
        tokio::task::yield_now().await;
        let count = query.params()?.len();
        Ok((P::SQL, count))
    }

    #[allow(clippy::needless_lifetimes)]
    async fn probe_exec<'p, C>(command: &'p C) -> ParsqlResult<(&'static str, usize)>
    where
        C: SqlCommand<Sqlite> + SqlParams<dyn SqliteToSql + 'p> + Sync,
    {
        tokio::task::yield_now().await;
        let count = command.params()?.len();
        Ok((C::SQL, count))
    }

    async fn run_one_step(user_id: i64, label: &str) -> ParsqlResult<(usize, usize, i64)> {
        let (q_sql, q_len) = probe_query(&sql_query!(
            "SELECT id, name FROM users WHERE id = :id AND name = :label" => (i64, String),
            id = user_id,
            label = label
        ))
        .await?;
        assert!(q_sql.contains("?1") && q_sql.contains("?2"));

        let (e_sql, e_len) = probe_exec(&sql_exec!(
            "UPDATE users SET name = :label WHERE id = :id",
            label = label,
            id = user_id
        ))
        .await?;
        assert!(e_sql.contains("?1") && e_sql.contains("?2"));

        let conn = setup_db();
        exec(
            &conn,
            &sql_exec!(
                "INSERT INTO users (name, email, active, score) VALUES (:name, :email, :active, :score)",
                name = label,
                email = "send.inline@example.com",
                active = true,
                score = 77i64
            ),
        )?;
        let fetched_score: i64 = fetch_scalar(
            &conn,
            &sql_query!(
                "SELECT score FROM users WHERE email = :email" => i64,
                email = "send.inline@example.com"
            ),
        )?;

        Ok((q_len, e_len, fetched_score))
    }

    let fut = run_one_step(1, "SendUser");
    assert_send(fut);
    let (q_len, e_len, score) = run_one_step(1, "SendUser").await.unwrap();
    assert_eq!((q_len, e_len, score), (2, 2, 77));
}

mod alias_models {
    use parsql_sqlite::prelude::*;

    #[derive(FromRow, Debug, Clone, PartialEq, Eq)]
    pub struct AliasUser {
        pub id: i64,
        pub name: String,
        pub email: String,
        pub role_id: i64,
    }

    #[derive(FromRow, Debug, Clone, PartialEq, Eq)]
    pub struct AliasUserWithRole {
        pub id: i64,
        pub name: String,
        pub email: String,
        pub role_id: i64,
        pub role_name: String,
    }
}

#[test]
fn test_aliased_cols_join_projection() {
    use alias_models::{AliasUser, AliasUserWithRole};

    fn sql_of<Q: SqlQuery<Sqlite>>(_: &Q) -> &'static str {
        Q::SQL
    }

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE alias_roles (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL
        );
        CREATE TABLE alias_users (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            email TEXT NOT NULL,
            role_id INTEGER NOT NULL REFERENCES alias_roles(id)
        );
        INSERT INTO alias_roles (id, name) VALUES (10, 'admin'), (20, 'viewer');
        INSERT INTO alias_users (id, name, email, role_id) VALUES
            (1, 'Ada', 'ada@example.com', 10),
            (2, 'Linus', 'linus@example.com', 20);
        ",
    )
    .unwrap();

    let query = sql_query!(
        "SELECT :cols(u.AliasUser), r.name AS role_name FROM alias_users u JOIN alias_roles r ON r.id = u.role_id WHERE r.name = :role ORDER BY u.id ASC" => AliasUserWithRole,
        role = "admin"
    );
    assert_eq!(
        sql_of(&query),
        "SELECT u.\"id\", u.\"name\", u.\"email\", u.\"role_id\", r.name AS role_name FROM alias_users u JOIN alias_roles r ON r.id = u.role_id WHERE r.name = ?1 ORDER BY u.id ASC"
    );

    let admins = conn.fetch_all(&query).unwrap();
    assert_eq!(
        admins,
        vec![AliasUserWithRole {
            id: 1,
            name: "Ada".to_string(),
            email: "ada@example.com".to_string(),
            role_id: 10,
            role_name: "admin".to_string(),
        }]
    );

    let path_query = sql_query!(
        "SELECT :cols(u.alias_models::AliasUser), r.name AS role_name FROM alias_users u JOIN alias_roles r ON r.id = u.role_id WHERE u.id = :id" => AliasUserWithRole,
        id = 2i64
    );
    assert_eq!(
        sql_of(&path_query),
        "SELECT u.\"id\", u.\"name\", u.\"email\", u.\"role_id\", r.name AS role_name FROM alias_users u JOIN alias_roles r ON r.id = u.role_id WHERE u.id = ?1"
    );
    let viewer = conn.fetch(&path_query).unwrap();
    assert_eq!(viewer.name, "Linus");
    assert_eq!(viewer.role_name, "viewer");
}

#[derive(FromRow, Debug, PartialEq, Eq)]
struct ScopedNote {
    id: i64,
    tenant_id: i64,
    title: String,
    #[column(sql_enum)]
    state: DeviceState,
}

#[derive(Insertable, SqlParams)]
#[table("scoped_notes")]
#[returning("id")]
struct NewScopedNote {
    tenant_id: i64,
    title: String,
    #[column(sql_enum)]
    state: DeviceState,
}

#[derive(Queryable, SqlParams)]
#[table("scoped_notes")]
#[result(ScopedNote)]
#[scope("tenant_id")]
#[where_clause("id = :id AND tenant_id = :tenant_id")]
struct GetScopedNote {
    id: i64,
    tenant_id: i64,
}

#[derive(Updateable, UpdateParams)]
#[table("scoped_notes")]
#[update("title, state")]
#[where_clause("id = :id AND tenant_id = :tenant_id")]
struct UpdateScopedNote {
    id: i64,
    #[scope]
    tenant_id: i64,
    title: String,
    #[column(sql_enum)]
    state: DeviceState,
}

#[derive(Deletable, SqlParams)]
#[table("scoped_notes")]
#[scope("tenant_id")]
#[where_clause("id = :id AND tenant_id = :tenant_id")]
struct DeleteScopedNote {
    id: i64,
    tenant_id: i64,
}

#[derive(Filterable)]
#[table("scoped_notes")]
#[result(ScopedNote)]
#[order_by_allowed("id", "title")]
#[default_order_by("id ASC")]
struct ScopedNoteFilter {
    #[scope]
    tenant_id: i64,
    #[filter(op = "like")]
    title: Option<String>,
    #[column(sql_enum)]
    state: Option<DeviceState>,
    #[column(sql_enum)]
    #[filter(op = "ne")]
    exclude_state: Option<DeviceState>,
    #[sort]
    sort: Option<SortSpec>,
}

#[derive(Filterable)]
#[table("scoped_notes")]
#[result(ScopedNote)]
#[scope("tenant_id")]
struct RequiredEnumScopedFilter {
    tenant_id: i64,
    #[column(sql_enum)]
    state: DeviceState,
}

#[test]
fn test_scope_and_filterable_sql_enum_end_to_end() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE scoped_notes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            tenant_id INTEGER NOT NULL,
            title TEXT NOT NULL,
            state TEXT NOT NULL
        );
        ",
    )
    .unwrap();

    let id_t1_a: i64 = conn
        .insert_returning(&NewScopedNote {
            tenant_id: 100,
            title: "Alpha".to_string(),
            state: DeviceState::Active,
        })
        .unwrap();
    let id_t1_b: i64 = conn
        .insert_returning(&NewScopedNote {
            tenant_id: 100,
            title: "Beta".to_string(),
            state: DeviceState::PendingApproval,
        })
        .unwrap();
    let id_t2_a: i64 = conn
        .insert_returning(&NewScopedNote {
            tenant_id: 200,
            title: "Gamma".to_string(),
            state: DeviceState::Active,
        })
        .unwrap();

    // Queryable with #[scope]: tenant 100 sees id_t1_a, tenant 200 cannot see id_t1_a
    let got = conn
        .fetch(&GetScopedNote {
            id: id_t1_a,
            tenant_id: 100,
        })
        .unwrap();
    assert_eq!(got.title, "Alpha");
    assert!(conn
        .fetch_optional(&GetScopedNote {
            id: id_t1_a,
            tenant_id: 200,
        })
        .unwrap()
        .is_none());

    // Filterable with #[scope] + Option<SqlEnum> + non-Option SqlEnum
    let active_t1_filter = ScopedNoteFilter {
        tenant_id: 100,
        title: None,
        state: Some(DeviceState::Active),
        exclude_state: None,
        sort: None,
    };
    let active_t1 = conn.filter(&active_t1_filter).unwrap();
    assert_eq!(active_t1.len(), 1);
    assert_eq!(active_t1[0].id, id_t1_a);
    assert_eq!(conn.count(&active_t1_filter).unwrap(), 1);
    assert!(conn.exists(&active_t1_filter).unwrap());

    // All notes for tenant 100 excluding Revoked
    let all_t1_filter = ScopedNoteFilter {
        tenant_id: 100,
        title: None,
        state: None,
        exclude_state: Some(DeviceState::Revoked),
        sort: Some(SortSpec::desc("id")),
    };
    let all_t1 = conn.filter(&all_t1_filter).unwrap();
    assert_eq!(all_t1.len(), 2);
    assert_eq!(all_t1[0].id, id_t1_b);
    assert_eq!(all_t1[1].id, id_t1_a);
    assert_eq!(conn.count(&all_t1_filter).unwrap(), 2);
    assert!(conn.exists(&all_t1_filter).unwrap());

    // Required non-Option SqlEnum + struct-level #[scope("tenant_id")]
    let req_enum_filter = RequiredEnumScopedFilter {
        tenant_id: 200,
        state: DeviceState::Active,
    };
    let t2_active = conn.filter(&req_enum_filter).unwrap();
    assert_eq!(t2_active.len(), 1);
    assert_eq!(t2_active[0].id, id_t2_a);
    assert_eq!(conn.count(&req_enum_filter).unwrap(), 1);
    assert!(conn.exists(&req_enum_filter).unwrap());

    // Filterable IN operator with #[column(sql_enum)]
    #[derive(Filterable)]
    #[table("scoped_notes")]
    #[result(ScopedNote)]
    struct EnumInFilter {
        #[scope]
        tenant_id: i64,
        #[column(sql_enum)]
        #[filter(op = "in", column = "state")]
        states: Option<Vec<DeviceState>>,
    }
    let in_filter = EnumInFilter {
        tenant_id: 100,
        states: Some(vec![DeviceState::Active, DeviceState::PendingApproval]),
    };
    let in_rows = conn.filter(&in_filter).unwrap();
    assert_eq!(in_rows.len(), 2);
    assert_eq!(conn.count(&in_filter).unwrap(), 2);

    // Updateable with #[scope]: wrong tenant updates 0 rows, right tenant updates 1 row
    let zero_upd = conn
        .update(&UpdateScopedNote {
            id: id_t1_b,
            tenant_id: 200,
            title: "Hijacked".to_string(),
            state: DeviceState::Revoked,
        })
        .unwrap();
    assert_eq!(zero_upd, 0);

    let ok_upd = conn
        .update(&UpdateScopedNote {
            id: id_t1_b,
            tenant_id: 100,
            title: "Beta Updated".to_string(),
            state: DeviceState::Revoked,
        })
        .unwrap();
    assert_eq!(ok_upd, 1);

    let revoked_t1 = conn
        .fetch(&GetScopedNote {
            id: id_t1_b,
            tenant_id: 100,
        })
        .unwrap();
    assert_eq!(revoked_t1.title, "Beta Updated");
    assert_eq!(revoked_t1.state, DeviceState::Revoked);

    // Deletable with #[scope]: wrong tenant deletes 0 rows, right tenant deletes 1 row
    let zero_del = conn
        .delete(&DeleteScopedNote {
            id: id_t1_b,
            tenant_id: 200,
        })
        .unwrap();
    assert_eq!(zero_del, 0);

    let ok_del = conn
        .delete(&DeleteScopedNote {
            id: id_t1_b,
            tenant_id: 100,
        })
        .unwrap();
    assert_eq!(ok_del, 1);
    assert_eq!(conn.count(&all_t1_filter).unwrap(), 1);
}

#[derive(FromRow, Debug, Clone, PartialEq, Eq)]
struct ReturnedUserRow {
    id: i64,
    name: String,
    score: i64,
}

#[derive(FromRow, Debug, Clone, PartialEq, Eq)]
struct ReturnedUserIdEmail {
    id: i64,
    email: String,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id, name, score")]
struct BatchInsertUserReturning {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[on_conflict("email", do_nothing)]
#[returning("id, email")]
struct InsertIgnoreUserReturning {
    name: String,
    email: String,
    active: bool,
    score: i64,
    deleted_at: Option<String>,
}

#[derive(Filterable)]
#[table("users")]
#[result(User)]
struct UserIdKeysetFilter {
    #[filter(op = "eq")]
    active: Option<bool>,
    #[keyset(column = "id", direction = "asc")]
    keyset: Option<Keyset<i64>>,
}

#[derive(Filterable)]
#[table("users")]
#[result(User)]
#[default_order_by("score DESC, id DESC")]
struct UserScoreKeysetFilter {
    #[filter(op = "eq")]
    active: Option<bool>,
    #[keyset(columns = "score, id", direction = "desc")]
    keyset: Option<Keyset<(i64, i64)>>,
}

#[test]
fn test_insert_many_returning_and_keyset_cursor_pagination() {
    let mut conn = setup_db();

    // Missing #[returning(...)] fails explicitly even on an empty slice.
    let err = conn
        .insert_many_returning::<InsertUser, ReturnedUserRow>(&[])
        .unwrap_err();
    assert!(matches!(err, ParsqlError::InvalidQuery(_)));

    // Empty slice with valid #[returning(...)] returns empty vec without hitting SQLite.
    let empty_rows: Vec<ReturnedUserRow> = conn
        .insert_many_returning(&Vec::<BatchInsertUserReturning>::new())
        .unwrap();
    assert!(empty_rows.is_empty());

    // Single-row slice via insert_many_returning decodes full FromRow struct.
    let single: Vec<ReturnedUserRow> = conn
        .insert_many_returning(&[BatchInsertUserReturning {
            name: "Alpha".into(),
            email: "alpha@example.com".into(),
            active: true,
            score: 30,
            deleted_at: None,
        }])
        .unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].name, "Alpha");
    assert_eq!(single[0].score, 30);

    // Multi-row batch insert_many_returning within a transaction.
    let inserted = {
        let tx = transactional::begin(&mut conn).unwrap();
        let batch = vec![
            BatchInsertUserReturning {
                name: "Beta".into(),
                email: "beta@example.com".into(),
                active: true,
                score: 50,
                deleted_at: None,
            },
            BatchInsertUserReturning {
                name: "Gamma".into(),
                email: "gamma@example.com".into(),
                active: true,
                score: 50,
                deleted_at: None,
            },
            BatchInsertUserReturning {
                name: "Delta".into(),
                email: "delta@example.com".into(),
                active: false,
                score: 99,
                deleted_at: None,
            },
            BatchInsertUserReturning {
                name: "Epsilon".into(),
                email: "epsilon@example.com".into(),
                active: true,
                score: 10,
                deleted_at: None,
            },
        ];
        let rows: Vec<ReturnedUserRow> =
            transactional::tx_insert_many_returning(&tx, &batch).unwrap();
        tx.commit().unwrap();
        rows
    };
    assert_eq!(inserted.len(), 4);
    assert_eq!(inserted[0].name, "Beta");
    assert_eq!(inserted[3].name, "Epsilon");

    // ON CONFLICT DO NOTHING + RETURNING returns only newly inserted rows.
    let conflict_batch = vec![
        InsertIgnoreUserReturning {
            name: "Duplicate Alpha".into(),
            email: "alpha@example.com".into(),
            active: true,
            score: 1,
            deleted_at: None,
        },
        InsertIgnoreUserReturning {
            name: "Zeta".into(),
            email: "zeta@example.com".into(),
            active: true,
            score: 20,
            deleted_at: None,
        },
    ];
    let conflict_ret: Vec<ReturnedUserIdEmail> =
        conn.insert_many_returning(&conflict_batch).unwrap();
    assert_eq!(conflict_ret.len(), 1);
    assert_eq!(conflict_ret[0].email, "zeta@example.com");

    // 1-column ASC keyset cursor pagination + count/exists ignore keyset.
    let p1_filter = UserIdKeysetFilter {
        active: Some(true),
        keyset: Some(Keyset::first(2).for_cursor_page()),
    };
    assert_eq!(conn.count(&p1_filter).unwrap(), 5);
    assert!(conn.exists(&p1_filter).unwrap());

    let p1 = CursorPage::from_fetched(conn.filter(&p1_filter).unwrap(), 2);
    assert!(p1.has_more);
    assert_eq!(p1.items.len(), 2);
    assert_eq!(
        p1.items.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
        vec!["Alpha", "Beta"]
    );

    let p2_cursor = p1.next_cursor(|u| u.id).unwrap();
    let p2_filter = UserIdKeysetFilter {
        active: Some(true),
        keyset: Some(Keyset::after(p2_cursor, 2).for_cursor_page()),
    };
    let p2 = CursorPage::from_fetched(conn.filter(&p2_filter).unwrap(), 2);
    assert!(p2.has_more);
    assert_eq!(
        p2.items.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
        vec!["Gamma", "Epsilon"]
    );

    let p3_cursor = p2.next_cursor(|u| u.id).unwrap();
    let p3_filter = UserIdKeysetFilter {
        active: Some(true),
        keyset: Some(Keyset::after(p3_cursor, 2).for_cursor_page()),
    };
    let p3 = CursorPage::from_fetched(conn.filter(&p3_filter).unwrap(), 2);
    assert!(!p3.has_more);
    assert!(p3.next_cursor(|u| u.id).is_none());
    assert_eq!(
        p3.items.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
        vec!["Zeta"]
    );

    // 2-column DESC composite keyset handles tie scores (Gamma score=50 id=3, Beta score=50 id=2).
    let none_fallback = conn
        .filter(&UserScoreKeysetFilter {
            active: Some(true),
            keyset: None,
        })
        .unwrap();
    assert_eq!(
        none_fallback
            .iter()
            .map(|u| u.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Gamma", "Beta", "Alpha", "Zeta", "Epsilon"]
    );

    // First page size 1 stops on Gamma (score=50), then tests crossing equal-score cursor to Beta (score=50).
    let s1 = CursorPage::from_fetched(
        conn.filter(&UserScoreKeysetFilter {
            active: Some(true),
            keyset: Some(Keyset::first(1).for_cursor_page()),
        })
        .unwrap(),
        1,
    );
    assert!(s1.has_more);
    assert_eq!(s1.items[0].name, "Gamma");
    let s1_cursor = s1.next_cursor(|u| (u.score, u.id));
    assert_eq!(s1_cursor, Some((50, s1.items[0].id)));

    // Next cursor at (score=50, id=gamma.id) must return Beta (also score=50, smaller id) then Alpha!
    let s2 = CursorPage::from_fetched(
        conn.filter(&UserScoreKeysetFilter {
            active: Some(true),
            keyset: Some(Keyset::after(s1_cursor.unwrap(), 2).for_cursor_page()),
        })
        .unwrap(),
        2,
    );
    assert!(s2.has_more);
    assert_eq!(
        s2.items.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
        vec!["Beta", "Alpha"]
    );
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_async_insert_many_returning() {
    let pool = AsyncSqlitePool::from_connection(setup_db());
    let rows: Vec<ReturnedUserRow> = pool
        .insert_many_returning(vec![
            BatchInsertUserReturning {
                name: "Async1".into(),
                email: "async1@example.com".into(),
                active: true,
                score: 11,
                deleted_at: None,
            },
            BatchInsertUserReturning {
                name: "Async2".into(),
                email: "async2@example.com".into(),
                active: true,
                score: 22,
                deleted_at: None,
            },
        ])
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].name, "Async1");
    assert_eq!(rows[1].score, 22);
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(String)]
#[select("email")]
#[where_clause("active = :active")]
#[order_by("id ASC")]
struct GetEmailsByActive {
    active: bool,
}

#[test]
fn test_fetch_scalars_sync_tx_and_empty() {
    let mut conn = setup_db();

    // Empty table yields Ok(vec![]) instead of NotFound.
    let empty_emails: Vec<String> = conn
        .fetch_scalars(&GetEmailsByActive { active: true })
        .unwrap();
    assert!(empty_emails.is_empty());

    conn.insert_many(&[
        InsertUser {
            name: "S1".into(),
            email: "s1@example.com".into(),
            active: true,
            score: 10,
            deleted_at: None,
        },
        InsertUser {
            name: "S2".into(),
            email: "s2@example.com".into(),
            active: false,
            score: 20,
            deleted_at: None,
        },
        InsertUser {
            name: "S3".into(),
            email: "s3@example.com".into(),
            active: true,
            score: 30,
            deleted_at: None,
        },
    ])
    .unwrap();

    let active_emails: Vec<String> = conn
        .fetch_scalars(&GetEmailsByActive { active: true })
        .unwrap();
    assert_eq!(active_emails, vec!["s1@example.com", "s3@example.com"]);

    let tx_emails = {
        let tx = transactional::begin(&mut conn).unwrap();
        let res = transactional::tx_fetch_scalars(&tx, &GetEmailsByActive { active: false })
            .unwrap();
        tx.commit().unwrap();
        res
    };
    assert_eq!(tx_emails, vec!["s2@example.com"]);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_async_fetch_scalars() {
    let pool = AsyncSqlitePool::from_connection(setup_db());
    let _: Vec<ReturnedUserRow> = pool
        .insert_many_returning(vec![
            BatchInsertUserReturning {
                name: "A".into(),
                email: "a@example.com".into(),
                active: true,
                score: 1,
                deleted_at: None,
            },
            BatchInsertUserReturning {
                name: "B".into(),
                email: "b@example.com".into(),
                active: true,
                score: 2,
                deleted_at: None,
            },
        ])
        .await
        .unwrap();

    let emails: Vec<String> = pool
        .fetch_scalars(GetEmailsByActive { active: true })
        .await
        .unwrap();
    assert_eq!(emails, vec!["a@example.com", "b@example.com"]);
}

#[derive(Debug)]
enum TxDomainErr {
    Db(ParsqlError),
    Rejected(&'static str),
}

impl From<ParsqlError> for TxDomainErr {
    fn from(err: ParsqlError) -> Self {
        Self::Db(err)
    }
}

#[test]
fn test_sqlite_with_transaction_err_commit_rollback_and_parsql_error() {
    let mut conn = setup_db();

    // 1. Commit persists writes on Ok
    let committed_id: std::result::Result<i64, TxDomainErr> =
        with_transaction_err(&mut conn, |tx| {
            let new_id: i64 = transactional::tx_insert_returning(
                tx,
                &InsertUserReturning {
                    name: "Tx Commit".into(),
                    email: "tx.commit@example.com".into(),
                    active: true,
                    score: 55,
                    deleted_at: None,
                },
            )?;
            let updated = transactional::tx_exec(
                tx,
                &sql_exec!(
                    "UPDATE users SET score = :score WHERE id = :id",
                    score = 77i64,
                    id = new_id
                ),
            )?;
            assert_eq!(updated, 1);
            Ok(new_id)
        });
    let committed_id = committed_id.unwrap();
    let score: i64 = conn
        .fetch_scalar(&sql_query!("SELECT score FROM users WHERE id = :id" => i64, id = committed_id))
        .unwrap();
    assert_eq!(score, 77);

    // 2. Domain Err rolls back writes performed inside the transaction
    let domain_res: std::result::Result<(), TxDomainErr> =
        transactional::with_transaction_err(&mut conn, |tx| {
            let _ = transactional::tx_insert(
                tx,
                &InsertUser {
                    name: "Tx Rollback".into(),
                    email: "tx.rollback@example.com".into(),
                    active: true,
                    score: 10,
                    deleted_at: None,
                },
            )?;
            Err(TxDomainErr::Rejected("business rule failed"))
        });
    assert!(matches!(
        domain_res,
        Err(TxDomainErr::Rejected("business rule failed"))
    ));
    let exists_rolled_back = conn
        .fetch_exists(&sql_query!(
            "SELECT 1 FROM users WHERE email = :email" => i64,
            email = "tx.rollback@example.com"
        ))
        .unwrap();
    assert!(!exists_rolled_back);

    // 3. ParsqlError propagates via From<ParsqlError> and rolls back prior writes
    let db_err_res: std::result::Result<(), TxDomainErr> =
        with_transaction_err(&mut conn, |tx| {
            let _ = transactional::tx_insert(
                tx,
                &InsertUser {
                    name: "Before Conflict".into(),
                    email: "tx.before.conflict@example.com".into(),
                    active: true,
                    score: 15,
                    deleted_at: None,
                },
            )?;
            // Duplicate email triggers UNIQUE constraint violation -> ParsqlError::Constraint
            let _ = transactional::tx_insert(
                tx,
                &InsertUser {
                    name: "Duplicate".into(),
                    email: "tx.commit@example.com".into(),
                    active: true,
                    score: 20,
                    deleted_at: None,
                },
            )?;
            Ok(())
        });
    assert!(matches!(
        db_err_res,
        Err(TxDomainErr::Db(ref e)) if e.is_unique_violation()
    ));
    let exists_before_conflict = conn
        .fetch_exists(&sql_query!(
            "SELECT 1 FROM users WHERE email = :email" => i64,
            email = "tx.before.conflict@example.com"
        ))
        .unwrap();
    assert!(!exists_before_conflict);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn test_async_sqlite_with_transaction_err_commit_rollback_and_parsql_error() {
    fn assert_send<F: std::future::Future + Send>(_: F) {}

    let pool = AsyncSqlitePool::open_in_memory().await.unwrap();
    pool.batch_execute(
        "CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL UNIQUE,
            active BOOLEAN NOT NULL DEFAULT 1,
            score INTEGER NOT NULL DEFAULT 0,
            deleted_at TEXT NULL
        );",
    )
    .await
    .unwrap();

    // 1. Commit persists writes on Ok
    let fut = pool.with_transaction_err::<i64, TxDomainErr, _>(|tx| {
        let new_id: i64 = transactional::tx_insert_returning(
            tx,
            &InsertUserReturning {
                name: "Async Commit".into(),
                email: "async.commit@example.com".into(),
                active: true,
                score: 88,
                deleted_at: None,
            },
        )?;
        Ok(new_id)
    });
    assert_send(fut);

    let committed_id: i64 = pool
        .with_transaction_err::<i64, TxDomainErr, _>(|tx| {
            let new_id: i64 = transactional::tx_insert_returning(
                tx,
                &InsertUserReturning {
                    name: "Async Commit".into(),
                    email: "async.commit@example.com".into(),
                    active: true,
                    score: 88,
                    deleted_at: None,
                },
            )?;
            Ok(new_id)
        })
        .await
        .unwrap();
    let score = pool
        .fetch_scalar(sql_query!("SELECT score FROM users WHERE id = :id" => i64, id = committed_id))
        .await
        .unwrap();
    assert_eq!(score, 88);

    // 2. Domain Err rolls back writes
    let domain_res: std::result::Result<(), TxDomainErr> = pool
        .with_transaction_err(|tx| {
            let _ = transactional::tx_insert(
                tx,
                &InsertUser {
                    name: "Async Rollback".into(),
                    email: "async.rollback@example.com".into(),
                    active: true,
                    score: 12,
                    deleted_at: None,
                },
            )?;
            Err(TxDomainErr::Rejected("async rule failed"))
        })
        .await;
    assert!(matches!(
        domain_res,
        Err(TxDomainErr::Rejected("async rule failed"))
    ));
    let exists_rolled_back = pool
        .fetch_exists(sql_query!(
            "SELECT 1 FROM users WHERE email = :email" => i64,
            email = "async.rollback@example.com"
        ))
        .await
        .unwrap();
    assert!(!exists_rolled_back);

    // 3. ParsqlError propagates via From<ParsqlError> and rolls back prior writes
    let db_err_res: std::result::Result<(), TxDomainErr> = pool
        .with_transaction_err(|tx| {
            let _ = transactional::tx_insert(
                tx,
                &InsertUser {
                    name: "Async Before Conflict".into(),
                    email: "async.before.conflict@example.com".into(),
                    active: true,
                    score: 33,
                    deleted_at: None,
                },
            )?;
            let _ = transactional::tx_insert(
                tx,
                &InsertUser {
                    name: "Async Dup".into(),
                    email: "async.commit@example.com".into(),
                    active: true,
                    score: 44,
                    deleted_at: None,
                },
            )?;
            Ok(())
        })
        .await;
    assert!(matches!(
        db_err_res,
        Err(TxDomainErr::Db(ref e)) if e.is_unique_violation()
    ));
    let exists_before_conflict = pool
        .fetch_exists(sql_query!(
            "SELECT 1 FROM users WHERE email = :email" => i64,
            email = "async.before.conflict@example.com"
        ))
        .await
        .unwrap();
    assert!(!exists_before_conflict);
}
