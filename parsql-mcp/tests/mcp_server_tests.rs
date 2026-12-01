//! End-to-end JSON-RPC tests for `parsql-mcp`.

use parsql_mcp::{generate_rust_code, CodegenBackend, McpServer, McpServerConfig};
use parsql_migrations::{ColumnSchema, MigrationConfig, MigrationEngine, TableSchema};
use serde_json::{json, Value};
use std::io::Cursor;

fn call_rpc(server: &McpServer, id: u64, method: &str, params: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })
    .to_string();
    let resp = server
        .handle_message(&req)
        .expect("JSON-RPC request with id must produce a response");
    serde_json::from_str(&resp).expect("valid JSON-RPC response")
}

#[test]
fn test_mcp_handshake_and_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let server = McpServer::new(McpServerConfig {
        migrations_dir: dir.path().join("migrations"),
        ..Default::default()
    });

    let init = call_rpc(&server, 1, "initialize", json!({}));
    assert_eq!(init["result"]["serverInfo"]["name"], "parsql-mcp");

    // Notification without id yields None
    assert!(server
        .handle_message(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());

    let ping = call_rpc(&server, 2, "ping", json!({}));
    assert_eq!(ping["id"], 2);

    let tools_resp = call_rpc(&server, 3, "tools/list", json!({}));
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    let tool_names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tool_names.len(), 8);
    for expected in [
        "inspect_schema",
        "migration_status",
        "migration_lint",
        "migration_create",
        "migration_dry_run",
        "migration_apply",
        "generate_parsql_code",
        "explain_query",
    ] {
        assert!(tool_names.contains(&expected), "Missing tool {expected}");
    }

    let res_resp = call_rpc(&server, 4, "resources/list", json!({}));
    let resources = res_resp["result"]["resources"].as_array().unwrap();
    let uris: Vec<&str> = resources
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert_eq!(
        uris,
        vec![
            "parsql://schema",
            "parsql://migrations/status",
            "parsql://config"
        ]
    );
}

