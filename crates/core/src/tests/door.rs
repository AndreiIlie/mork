use super::*;
use crate::decide::Intent;
use crate::door::policy::{ALLOWED, Resolved, resolve};
use crate::door::target::check_file;
use mork_types::door::{FILE_GET_MAX, Op, OpError};
use mork_types::door_call::{DoorCall, Phase, Verdict};
use mork_types::door_config::TargetsFile;
use mork_types::door_plan::{Plan, Route, Session};
use mork_types::work::ActionFailure;

fn targets() -> TargetsFile {
    let f: TargetsFile = serde_json::from_value(json!({
        "version": 2,
        "access": "/config/access.toml",
        "targets": {
            "app": {
                "description": "Invented target with every service",
                "transport": "ssh",
                "ssh": { "alias": "box-one" },
                "misc": true,
                "sql": {
                    "login": { "section": "shop_ro" },
                    "database": "shop",
                    "schema_hint": "use docs/schema.md"
                },
                "mongo": {
                    "login": { "section": "catalog_ro" },
                    "database": "catalog",
                    "auth_database": "admin"
                },
                "http": {
                    "client": { "section": "api_client" },
                    "origin": "https://api.example.invalid:443",
                    "scope": "read",
                    "endpoints": {
                        "order": { "path": "/v1/orders/{id}" },
                        "pair": { "path": "/v1/{first}/{second}" },
                        "health": { "path": "/health" }
                    }
                },
                "file": {
                    "roots": { "logs": "/srv/logs" },
                    "logs": { "app": "/srv/logs/app.log" }
                },
                "sh": {
                    "inspect": {
                        "argv": [
                            "/usr/bin/inspect",
                            "--item", "{item}",
                            "--count", "{count}",
                            "--day", "{day}",
                            "--file", "{file}",
                            "--note", "{note}"
                        ],
                        "args": {
                            "item": "word",
                            "count": "u64",
                            "day": "date",
                            "file": "path",
                            "note": "text"
                        }
                    }
                }
            },
            "ro_uncapped": {
                "description": "Invented replica without row cap",
                "transport": "ssh",
                "ssh": { "alias": "box-ro" },
                "sql": { "login": { "section": "shop_ro" }, "database": "shop", "read_only": true, "timeout_ms": 60000 }
            },
            "ro_capped": {
                "description": "Invented replica with row cap above default",
                "transport": "ssh",
                "ssh": { "alias": "box-ro" },
                "limits": { "max_rows": 500 },
                "sql": { "login": { "section": "shop_ro" }, "database": "shop", "read_only": true }
            },
            "rw_high_cap": {
                "description": "Invented primary capped at default",
                "transport": "ssh",
                "ssh": { "alias": "box-rw" },
                "limits": { "max_rows": 500 },
                "sql": { "login": { "section": "shop_ro" }, "database": "shop" }
            },
            "meta_info": {
                "description": "Invented target pointing at information_schema",
                "transport": "ssh",
                "ssh": { "alias": "box-meta" },
                "sql": { "login": { "section": "shop_ro" }, "database": "INFORMATION_SCHEMA" }
            },
            "meta_sys": {
                "description": "Invented target pointing at sys",
                "transport": "ssh",
                "ssh": { "alias": "box-meta" },
                "sql": { "login": { "section": "shop_ro" }, "database": "SyS" }
            },
            "bare": {
                "description": "Invented local target with no services",
                "transport": "local"
            }
        }
    }))
    .unwrap();
    check_file(&f).unwrap();
    f
}

fn call_op(f: &TargetsFile, target: &str, op: &str, params: Value) -> Result<Resolved, String> {
    let parsed = Op::parse(op, &params).map_err(|e| format!("{e:?}"))?;
    resolve(f, target, &parsed)
}

fn sql_plan(f: &TargetsFile, target: &str, query: &str) -> Result<(String, mork_types::door_plan::Bounds), String> {
    let r = call_op(f, target, "sql.select", json!({ "query": query }))?;
    assert_eq!(r.verdict.verdict, ALLOWED, "{query}");
    let Plan::Sql { query, .. } = r.envelope.plan else { panic!("expected sql plan") };
    Ok((query, r.envelope.bounds))
}

fn assert_sql_ok(f: &TargetsFile, target: &str, query: &str) -> String {
    sql_plan(f, target, query).unwrap_or_else(|e| panic!("expected ok for `{query}`: {e}")).0
}

fn assert_sql_err(f: &TargetsFile, target: &str, query: &str) -> String {
    sql_plan(f, target, query).expect_err(&format!("expected refusal for `{query}`"))
}

fn mongo_call(f: &TargetsFile, params: Value) -> Result<Resolved, String> {
    call_op(f, "app", "mongo.find", params)
}

fn http_path(f: &TargetsFile, endpoint: &str, params: Value) -> Result<(String, String), String> {
    let r = call_op(f, "app", "http.get", json!({ "endpoint": endpoint, "params": params }))?;
    assert_eq!(r.verdict.verdict, ALLOWED);
    let Plan::Http { origin, path, .. } = r.envelope.plan else { panic!("expected http plan") };
    Ok((origin, path))
}

