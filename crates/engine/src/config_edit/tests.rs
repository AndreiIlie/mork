use super::*;
use serde_json::json;
use std::os::unix::fs::{PermissionsExt, symlink};

const BASE: &str = "[mork]\n[git]\nauthor='Example'\n[projects.web]\nrepo='/repo'\ntest='test'\nboard={kind='markdown',path='/board'}\n";
fn change(group: &str, key: &str, old: serde_json::Value, new: serde_json::Value) -> ConfigChange {
    serde_json::from_value(json!({"section":group,"project":(group=="project").then_some("web"),
        "fields":{key:{"read":old,"value":new}}}))
    .unwrap()
}

#[test]
fn edit_only_named_fields_even_with_dotted_keys() {
    let text = "mork.max_test_runs = 4 # keep this\ngit.author='Example'\nmork.context_cap=400000";
    let cfg = config::parse(text).unwrap();
    let edit = change("limits", "max_test_runs", json!({"text":"4"}), json!({"text":"5"}));
    let (s, _) = candidate(text, &cfg, &edit, &Secrets::default()).unwrap();
    assert_eq!(s, text.replacen("= 4", "= 5", 1));
    let reset = change("limits", "context_cap", json!({"text":"400000"}), json!({"text":"200000"}));
    assert!(!candidate(text, &cfg, &reset, &Secrets::default()).unwrap().0.contains("context_cap"));
    let sole = "mork.context_cap=400000\ngit.author='Example'";
    let (s, _) = candidate(sole, &config::parse(sole).unwrap(), &reset, &Secrets::default()).unwrap();
    assert!(!s.contains("context_cap"));
}

#[test]
fn adds_an_absent_setting_and_keeps_explicit_empty_ports() {
    let cfg = config::parse(BASE).unwrap();
    let set = change("reach", "ports", json!({"entries":["443","80","53"]}), json!({"entries":[]}));
    let (text, cfg) = candidate(BASE, &cfg, &set, &Secrets::default()).unwrap();
    assert!(cfg.mork.ports.is_empty());
    let new = change("project", "passes.dream.days", json!({"text":""}), json!({"text":"7"}));
    let (_, cfg) = candidate(&text, &cfg, &new, &Secrets::default()).unwrap();
    assert_eq!(cfg.projects["web"].passes[&mork_types::lookback::Read::Dream].days, Some(7));
}

#[test]
fn only_auto_clears_the_pass_thresholds() {
    use mork_types::lookback::Read;
    let text = format!("{BASE}[projects.web.passes.dream]\nmode='scheduled'\nlandings=5\nedits=6\nnotes=7\ndays=8\n");
    let cfg = config::parse(&text).unwrap();
    let retired = change("project", "passes.dream.budget", json!({"text":"60"}), json!({"text":"72"}));
    assert_eq!(candidate(&text, &cfg, &retired, &Secrets::default()).unwrap_err(), "Unknown setting.");
    let mode = |from: &str, to: &str| change("project", "passes.dream.mode", json!({"text":from}), json!({"text":to}));
    let (text, cfg) = candidate(&text, &cfg, &mode("scheduled", "manual"), &Secrets::default()).unwrap();
    let pass = &cfg.projects["web"].passes[&Read::Dream];
    assert_eq!([pass.landings, pass.edits, pass.notes, pass.days], [Some(5), Some(6), Some(7), Some(8)]);
    let (_, cfg) = candidate(&text, &cfg, &mode("manual", "auto"), &Secrets::default()).unwrap();
    let pass = &cfg.projects["web"].passes[&Read::Dream];
    assert_eq!([pass.landings, pass.edits, pass.notes, pass.days], [None; 4]);
}

