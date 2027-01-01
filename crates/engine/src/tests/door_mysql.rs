use std::path::Path;

use mork_types::door_plan::Ran;

use crate::jobs::door_mysql::{FIRST, answer, command};

const END: &str = "end-of-call";

fn script(query: &str) -> String {
    let (_, stdin) = command(Path::new("/run/my.cnf"), "app", query, END, (Some(10), 1000));
    String::from_utf8(stdin).unwrap()
}

fn line_of(script: &str, statement: &str) -> usize {
    script.lines().position(|l| l == statement).unwrap() + 1
}

fn profile(script: &str) -> String {
    let boundary = script.lines().find(|l| l.contains(END)).unwrap().trim_end_matches(';');
    format!(
        "mork_end\n{END}\nQuery_ID\tDuration\tQuery\n1\t0.00250000\tEXECUTE mork_query\n2\t0.00900000\t{boundary}\n"
    )
}

fn ran(script: &str, rows: &str, errors: &[String]) -> Ran {
    let stdout = format!("CONNECTION_ID()\n7\n{rows}{}", profile(script));
    let exit = Some(i32::from(!errors.is_empty()));
    answer(Ran { exit, stdout, stderr: errors.join("\n"), ..Ran::default() }, script.as_bytes(), END, 1024)
}

#[test]
fn the_client_gets_a_query_only_as_hex_between_fixed_statements() {
    let hex_line = |s: &str| {
        let at = s.lines().position(|l| l.starts_with("SET @mork_query = ")).unwrap();
        let line = s.lines().nth(at).unwrap();
        let hex = line.strip_prefix("SET @mork_query = _utf8mb4 X'").unwrap().strip_suffix("';").unwrap();
        (hex.to_owned(), s.replace(line, ""))
    };
    let (_, fixed) = hex_line(&script("SELECT 1"));
    for query in [
        "SELECT ';', \"it's\", `a;b`",
        "SELECT 'a\ndelimiter ;\nb'",
        "SELECT /*+\n NO_INDEX_MERGE(items)\n*/ 'ș €', '\\''",
    ] {
        let sent = script(query);
        assert!(sent.starts_with(FIRST));
        let (hex, rest) = hex_line(&sent);
        assert_eq!(rest, fixed, "{query}");
        let bytes: Vec<u8> =
            (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        assert_eq!(String::from_utf8(bytes).unwrap(), query);
    }
    let at = |statement| line_of(&fixed, statement);
    assert!(at("PREPARE mork_query FROM @mork_query;") < at("EXECUTE mork_on;"));
    assert_eq!(at("EXECUTE mork_on;") + 1, at("EXECUTE mork_query;"));
}

#[test]
fn a_query_that_cannot_be_prepared_returns_its_own_error_once() {
    let s = script("SELECT nope");
    let prepare = line_of(&s, "PREPARE mork_query FROM @mork_query;");
    let run = line_of(&s, "EXECUTE mork_query;");
    let own = format!("ERROR 1054 (42S22) at line {prepare}: Unknown column 'nope' in 'field list'");
    let missing =
        format!("ERROR 1243 (HY000) at line {run}: Unknown prepared statement handler (mork_query) given to EXECUTE");

    let failed = ran(&s, "", &[own.clone(), missing.clone()]);
    assert_eq!((failed.exit, failed.stderr, failed.server_us), (Some(1), own.clone(), None));

    let alone = ran(&s, "", std::slice::from_ref(&missing));
    assert_eq!((alone.exit, alone.stderr), (Some(1), missing.clone()));

    let profiling = format!("ERROR 1243 (HY000) at line {}: no profiling", line_of(&s, "EXECUTE mork_on;"));
    let hidden = ran(&s, "", &[profiling, missing.clone()]);
    assert_eq!((hidden.exit, hidden.stderr), (Some(1), missing));

    let late = format!("ERROR 1242 (21000) at line {run}: Subquery returns more than 1 row");
    let failed = ran(&s, "", std::slice::from_ref(&late));
    assert_eq!((failed.exit, failed.stderr), (Some(1), late.clone()));

    let late_pair = ran(&s, "", &[own.clone(), late.clone()]);
    assert_eq!((late_pair.exit, late_pair.stderr), (Some(1), format!("{own}\n{late}")));

    let other = format!("ERROR 1243 (HY000) at line {prepare}: Unknown prepared statement handler (other)");
    let both = ran(&s, "", &[own.clone(), other.clone()]);
    assert_eq!((both.exit, both.stderr), (Some(1), format!("{own}\n{other}")));
}

#[test]
fn server_time_is_the_executed_query_and_profiling_errors_only_drop_it() {
    let s = script("SELECT 1 AS n");
    let timed = ran(&s, "n\n1\n", &[]);
    assert_eq!((timed.exit, timed.stdout.as_str(), timed.server_us), (Some(0), "n\n1\n", Some(2500)));

    for statement in ["EXECUTE mork_on;", "EXECUTE mork_show;"] {
        let error = format!("ERROR 1289 (HY000) at line {}: profiling is off", line_of(&s, statement));
        let stdout = format!("CONNECTION_ID()\n7\nn\n1\n{}", profile(&s));
        let untimed = answer(Ran { exit: Some(0), stdout, stderr: error, ..Ran::default() }, s.as_bytes(), END, 1024);
        assert_eq!((untimed.exit, untimed.stdout.as_str(), untimed.server_us), (Some(0), "n\n1\n", None));
        assert!(untimed.stderr.is_empty());
    }
}