fn sh_argv(f: &TargetsFile, command: &str, args: Value) -> Result<Vec<String>, String> {
    let r = call_op(f, "app", "sh.run", json!({ "command": command, "args": args }))?;
    assert_eq!(r.verdict.verdict, ALLOWED);
    let Plan::Run { argv } = r.envelope.plan else { panic!("expected run plan") };
    Ok(argv)
}

fn sh_args(override_key: &str, value: Value) -> Value {
    let mut args = json!({
        "item": "order_1.a@b:c-d",
        "count": "42",
        "day": "2026-01-02",
        "file": "sub/report.csv",
        "note": "hello world"
    });
    args.as_object_mut().unwrap().insert(override_key.into(), value);
    args
}

fn door_call(from: &str, target: &str, op: &str, params: Value, turn: &str, nonce: &str) -> Box<DoorCall> {
    let parsed = Op::parse(op, &params).unwrap();
    let r = resolve(&targets(), target, &parsed).unwrap();
    Box::new(DoorCall {
        from: Sender::Agent(from.into()),
        place: CARD.into(),
        card: Some(CARD.into()),
        job: None,
        turn: Some(turn.into()),
        target: target.into(),
        op: op.into(),
        params: mork_types::door::canonical(&parsed.params()),
        plan: mork_types::door::canonical(&serde_json::to_value(&r.envelope).unwrap()),
        nonce: nonce.into(),
    })
}

fn start_door(e: &mut Engine, id: &ActionId, plan: &str, verdict: &Verdict) {
    let prepared = Some(json!({ "plan": plan, "verdict": verdict }));
    e.send(Event::ActionStarted { id: id.clone(), prepared });
    assert_eq!(e.state.actions[id.as_str()].status, ActionStatus::Started);
}

fn ask_door(
    e: &mut Engine,
    from: &str,
    target: &str,
    op: &str,
    params: Value,
    turn: &str,
    nonce: &str,
) -> (Value, Vec<Intent>, String, Verdict) {
    let parsed = Op::parse(op, &params).unwrap();
    let validator = resolve(&targets(), target, &parsed).unwrap().verdict;
    let call = door_call(from, target, op, params, turn, nonce);
    let plan = call.plan.clone();
    let d = e.send(Event::DoorAsked { call, validator: validator.clone(), stopped: vec![], door: None });
    (d.answer.unwrap().unwrap(), d.intents, plan, validator)
}

#[test]
fn non_read_sql_statements_are_refused_in_any_case_spacing_or_comment() {
    let f = targets();
    for verb in [
        "INSERT INTO items VALUES (1)",
        "UPDATE items SET n = 1",
        "DELETE FROM items",
        "REPLACE INTO items VALUES (1)",
        "CREATE TABLE t2 (id INT)",
        "ALTER TABLE items ADD c INT",
        "DROP TABLE items",
        "TRUNCATE TABLE items",
        "RENAME TABLE items TO old_items",
        "GRANT SELECT ON shop.items TO u",
        "REVOKE SELECT ON shop.items FROM u",
        "SET @x = 1",
        "LOCK TABLES items WRITE",
        "UNLOCK TABLES",
        "CALL run_job()",
        "DO 1",
        "LOAD DATA INFILE '/tmp/x' INTO TABLE items",
        "HANDLER items OPEN",
        "PREPARE s FROM 'SELECT 1'",
        "EXECUTE s",
        "DEALLOCATE PREPARE s",
        "BEGIN",
        "START TRANSACTION",
        "COMMIT",
        "ROLLBACK",
        "FLUSH TABLES",
        "RESET MASTER",
        "PURGE BINARY LOGS BEFORE '2026-01-01'",
        "KILL 1",
        "ANALYZE TABLE items",
        "OPTIMIZE TABLE items",
        "REPAIR TABLE items",
        "CHECK TABLE items",
        "USE other_db",
    ] {
        assert_sql_err(&f, "app", verb);
        assert_sql_err(&f, "app", &format!("  /* lead */\t{}\n", verb.to_ascii_lowercase()));
        assert_sql_err(&f, "app", &format!("-- lead\n{verb}"));
        assert_sql_err(&f, "app", &format!("# lead\n{verb}"));
    }

    for ok in [
        "SELECT 1",
        "  /* lead */\tsElEcT 1\n",
        "-- lead\nSELECT 1",
        "# lead\nTABLE items",
        "VALUES ROW(1)",
        "WITH c AS (SELECT 1) SELECT * FROM c",
        "SHOW TABLES",
        "DESCRIBE items",
        "DESC items",
        "EXPLAIN SELECT 1",
    ] {
        assert_sql_ok(&f, "app", ok);
    }
}