#[test]
fn file_changes_keep_links_permissions_and_refuse_stale_or_invalid_updates() {
    let dir = std::env::temp_dir().join(crate::random::uuid().unwrap());
    fs::create_dir(&dir).unwrap();
    let file = dir.join("real");
    let path = dir.join("mork.toml");
    fs::write(&file, BASE).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&file, &path).unwrap();
    let cfg = config::parse(BASE).unwrap();
    for (old, new) in [("3", "0"), ("4", "5")] {
        let bad = change("limits", "max_test_runs", json!({"text":old}), json!({"text":new}));
        assert!(save(&path, BASE, &cfg, &bad, &Secrets::default(), |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), BASE);
    }
    let good = change("limits", "max_test_runs", json!({"text":"3"}), json!({"text":"5"}));
    let inherited = fs::File::open(&dir).unwrap();
    let held = crate::init::lock(inherited.try_clone().unwrap()).unwrap();
    assert_eq!(
        save(&path, BASE, &cfg, &good, &Secrets::default(), |_| Ok(())).unwrap_err(),
        "another mork init is running"
    );
    drop(held);
    let (text, c) = save(&path, BASE, &cfg, &good, &Secrets::default(), |_| Ok(())).unwrap();
    drop(inherited);
    assert_eq!(c.mork.max_test_runs, 5);
    assert!(path.is_symlink());
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
    assert!(save(&path, BASE, &cfg, &good, &Secrets::default(), |_| Ok(())).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn view_and_refusal_withhold_configured_secrets() {
    let text = format!(
        "{BASE}copy=['hidden-copy']\nchecks={{command='check synthetic-token',folder='/checks'}}\n[seats.builder]\ncredentials='/private-creds'\nenv={{SECRET='hidden-env'}}\n[projects.web.forge]\nkind='github'\nowner='example'\nrepo='web'\ntoken='/private-token-file'\n"
    );
    let cfg = config::parse(&text).unwrap();
    let mut secrets = Secrets::default();
    secrets.add("test", "synthetic-token");
    let out = serde_json::to_string(&read(&cfg, &secrets, false)).unwrap();
    for private in ["synthetic-token", "hidden-copy", "/private-creds", "hidden-env", "/private-token-file"] {
        assert!(!out.contains(private));
    }
    let bad = change("project", "checks.command", json!({"text":"check"}), json!({"text":"other"}));
    let dir = std::env::temp_dir().join(crate::random::uuid().unwrap());
    fs::create_dir(&dir).unwrap();
    let path = dir.join("mork.toml");
    fs::write(&path, &text).unwrap();
    let err = save(&path, &text, &cfg, &bad, &secrets, |_| Ok(())).unwrap_err();
    assert!(err.contains("Withheld"));
    assert!(!err.contains("synthetic-token"));
    let invalid = change("reach", "domains", json!({"entries":[]}), json!({"entries":["synthetic-token/invalid"]}));
    let err = save(&path, &text, &cfg, &invalid, &secrets, |_| Ok(())).unwrap_err();
    assert!(err.contains("invalid domains entry"));
    assert!(!err.contains("synthetic-token"));
    assert_eq!(fs::read_to_string(path).unwrap(), text);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn preserves_inline_project_order_and_comments_when_a_list_changes() {
    let text = "mork = { ports = [443, # HTTPS\n 80, 53], context_cap = 300000 }\ngit.author='Example'\nprojects = { web.repo='/repo', web.test='test', web.board={kind='markdown',path='/board'} }";
    let cfg = config::parse(text).unwrap();
    let set = change("reach", "ports", json!({"entries":["443","80","53"]}), json!({"entries":["80","53"]}));
    let (text, cfg) = candidate(text, &cfg, &set, &Secrets::default()).unwrap();
    assert!(text.contains("# HTTPS"));
    assert_eq!(cfg.mork.ports, [80, 53]);
    let set = change("project", "slots", json!({"text":"2"}), json!({"text":"4"}));
    let (text, cfg) = candidate(&text, &cfg, &set, &Secrets::default()).unwrap();
    assert_eq!(cfg.projects["web"].slots, 4);
    assert!(text.contains("web.repo='/repo', web.test='test', web.board={kind='markdown',path='/board'}"));
    let reset = change("project", "slots", json!({"text":"4"}), json!({"text":"2"}));
    let (text, cfg) = candidate(&text, &cfg, &reset, &Secrets::default()).unwrap();
    assert_eq!(cfg.projects["web"].slots, 2);
    assert!(!text.contains("slots"));
}

#[test]
fn tunnel_edits_compare_saved_fields_and_preserve_unrelated_toml() {
    let text = format!(
        "{BASE}[tunnels.'prod.eu']\nalias='prod' # host\nport=4001\nremote_port=4002\nurl='http://localhost:4001'\n"
    );
    let cfg = config::parse(&text).unwrap();
    let edit = change("tunnel.prod.eu", "auto_open", json!({"text":"false"}), json!({"text":"true"}));
    let (saved, cfg) = candidate(&text, &cfg, &edit, &Secrets::default()).unwrap();
    assert!(cfg.tunnels["prod.eu"].auto_open);
    assert!(saved.starts_with(&text));
    assert!(candidate(&saved, &cfg, &edit, &Secrets::default()).is_err());
    let rename = change("tunnel.prod.eu", "name", json!({"text":"prod.eu"}), json!({"text":"stage.eu"}));
    let (renamed, cfg) = candidate(&saved, &cfg, &rename, &Secrets::default()).unwrap();
    assert!(renamed.contains("# host"));
    assert!(renamed.contains(BASE));
    assert_eq!(cfg.tunnels.len(), 1);
    assert!(cfg.tunnels["stage.eu"].auto_open);
    assert_eq!(cfg.tunnels["stage.eu"].alias, "prod");
    let mut reset = change("tunnel.stage.eu", "auto_open", json!({"text":"true"}), json!({"text":"false"}));
    reset.fields.extend(change("tunnel.stage.eu", "name", json!({"text":"stage.eu"}), json!({"text":"qa"})).fields);
    reset.fields.extend(change("tunnel.stage.eu", "port", json!({"text":"4001"}), json!({"text":"4003"})).fields);
    let (saved, cfg) = candidate(&renamed, &cfg, &reset, &Secrets::default()).unwrap();
    assert!(!saved.contains("auto_open"));
    assert!(!cfg.tunnels["qa"].auto_open);
    assert_eq!(cfg.tunnels["qa"].port, 4003);
}

#[test]
fn tunnel_draft_cannot_save_to_a_reused_name() {
    let text = format!(
        "{BASE}[tunnels.production]\nalias='host'\nport=4001\nremote_port=80\nurl='http://localhost:80'\n\
         [tunnels.staging]\nalias='host'\nport=4002\nremote_port=80\nurl='http://localhost:80'\n"
    );
    let cfg = config::parse(&text).unwrap();
    let secrets = Secrets::default();
    let view = read(&cfg, &secrets, false);
    let original = view.sections.iter().find(|s| s.section == "tunnel.production").unwrap();
    let mut draft = change("tunnel.production", "auto_open", json!({"text":"false"}), json!({"text":"true"}));
    for field in &original.fields {
        if let Some(read) = &field.value {
            draft
                .fields
                .entry(field.key.clone())
                .or_insert_with(|| FieldChange { read: read.clone(), value: read.clone() });
        }
    }
    let reloaded = config::parse(&text).unwrap();
    assert!(candidate(&text, &reloaded, &draft, &secrets).unwrap().1.tunnels["production"].auto_open);
    let rename =
        |from: &str, to: &str| change(&format!("tunnel.{from}"), "name", json!({"text":from}), json!({"text":to}));
    let (text, cfg) = candidate(&text, &cfg, &rename("production", "legacy"), &secrets).unwrap();
    let (text, cfg) = candidate(&text, &cfg, &rename("staging", "production"), &secrets).unwrap();
    assert!(candidate(&text, &cfg, &draft, &secrets).unwrap_err().contains("port changed to 4002"));
}

#[test]
fn tunnel_rename_supports_inline_and_dotted_definitions() {
    let fields = [("alias", "'dev'"), ("port", "4001"), ("remote_port", "4002"), ("url", "'http://localhost:4001'")];
    let cfg_start = "[mork]\n[git]\nauthor='Example'\n";
    for raw in [
        format!("tunnels = {{ {} }}", fields.map(|(k, v)| format!("dev.{k}={v}")).join(", ")),
        fields.map(|(k, v)| format!("tunnels.dev.{k}={v}")).join("\n"),
        format!("tunnels = {{ dev = {{ {} }} }}", fields.map(|(k, v)| format!("{k}={v}")).join(", ")),
    ] {
        let text = format!("{raw}\n{cfg_start}");
        let cfg = config::parse(&text).unwrap();
        let rename = change("tunnel.dev", "name", json!({"text":"dev"}), json!({"text":"new.dev"}));
        let (_, updated) = candidate(&text, &cfg, &rename, &Secrets::default()).unwrap();
        assert_eq!(updated.tunnels["new.dev"], cfg.tunnels["dev"]);
        assert_eq!(updated.tunnels.len(), 1);
    }
}