#[test]
fn test_mcp_migration_tools_apply_guard_and_resources() {
    let temp = tempfile::tempdir().unwrap();
    let mig_dir = temp.path().join("migrations");
    std::fs::create_dir_all(&mig_dir).unwrap();
    let db_path = temp.path().join("mcp_test.db");
    let db_url = format!("sqlite:{}", db_path.display());

    // 1. Read-only-by-default server (allow_migrate = false)
    let ro_server = McpServer::new(McpServerConfig {
        migrations_dir: mig_dir.clone(),
        migration_config: MigrationConfig::default(),
        database_url: Some("postgresql://admin:supersecret@localhost:5432/app".to_string()),
        active_profile: Some("prod".to_string()),
        allow_migrate: false,
        ..Default::default()
    });

    // migration_create creates files and returns lint report
    let created = call_rpc(
        &ro_server,
        10,
        "tools/call",
        json!({
            "name": "migration_create",
            "arguments": {
                "name": "create_books",
                "up_sql": "CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT NOT NULL);",
                "down_sql": "DROP TABLE IF EXISTS books;",
                "dialect": "sqlite"
            }
        }),
    );
    assert_eq!(created["result"]["isError"], false);

    // migration_lint inline catches DROP TABLE
    let lint_inline = call_rpc(
        &ro_server,
        11,
        "tools/call",
        json!({
            "name": "migration_lint",
            "arguments": {
                "sql": "DROP TABLE books;",
                "dialect": "postgres"
            }
        }),
    );
    let lint_text = lint_inline["result"]["content"][0]["text"].as_str().unwrap();
    assert!(lint_text.contains("DDL001"));

    // migration_apply MUST fail when allow_migrate = false
    let denied = call_rpc(
        &ro_server,
        12,
        "tools/call",
        json!({
            "name": "migration_apply",
            "arguments": {}
        }),
    );
    assert_eq!(denied["result"]["isError"], true);
    assert!(!db_path.exists());

    // parsql://config masks password
    let cfg_res = call_rpc(
        &ro_server,
        13,
        "resources/read",
        json!({ "uri": "parsql://config" }),
    );
    let cfg_text = cfg_res["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(!cfg_text.contains("supersecret"));
    assert!(cfg_text.contains("admin:***@localhost:5432/app"));

    // 2. Opt-in server (allow_migrate = true) targeting SQLite
    let rw_server = McpServer::new(McpServerConfig {
        migrations_dir: mig_dir.clone(),
        migration_config: MigrationConfig::default(),
        database_url: Some(db_url.clone()),
        active_profile: Some("dev".to_string()),
        allow_migrate: true,
        ..Default::default()
    });

    // Dry run does not create DB file
    let dry = call_rpc(
        &rw_server,
        20,
        "tools/call",
        json!({
            "name": "migration_dry_run",
            "arguments": {}
        }),
    );
    assert_eq!(dry["result"]["isError"], false);
    assert!(!db_path.exists());

    // Apply succeeds now
    let applied = call_rpc(
        &rw_server,
        21,
        "tools/call",
        json!({
            "name": "migration_apply",
            "arguments": {}
        }),
    );
    assert_eq!(applied["result"]["isError"], false);
    assert!(db_path.exists());

    // inspect_schema sees books
    let schema = call_rpc(
        &rw_server,
        22,
        "tools/call",
        json!({
            "name": "inspect_schema",
            "arguments": { "table": "books" }
        }),
    );
    assert_eq!(schema["result"]["isError"], false);
    let schema_text = schema["result"]["content"][0]["text"].as_str().unwrap();
    assert!(schema_text.contains("\"name\": \"books\""));

    // migration_status works via both tool and resource
    let status = call_rpc(
        &rw_server,
        23,
        "tools/call",
        json!({ "name": "migration_status", "arguments": {} }),
    );
    assert_eq!(status["result"]["isError"], false);
    let status_res = call_rpc(
        &rw_server,
        24,
        "resources/read",
        json!({ "uri": "parsql://migrations/status" }),
    );
    assert!(status_res["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("create_books"));

    // generate_parsql_code emits v0.6.0 Rust derives
    let codegen = call_rpc(
        &rw_server,
        25,
        "tools/call",
        json!({
            "name": "generate_parsql_code",
            "arguments": { "table": "books", "backend": "sqlite" }
        }),
    );
    assert_eq!(codegen["result"]["isError"], false);
    let code_json: Value =
        serde_json::from_str(codegen["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let code = code_json["code"].as_str().unwrap();
    assert!(code.contains("use parsql::sqlite::prelude::*;"));
    assert!(code.contains("pub struct Book"));
    assert!(code.contains("#[derive(Filterable"));

    // explain_query succeeds on SELECT and blocks DROP / DELETE / stacked queries
    let exp_ok = call_rpc(
        &rw_server,
        26,
        "tools/call",
        json!({
            "name": "explain_query",
            "arguments": { "sql": "SELECT id, title FROM books WHERE id = 1;" }
        }),
    );
    assert_eq!(exp_ok["result"]["isError"], false);

    for dangerous in [
        "DROP TABLE books",
        "DELETE FROM books",
        "SELECT 1; DROP TABLE books",
        "INSERT INTO books (title) VALUES ('x')",
    ] {
        let exp_bad = call_rpc(
            &rw_server,
            27,
            "tools/call",
            json!({
                "name": "explain_query",
                "arguments": { "sql": dangerous }
            }),
        );
        assert_eq!(
            exp_bad["result"]["isError"], true,
            "Dangerous SQL should be rejected: {dangerous}"
        );
    }

    // Verify stdio loop via run_io
    let engine = MigrationEngine::new(&mig_dir, MigrationConfig::default());
    assert_eq!(engine.load_migrations().unwrap().len(), 1);
    let input = Cursor::new(b"{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"ping\"}\n");
    let mut output = Vec::new();
    rw_server.run_io(input, &mut output).unwrap();
    let line = String::from_utf8(output).unwrap();
    assert!(line.contains("\"id\":99"));
}

#[test]
fn test_codegen_scramdb_emits_vector_hint() {
    let table = TableSchema {
        schema: "public".to_string(),
        name: "embeddings".to_string(),
        columns: vec![
            ColumnSchema {
                name: "id".to_string(),
                data_type: "bigint".to_string(),
                nullable: false,
                default_value: Some("nextval('embeddings_id_seq'::regclass)".to_string()),
                is_primary_key: true,
            },
            ColumnSchema {
                name: "title".to_string(),
                data_type: "text".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            },
            ColumnSchema {
                name: "embedding".to_string(),
                data_type: "USER-DEFINED".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            },
        ],
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    };

    let code = generate_rust_code(&table, CodegenBackend::ScramDb);
    assert!(code.contains("use parsql::scramdb::prelude::*;"));
    assert!(code.contains("VectorSearchQuery"));
    assert!(code.contains("pub struct InsertEmbedding"));
}

#[test]
fn test_mcp_hardening_url_override_analyze_replace_and_codegen_types() {
    let temp = tempfile::tempdir().unwrap();
    let mig_dir = temp.path().join("migrations");
    std::fs::create_dir_all(&mig_dir).unwrap();
    let db_path = temp.path().join("hardened.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);")
        .unwrap();
    drop(conn);

    let sqlite_slash_url = format!("sqlite://{}", db_path.display());

    // 1. database_url override blocked by default
    let locked_server = McpServer::new(McpServerConfig {
        migrations_dir: mig_dir.clone(),
        database_url: Some(sqlite_slash_url.clone()),
        ..Default::default()
    });

    let override_denied = call_rpc(
        &locked_server,
        101,
        "tools/call",
        json!({
            "name": "inspect_schema",
            "arguments": { "database_url": format!("sqlite:{}", db_path.display()) }
        }),
    );
    assert_eq!(override_denied["result"]["isError"], true);
    let override_err = override_denied["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(override_err.contains("allow-url-override"), "got: {override_err}");

    // 2. analyze: true blocked by default
    let analyze_denied = call_rpc(
        &locked_server,
        102,
        "tools/call",
        json!({
            "name": "explain_query",
            "arguments": {
                "sql": "SELECT id, name FROM items",
                "analyze": true
            }
        }),
    );
    assert_eq!(analyze_denied["result"]["isError"], true);
    let analyze_err = analyze_denied["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(analyze_err.contains("allow-analyze"), "got: {analyze_err}");

    // 3. sqlite:// prefix stripping + SELECT REPLACE(...) allowed in explain_query
    let explain_replace_ok = call_rpc(
        &locked_server,
        103,
        "tools/call",
        json!({
            "name": "explain_query",
            "arguments": {
                "sql": "SELECT REPLACE(name, 'a', 'b') FROM items WHERE id = 1"
            }
        }),
    );
    assert_eq!(
        explain_replace_ok["result"]["isError"], false,
        "unexpected error: {explain_replace_ok}"
    );

    // 4. REPLACE INTO still rejected
    let replace_into_denied = call_rpc(
        &locked_server,
        104,
        "tools/call",
        json!({
            "name": "explain_query",
            "arguments": {
                "sql": "WITH x AS (SELECT 1) REPLACE INTO items (id, name) VALUES (1, 'a')"
            }
        }),
    );
    assert_eq!(replace_into_denied["result"]["isError"], true);

    // 5. allow_url_override = true permits per-call override
    let override_server = McpServer::new(McpServerConfig {
        migrations_dir: mig_dir,
        allow_url_override: true,
        ..Default::default()
    });
    let override_ok = call_rpc(
        &override_server,
        105,
        "tools/call",
        json!({
            "name": "inspect_schema",
            "arguments": { "database_url": sqlite_slash_url }
        }),
    );
    assert_eq!(override_ok["result"]["isError"], false);

    // 6. Codegen maps Postgres REAL / FLOAT4 to f32 and sanitizes reserved keywords
    let table = TableSchema {
        schema: "public".to_string(),
        name: "metrics".to_string(),
        columns: vec![
            ColumnSchema {
                name: "id".to_string(),
                data_type: "bigint".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: true,
            },
            ColumnSchema {
                name: "ratio".to_string(),
                data_type: "real".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            },
            ColumnSchema {
                name: "score".to_string(),
                data_type: "float4".to_string(),
                nullable: true,
                default_value: None,
                is_primary_key: false,
            },
            ColumnSchema {
                name: "async".to_string(),
                data_type: "text".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            },
            ColumnSchema {
                name: "yield".to_string(),
                data_type: "text".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            },
            ColumnSchema {
                name: "self".to_string(),
                data_type: "text".to_string(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            },
        ],
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    };
    let pg_code = generate_rust_code(&table, CodegenBackend::TokioPostgres);
    assert!(pg_code.contains("pub ratio: f32,"), "got:\n{pg_code}");
    assert!(pg_code.contains("pub score: Option<f32>,"), "got:\n{pg_code}");
    assert!(pg_code.contains("pub r#async: String,"), "got:\n{pg_code}");
    assert!(pg_code.contains("pub r#yield: String,"), "got:\n{pg_code}");
    assert!(pg_code.contains("pub self_: String,"), "got:\n{pg_code}");
}