#[test]
fn writes_second_statements_executable_comments_into_and_locks_inside_reads_are_refused() {
    let f = targets();
    let cases = [
        ("SELECT 1; SELECT 2", "SELECT 1;"),
        ("SELECT 1; DROP TABLE items", "SELECT ';'"),
        ("SELECT /*! INSERT INTO items VALUES (1) */", "SELECT /*! 1 */"),
        ("SELECT 1 /*! ; SELECT 2 */", "SELECT /*! 1 -- closed\n */"),
        ("SELECT /*M! DELETE FROM items */ 1", "SELECT /*M! 1 */"),
        ("SELECT 1 /*M! ; DROP TABLE items */", "SELECT /*M! 1 # closed\n */"),
        ("SELECT 1 /*M! FOR UPDATE */", "SELECT 1 FROM items /*M! WHERE id = 1 */"),
        ("SELECT 1 /*M! INTO @x */", "SELECT 1 FROM items"),
        ("SELECT /*!50000 1 */", "SELECT /*! 1 */"),
        ("SELECT /*M!100500 1 */", "SELECT /*M! 1 */"),
        ("SELECT /*! 1 /* nested */ */", "SELECT /* nested */ 1"),
        ("SELECT /*! 1 /*/", "SELECT 1"),
        ("SELECT /*! 1 -- unclosed */", "SELECT /*! 1 -- closed\n */"),
        ("SELECT /*! 1 # unclosed */", "SELECT /*! 1 # closed\n */"),
        ("SELECT /*! /*! 1 */ */", "SELECT /*! 1 */"),
        ("SELECT /*! 1 --\u{1}\n */", "SELECT /*! 1 --\t\n */"),
        ("SELECT /*! 1 # a\0b\n */", "SELECT /*! 1 # a\tb\r\n */"),
        ("SELECT /*M! 1 -- a\0b\n */", "SELECT /*M! 1 -- a b\n */"),
        ("WITH c AS (DELETE FROM items) SELECT * FROM c", "WITH c AS (SELECT 1 FROM items) SELECT * FROM c"),
        ("WITH c AS (INSERT INTO items VALUES (1)) SELECT * FROM c", "SELECT INSERT('abc', 1, 1, 'x')"),
        ("SELECT (UPDATE items SET n = 1)", "SELECT items.update FROM items"),
        ("SELECT 1 FROM (REPLACE INTO items VALUES (1)) s", "SELECT REPLACE('abc', 'a', 'b')"),
        ("SELECT 1 INTO @x", "SELECT items.into FROM items"),
        ("SELECT 1 INTO OUTFILE '/tmp/out'", "SELECT 'INTO OUTFILE'"),
        ("SELECT 1 INTO DUMPFILE '/tmp/out'", "SELECT 'INTO DUMPFILE'"),
        ("SELECT id FROM items FOR UPDATE", "EXPLAIN SELECT id FROM items FOR UPDATE"),
        ("SELECT id FROM items FOR SHARE", "EXPLAIN SELECT id FROM items FOR SHARE"),
        ("SELECT id FROM items LOCK IN SHARE MODE", "SELECT 'LOCK IN SHARE MODE'"),
        ("EXPLAIN ANALYZE SELECT id FROM items FOR UPDATE", "EXPLAIN FORMAT=JSON SELECT id FROM items FOR UPDATE"),
        ("EXPLAIN ANALYZE SELECT id FROM items FOR SHARE", "EXPLAIN ANALYZE SELECT id FROM items"),
        ("EXPLAIN ANALYZE SELECT id FROM items LOCK IN SHARE MODE", "EXPLAIN SELECT id FROM items"),
        ("EXPLAIN INSERT INTO items VALUES (1)", "EXPLAIN SELECT 1"),
        ("EXPLAIN INSERT items VALUES (1)", "EXPLAIN SELECT 1"),
        ("EXPLAIN UPDATE items SET n = 1", "EXPLAIN SELECT 1"),
        ("EXPLAIN DELETE FROM items", "EXPLAIN SELECT 1"),
        ("EXPLAIN REPLACE INTO items VALUES (1)", "EXPLAIN SELECT 1"),
        ("EXPLAIN REPLACE items VALUES (1)", "EXPLAIN SELECT 1"),
        ("select id from items for update", "explain select id from items for update"),
        ("select id from items for share", "explain select id from items for share"),
        ("select id from items lock in share mode", "select 'lock in share mode'"),
        ("select 1 into @x", "select items.into from items"),
        ("explain delete from items", "explain select 1"),
        ("EXPLAIN analyze SELECT id FROM items FOR UPDATE", "EXPLAIN FORMAT=JSON SELECT id FROM items FOR UPDATE"),
        ("EXPLAIN ANALYZE INSERT INTO items VALUES (1)", "EXPLAIN ANALYZE SELECT 1"),
        ("EXPLAIN ANALYZE UPDATE items SET n = 1", "EXPLAIN ANALYZE SELECT 1"),
        ("EXPLAIN ANALYZE DELETE FROM items", "EXPLAIN ANALYZE SELECT 1"),
        ("EXPLAIN ANALYZE REPLACE INTO items VALUES (1)", "EXPLAIN ANALYZE SELECT 1"),
    ];
    for (bad, good) in cases {
        assert_sql_err(&f, "app", bad);
        assert_sql_ok(&f, "app", good);
    }
}

#[test]
fn ordinary_sql_reads_keep_literals_and_normalize_comments_and_spacing() {
    let f = targets();
    let normalized = assert_sql_ok(
        &f,
        "app",
        "SELECT /* drop me */ 'delete  update insert replace into for update information_schema',\n\
         \t\"a\"\"b\", `delete`, `a``b`, items.delete, items.update, INSERT('abc', 1, 1, 'x'),\n\
         REPLACE('abc', 'a', 'b') -- line comment\n\
         FROM   items\n\
         WHERE  name = 'O''Neil' AND note = 'it\\'s' # hash comment\n;",
    );
    assert_eq!(
        normalized,
        "SELECT 'delete  update insert replace into for update information_schema', \"a\"\"b\", `delete`, `a``b`, \
         items.delete, items.update, INSERT('abc', 1, 1, 'x'), REPLACE('abc', 'a', 'b') FROM items WHERE name = 'O''Neil' \
         AND note = 'it\\'s'"
    );
    assert_sql_ok(&f, "app", "SELECT /* delete update */ 'sys.version'");
    assert_eq!(assert_sql_ok(&f, "app", "SELECT 'a;b', `c;d`"), "SELECT 'a;b', `c;d`");
    for bad in ["SELECT 'unclosed", "SELECT `unclosed", "SELECT /* unclosed", "SELECT \\q", "SELECT '\0'"] {
        assert_sql_err(&f, "app", bad);
    }
    assert_sql_err(&f, "app", &format!("SELECT '{}'", "a".repeat(16 * 1024)));
}

#[test]
fn sql_limit_lowers_outer_caps_preserves_inner_limits_and_honors_read_only_targets() {
    let f = targets();
    for (target, query, expected, max_items) in [
        ("app", "SELECT id FROM items LIMIT 100000", "SELECT id FROM items LIMIT 101", 100),
        ("app", "SELECT id FROM items LIMIT 101", "SELECT id FROM items LIMIT 101", 100),
        ("app", "SELECT id FROM items LIMIT 50", "SELECT id FROM items LIMIT 50", 100),
        ("app", "SELECT id FROM items LIMIT 10, 100000", "SELECT id FROM items LIMIT 10, 101", 100),
        ("app", "SELECT id FROM items LIMIT 100000 OFFSET 10", "SELECT id FROM items LIMIT 101 OFFSET 10", 100),
        ("app", "SELECT id FROM items", "SELECT id FROM items", 100),
        (
            "app",
            "SELECT * FROM (SELECT id FROM items LIMIT 500) s LIMIT 200",
            "SELECT * FROM (SELECT id FROM items LIMIT 500) s LIMIT 101",
            100,
        ),
        (
            "app",
            "WITH c AS (SELECT id FROM items LIMIT 500) SELECT * FROM c LIMIT 200",
            "WITH c AS (SELECT id FROM items LIMIT 500) SELECT * FROM c LIMIT 101",
            100,
        ),
        (
            "app",
            "(SELECT id FROM items LIMIT 500) UNION (SELECT id FROM other LIMIT 500)",
            "((SELECT id FROM items LIMIT 500) UNION (SELECT id FROM other LIMIT 500)) LIMIT 101",
            100,
        ),
        (
            "app",
            "WITH c AS (SELECT id FROM items LIMIT 500) (SELECT * FROM c LIMIT 500)",
            "WITH c AS (SELECT id FROM items LIMIT 500) (SELECT * FROM c LIMIT 101)",
            100,
        ),
        (
            "app",
            "WITH c AS (SELECT id FROM items LIMIT 500) (SELECT * FROM c LIMIT 500) UNION (SELECT 1)",
            "(WITH c AS (SELECT id FROM items LIMIT 500) (SELECT * FROM c LIMIT 500) UNION (SELECT 1)) LIMIT 101",
            100,
        ),
        ("ro_uncapped", "SELECT id FROM items LIMIT 100000", "SELECT id FROM items LIMIT 100000", u64::MAX),
        ("ro_capped", "SELECT id FROM items LIMIT 100000", "SELECT id FROM items LIMIT 501", 500),
        ("rw_high_cap", "SELECT id FROM items LIMIT 100000", "SELECT id FROM items LIMIT 101", 100),
    ] {
        let (got, bounds) = sql_plan(&f, target, query).unwrap();
        assert_eq!(got, expected, "{target}: {query}");
        assert_eq!(bounds.max_items, max_items, "{target}: {query}");
    }
    assert_sql_err(&f, "app", "SELECT id FROM items LIMIT 200 /*M! , */ 10");
}

#[test]
fn optimizer_hints_cannot_raise_timeout_row_cap_or_session_mode() {
    let f = targets();
    for bad in [
        "SELECT /*+ MAX_EXECUTION_TIME(0) */ 1",
        "SELECT /*+ max_execution_time(0) */ 1",
        "SELECT /*+ MAX_EXECUTION_TIME(30001) */ 1",
        "SELECT /*+ MAX_EXECUTION_TIME(1e5) */ 1",
        "SELECT /*+ MAX_EXECUTION_TIME(1.0) */ 1",
        "SELECT /*+ MAX_EXECUTION_TIME() */ 1",
        "SELECT /*+ SET_VAR(sql_mode='') */ 1",
        "SELECT /*+ set_var(sql_mode='') */ 1",
        "SELECT /*+ SET_VAR(sql_select_limit=10000) */ 1",
        "SELECT /*+ SET_VAR(transaction_read_only=0) */ 1",
        "SELECT /*+ SET_VAR(tx_read_only=0) */ 1",
        "SELECT /*+ SET_VAR(max_execution_time=0) */ 1",
        "SELECT /*+ SET_VAR(`max_execution_time`=0) */ 1",
        "SELECT /*+ SET_VAR(`SQL_MODE`='') */ 1",
        "SELECT 1 /*+ MAX_EXECUTION_TIME(100) */",
        "SELECT t.select /*+ BKA(t) */ 1 FROM items t",
        "SELECT /*+ BKA(t) -- c */ 1",
        "SELECT /*+ BKA(t) # c */ 1",
        "SELECT /*+ 'a\\b' */ 1",
        "SELECT /*+ 'unclosed */ 1",
    ] {
        assert_sql_err(&f, "app", bad);
    }
    for ok in [
        "SELECT /*+ MAX_EXECUTION_TIME(1000) */ 1",
        "SELECT /*+ MAX_EXECUTION_TIME(30000) */ 1",
        "SELECT /*+ BKA(items) */ 1",
        "SELECT /*+ SET_VAR(sort_buffer_size=1024) */ 1",
        "EXPLAIN SELECT /*+ MAX_EXECUTION_TIME(1000) */ 1",
        "SELECT /*+\n  MAX_EXECUTION_TIME(1000)\n  NO_INDEX_MERGE(items)\n*/ 1 FROM items",
        "EXPLAIN FORMAT=JSON SELECT /*+ MAX_EXECUTION_TIME(1000) */ 1",
        "WITH c AS (SELECT /*+ MAX_EXECUTION_TIME(500) */ 1) SELECT /*+ MAX_EXECUTION_TIME(500) */ * FROM c",
        "SELECT 1 UNION ALL SELECT /*+ MAX_EXECUTION_TIME(500) */ 2",
        "(SELECT /*+ MAX_EXECUTION_TIME(500) */ 1)",
    ] {
        assert_sql_ok(&f, "app", ok);
    }
    let (_, ro_bounds) = sql_plan(&f, "ro_uncapped", "SELECT /*+ MAX_EXECUTION_TIME(60000) */ 1").unwrap();
    assert_eq!(ro_bounds.timeout_ms, 60_000);
    assert_sql_err(&f, "ro_uncapped", "SELECT /*+ MAX_EXECUTION_TIME(60001) */ 1");
}

#[test]
fn information_schema_and_sys_are_refused_as_target_qualified_or_shown_schemas() {
    let f = targets();
    for target in ["meta_info", "meta_sys"] {
        assert!(assert_sql_err(&f, target, "SELECT 1").contains("information_schema or the sys schema"));
    }
    for bad in [
        "SELECT * FROM information_schema.tables",
        "SELECT * FROM `INFORMATION_SCHEMA`.`TABLES`",
        "SELECT * FROM information_schema . tables",
        "SHOW TABLES FROM information_schema",
        "SHOW TABLES IN information_schema",
        "SELECT * FROM sys.version",
        "SELECT * FROM `SYS` . `version`",
        "SHOW TABLES FROM sys",
        "SHOW TABLES IN sys",
        "SHOW /* c */ TABLES FROM /* c */ sys",
        "WITH c AS (SELECT * FROM sys.version) SELECT * FROM c",
        "EXPLAIN ANALYZE FOR DATABASE sys SELECT * FROM version",
        "EXPLAIN FOR SCHEMA sys SELECT * FROM version",
        "explain format=json for schema `SYS` select * from version",
        "DESCRIBE FOR DATABASE 'sys' SELECT * FROM version",
        "EXPLAIN FOR DATABASE information_schema SELECT * FROM tables",
        "EXPLAIN FOR SCHEMA \"information_schema\" SELECT * FROM tables",
    ] {
        let err = assert_sql_err(&f, "app", bad);
        assert!(err.contains("use docs/schema.md"), "{bad}: {err}");
    }
    for ok in [
        "SELECT sys FROM items",
        "SELECT items.sys FROM items",
        "SELECT shop.sys.id FROM shop.sys",
        "SELECT 1 AS sys",
        "SELECT `sys` FROM shop.items",
        "SELECT 'information_schema', 'sys.version'",
        "SELECT 1 FROM items /* information_schema sys.version */",
        "SHOW TABLES FROM shop",
        "EXPLAIN ANALYZE FOR DATABASE shop SELECT * FROM version",
        "EXPLAIN FOR SCHEMA 'shop' SELECT sys FROM items",
    ] {
        assert_sql_ok(&f, "app", ok);
    }
}

#[test]
fn explaining_another_connection_is_refused_and_a_column_named_connection_is_not() {
    let f = targets();
    for bad in [
        "EXPLAIN FOR CONNECTION 5",
        "explain format=json for connection 5",
        "EXPLAIN FORMAT=`JSON` FOR CONNECTION 5",
        "DESCRIBE FORMAT=`JSON` FOR CONNECTION 5",
        "DESC FORMAT=`TRADITIONAL` FOR CONNECTION 5",
        "EXPLAIN FORMAT=`TREE` FOR CONNECTION 5",
        "DESCRIBE FOR CONNECTION 5",
        "DESC /*! FOR */ CONNECTION 5",
    ] {
        let err = assert_sql_err(&f, "app", bad);
        assert!(err.contains("FOR CONNECTION"), "{bad}: {err}");
    }
    assert_sql_ok(&f, "app", "EXPLAIN SELECT SUBSTRING(name FROM 1 FOR connection) FROM items");
}

#[test]
fn mongo_refuses_code_operators_at_any_depth_and_allows_plain_data() {
    let f = targets();
    for op in ["$where", "$function", "$accumulator", "$_internalJsEmit", "$_internalJsReduce"] {
        for filter in [
            json!({ op: "1" }),
            json!({ "$and": [{ op: "1" }] }),
            json!({ "$or": [{ "$nor": [{ op: "1" }] }] }),
            json!({ "item": { "$not": { op: "1" } } }),
            json!({ "items": { "$elemMatch": { op: "1" } } }),
            json!({ "$expr": { "$let": { "vars": { "x": { op: "1" } }, "in": "$$x" } } }),
            json!({ "tags": { "$all": [{ "$elemMatch": { op: "1" } }] } }),
        ] {
            assert!(mongo_call(&f, json!({ "collection": "orders", "filter": filter })).is_err(), "{op}: {filter}");
        }
        for filter in [
            json!({ "name": op }),
            json!({ "name": { "$eq": { op: "1" } } }),
            json!({ "name": { "$ne": { op: "1" } } }),
            json!({ "name": { "$in": [{ op: "1" }] } }),
            json!({ "name": { "$nin": [{ op: "1" }] } }),
            json!({ "$expr": { "$eq": ["$a", { "$literal": { op: "1" } }] } }),
            json!({ "$expr": { "$eq": ["$a", { "$const": { op: "1" } }] } }),
            json!({ "meta": { "nested": { op: "1" } } }),
            json!({ "tags": { "$all": [{ op: "1" }] } }),
            json!({ "fn": { "$code": "x", "$scope": { op: "1" } } }),
            json!({ "ref": { "$ref": "orders", "$id": "1", "$db": op } }),
        ] {
            assert!(mongo_call(&f, json!({ "collection": "orders", "filter": filter })).is_ok(), "{op}: {filter}");
        }
    }

    let nest = |levels: usize| (0..levels).fold(json!(1), |acc, _| json!({ "a": acc }));
    assert!(mongo_call(&f, json!({ "collection": "orders", "filter": nest(17) })).is_ok());
    assert!(mongo_call(&f, json!({ "collection": "orders", "filter": nest(18) })).is_err());

    assert!(mongo_call(&f, json!({ "collection": "orders", "limit": 0 })).is_err());
    let capped = mongo_call(&f, json!({ "collection": "orders", "limit": 200 })).unwrap();
    let Plan::Mongo { limit, .. } = capped.envelope.plan else { panic!("expected mongo plan") };
    assert_eq!((limit, capped.envelope.bounds.max_items), (101, 100));

    assert!(mongo_call(&f, json!({ "collection": "orders", "projection": { "name": 1, "active": true } })).is_ok());
    assert!(mongo_call(&f, json!({ "collection": "orders", "projection": { "name": 0 } })).is_err());
    assert!(mongo_call(&f, json!({ "collection": "orders", "sort": { "name": 1, "id": -1 } })).is_ok());
    assert!(mongo_call(&f, json!({ "collection": "orders", "sort": { "name": 2 } })).is_err());
    assert!(mongo_call(&f, json!({ "collection": "" })).is_err());
    assert!(mongo_call(&f, json!({ "collection": "ord\0ers" })).is_err());
}

#[test]
fn http_calls_keep_the_configured_origin_and_encode_parameters() {
    let f = targets();
    let (origin, path) =
        http_path(&f, "order", json!({ "id": "../admin/{other}", "k?=": "a b&c=1#2?3/@:x\r\n" })).unwrap();
    assert_eq!(origin, "https://api.example.invalid:443");
    assert_eq!(path, "/v1/orders/..%2Fadmin%2F%7Bother%7D?k%3F%3D=a%20b%26c%3D1%232%3F3%2F%40%3Ax%0D%0A");

    let (_, filled) = http_path(&f, "pair", json!({ "first": "{second}", "second": "two" })).unwrap();
    assert_eq!(filled, "/v1/%7Bsecond%7D/two");
    assert!(http_path(&f, "order", json!({})).is_err());

    for (raw, expected) in [
        ("/v1/items", "/v1/items"),
        ("//other.example/x", "//other.example/x"),
        ("/@other.example", "/@other.example"),
        ("/items#frag", "/items%23frag"),
        ("/items?a=1", "/items?a=1"),
    ] {
        let (origin, path) = http_path(&f, raw, json!({})).unwrap();
        assert_eq!(origin, "https://api.example.invalid:443");
        assert_eq!(path, expected);
    }
    for bad in ["https://other.example/x", "other.example/x", "unknown", "/items\nx", "/items\0x"] {
        assert!(http_path(&f, bad, json!({})).is_err(), "{bad}");
    }
}

#[test]
fn file_paths_stay_under_named_roots_and_logs_take_no_other_path() {
    let f = targets();
    for op in ["file.cat", "file.get"] {
        let ok = call_op(&f, "app", op, json!({ "root": "logs", "path": "sub/app.log" })).unwrap();
        assert_eq!(ok.envelope.bounds.max_bytes, if op == "file.get" { FILE_GET_MAX } else { 65_536 });
        for bad in [
            "",
            "/etc/passwd",
            "../app.log",
            "sub/../app.log",
            "./app.log",
            "sub//app.log",
            "sub/",
            "sub/a\nb",
            "sub/a\0b",
        ] {
            assert!(call_op(&f, "app", op, json!({ "root": "logs", "path": bad })).is_err(), "{op}: {bad}");
        }
        assert!(call_op(&f, "app", op, json!({ "root": "other", "path": "sub/app.log" })).is_err());
    }
    let tailed = call_op(&f, "app", "file.tail", json!({ "log": "app", "lines": 500 })).unwrap();
    assert!(matches!(tailed.envelope.plan, Plan::Tail { ref path, lines: 200 } if path == "/srv/logs/app.log"));
    assert!(call_op(&f, "app", "file.tail", json!({ "log": "other" })).is_err());
    assert!(call_op(&f, "app", "file.tail", json!({ "log": "/srv/logs/app.log" })).is_err());
}

#[test]
fn configured_commands_take_only_declared_typed_arguments_without_options_or_shells() {
    let f = targets();
    let argv = sh_argv(&f, "inspect", sh_args("note", json!("hello; id"))).unwrap();
    assert_eq!(
        argv,
        [
            "/usr/bin/inspect",
            "--item",
            "order_1.a@b:c-d",
            "--count",
            "42",
            "--day",
            "2026-01-02",
            "--file",
            "sub/report.csv",
            "--note",
            "hello; id",
        ]
    );
    assert!(sh_argv(&f, "inspect", sh_args("count", json!(42))).is_ok());
    assert!(sh_argv(&f, "inspect", sh_args("day", json!("2026-13-45"))).is_ok());
    assert!(sh_argv(&f, "inspect", sh_args("file", json!("../outside"))).is_ok());

    for (key, bad) in [
        ("item", json!("")),
        ("item", json!("-opt")),
        ("item", json!("a b")),
        ("item", json!("a;id")),
        ("item", json!(123)),
        ("count", json!("")),
        ("count", json!("-1")),
        ("count", json!("1a")),
        ("count", json!(true)),
        ("count", json!(-1)),
        ("day", json!("2026-1-1")),
        ("day", json!("2026/01/02")),
        ("day", json!("2026-01-0a")),
        ("day", json!(20260102)),
        ("file", json!("")),
        ("file", json!("-f")),
        ("file", json!("a\nb")),
        ("file", json!("a\0b")),
        ("note", json!("")),
        ("note", json!("-v")),
        ("note", json!("a\nb")),
        ("note", json!("a\0b")),
        ("note", json!("x".repeat(1025))),
        ("extra", json!("val")),
    ] {
        assert!(sh_argv(&f, "inspect", sh_args(key, bad.clone())).is_err(), "{key}={bad}");
    }
    let mut missing = sh_args("note", json!("ok"));
    missing.as_object_mut().unwrap().remove("note");
    assert!(sh_argv(&f, "inspect", missing).is_err());
    assert!(sh_argv(&f, "other", json!({})).is_err());
}

fn all_ops() -> [(&'static str, Value); 8] {
    [
        ("sql.select", json!({ "query": "SELECT 1" })),
        ("mongo.find", json!({ "collection": "orders" })),
        ("http.get", json!({ "endpoint": "health" })),
        ("file.tail", json!({ "log": "app" })),
        ("file.cat", json!({ "root": "logs", "path": "sub/app.log" })),
        ("file.get", json!({ "root": "logs", "path": "sub/app.log" })),
        ("sh.run", json!({ "command": "inspect", "args": sh_args("note", json!("ok")) })),
        ("misc.run", json!({ "argv": ["/bin/echo", "hi"] })),
    ]
}

#[test]
fn unknown_targets_missing_services_and_unknown_ops_are_refused() {
    let f = targets();
    for (op, params) in all_ops() {
        assert!(call_op(&f, "missing", op, params.clone()).is_err(), "missing: {op}");
        assert!(call_op(&f, "bare", op, params.clone()).is_err(), "bare: {op}");
        assert!(call_op(&f, "app", op, params).is_ok(), "app: {op}");
    }
    let no_ssh: TargetsFile = serde_json::from_value(json!({
        "version": 2,
        "targets": { "broken": { "description": "Missing ssh block", "transport": "ssh", "misc": true } }
    }))
    .unwrap();
    assert!(check_file(&no_ssh).is_err());
    assert!(call_op(&no_ssh, "broken", "misc.run", json!({ "argv": ["/bin/echo", "hi"] })).is_err());
    assert!(matches!(Op::parse("shell.exec", &json!({})), Err(OpError::Unsupported(_))));
}

#[test]
fn only_misc_run_raises_an_operator_approval_ask() {
    let f = targets();
    for (op, params) in all_ops() {
        let r = call_op(&f, "app", op, params).unwrap();
        let expected = if op == "misc.run" { "outside" } else { ALLOWED };
        assert_eq!(r.verdict.verdict, expected, "{op}");
        assert!(matches!(r.envelope.route, Route::Ssh { misc, .. } if misc == (op == "misc.run")));
    }
    let long = "x".repeat(4097);
    let too_many: Vec<String> = (0..65).map(|i| format!("a{i}")).collect();
    for bad in [
        json!({ "argv": [] }),
        json!({ "argv": [""] }),
        json!({ "argv": too_many }),
        json!({ "argv": [long] }),
        json!({ "argv": ["a\0b"] }),
    ] {
        assert!(call_op(&f, "app", "misc.run", bad).is_err());
    }

    let mut e = Engine::local();
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, BUILDER, Role::Builder, CARD, None);

    let (misc_ans, misc_intents, _, _) =
        ask_door(&mut e, BUILDER, "app", "misc.run", json!({ "argv": ["/bin/echo", "hi"] }), "t1", "n1");
    assert_eq!(misc_ans["door"]["status"], "ask raised");
    assert!(!misc_intents.iter().any(|i| matches!(i, Intent::RunAction { .. })));
    let misc_id = misc_ans["door"]["action"].as_str().unwrap();
    assert_eq!(e.state.actions[misc_id].status, ActionStatus::Held);
    assert_eq!(e.state.actions[misc_id].door.as_ref().unwrap().phase, Phase::Asked);
    assert_eq!(only(e.state.asks.values().filter(|a| a.open)).kind, AskKind::Door);

    let (sql_ans, sql_intents, _, _) =
        ask_door(&mut e, BUILDER, "app", "sql.select", json!({ "query": "SELECT 1" }), "t1", "n2");
    assert_eq!(sql_ans["door"]["status"], "under way");
    let sql_id: ActionId = sql_ans["door"]["action"].as_str().unwrap().into();
    assert_eq!(sql_intents, vec![Intent::RunAction { id: sql_id.clone() }]);
    assert_eq!(e.state.actions[sql_id.as_str()].status, ActionStatus::Pending);
    assert_eq!(e.state.actions[sql_id.as_str()].door.as_ref().unwrap().phase, Phase::Cleared);
    assert_eq!(e.state.asks.len(), 1);
}

#[test]
fn a_read_that_may_still_run_refuses_only_the_same_request_until_killed_or_expired() {
    let mut e = Engine::local();
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, BUILDER, Role::Builder, CARD, None);
    put_agent(&mut e, R1, Role::Researcher, "app-1/researcher-1/dm", Some(BUILDER));

    let same_q = json!({ "query": "SELECT 1" });
    let (ans, _, plan, verdict) = ask_door(&mut e, BUILDER, "app", "sql.select", same_q.clone(), "t1", "n1");
    let id: ActionId = ans["door"]["action"].as_str().unwrap().into();
    start_door(&mut e, &id, &plan, &verdict);
    let session = Session { session: 7, limit_ms: 4000, until_ms: 5000 };
    e.send(Event::ActionReturned {
        id: id.clone(),
        result: Err(ActionFailure::Unstopped { words: "kill failed".into(), session }),
    });
    assert_eq!(e.state.actions[id.as_str()].status, ActionStatus::Done);
    assert_eq!(e.state.actions[id.as_str()].door.as_ref().unwrap().running, Some(session));

    // Distinct turn keeps asking::same from answering before reads::running.
    let (blocked, blocked_intents, _, _) = ask_door(&mut e, BUILDER, "app", "sql.select", same_q.clone(), "t2", "n2");
    assert_eq!(blocked["door"]["status"], "not allowed");
    assert!(blocked_intents.is_empty());

    for (from, target, op, params, nonce) in [
        (BUILDER, "app", "sql.select", json!({ "query": "SELECT 2" }), "n3"),
        (BUILDER, "ro_uncapped", "sql.select", same_q.clone(), "n4"),
        (BUILDER, "app", "file.tail", json!({ "log": "app" }), "n5"),
        (R1, "app", "sql.select", same_q.clone(), "n6"),
    ] {
        let (ok, intents, _, _) = ask_door(&mut e, from, target, op, params, "t2", nonce);
        assert_eq!(ok["door"]["status"], "under way", "{target}/{op}/{from}");
        assert_eq!(intents.len(), 1);
    }

    e.send(Event::DoorKilled { id: id.clone(), ended: false });
    let (still, still_intents, _, _) = ask_door(&mut e, BUILDER, "app", "sql.select", same_q.clone(), "t3", "n7");
    assert_eq!(still["door"]["status"], "not allowed");
    assert!(still_intents.is_empty());

    let mut killed = clone_engine(&e);
    killed.send(Event::DoorKilled { id: id.clone(), ended: true });
    let (after_kill, kill_intents, _, _) =
        ask_door(&mut killed, BUILDER, "app", "sql.select", same_q.clone(), "t4", "n8");
    assert_eq!(after_kill["door"]["status"], "under way");
    assert_eq!(kill_intents.len(), 1);

    let mut expired = clone_engine(&e);
    expired.now = 4998;
    let (at_4999, at_4999_intents, _, _) =
        ask_door(&mut expired, BUILDER, "app", "sql.select", same_q.clone(), "t4", "n9");
    assert_eq!(at_4999["door"]["status"], "not allowed");
    assert!(at_4999_intents.is_empty());
    let (after_exp, exp_intents, _, _) =
        ask_door(&mut expired, BUILDER, "app", "sql.select", same_q.clone(), "t4", "n10");
    assert_eq!(after_exp["door"]["status"], "under way");
    assert_eq!(exp_intents.len(), 1);

    let (gone_ans, _, gone_plan, gone_verdict) =
        ask_door(&mut e, BUILDER, "app", "sql.select", json!({ "query": "SELECT 3" }), "t5", "n11");
    let gone_id: ActionId = gone_ans["door"]["action"].as_str().unwrap().into();
    start_door(&mut e, &gone_id, &gone_plan, &gone_verdict);
    e.send(Event::ActionReturned { id: gone_id, result: Err(ActionFailure::Gone { words: "ssh dropped".into() }) });
    let (retry, retry_intents, _, _) =
        ask_door(&mut e, BUILDER, "app", "sql.select", json!({ "query": "SELECT 3" }), "t6", "n12");
    assert_eq!(retry["door"]["status"], "under way");
    assert_eq!(retry_intents.len(), 1);
}
