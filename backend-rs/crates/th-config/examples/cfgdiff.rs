use th_config::*;

fn norm(base: &str, s: &str) -> String {
    s.replace(base, "<BASE>")
}

fn main() {
    let base = std::env::temp_dir().join(format!("cfgdiff-rust-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base_s = base.to_string_lossy().into_owned();
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", format!("{base_s}/config"));
        std::env::set_var("XDG_DATA_HOME", format!("{base_s}/share"));
        std::env::set_var("XDG_STATE_HOME", format!("{base_s}/state"));
        std::env::set_var("XDG_CACHE_HOME", format!("{base_s}/cache"));
        std::env::set_var("DATA_DIR", "");
        std::env::set_var("CONFIG_PATH", "");
    }
    set_cli_args(CliArgs::default());
    load_config().unwrap();
    println!("CASE: xdg");
    println!("data: {}", norm(&base_s, &get_data_dir()));
    println!("logs: {}", norm(&base_s, &get_logs_dir()));
    println!("artifacts: {}", norm(&base_s, &get_artifacts_dir()));
    println!("cache: {}", norm(&base_s, &get_cache_dir()));
    println!("cfgpath: {}", norm(&base_s, &get_config_path()));
    let raw = std::fs::read_to_string(get_config_path()).unwrap();
    println!("STARTER: {}", norm_quoted(&base_s, &raw));
    let (p, m) = get_default_provider_and_model();
    println!("default: {p} {m}");
    let models = get_available_models();
    println!("nmodels: {}", models.len());
    println!("MODELS: {}", norm(&base_s, &serde_json::to_string(&models).unwrap()));
    let llm = get_llm_config();
    println!(
        "llm: {{Provider:{} APIKey:{} Model:{} BaseURL:{}}}",
        llm.provider, llm.api_key, llm.model, llm.base_url
    );
    println!("logging: {}", is_session_logging_enabled());

    let root = format!("{base_s}/root");
    let args = CliArgs { data_dir: root, ..CliArgs::default() };
    load_config_with(&args).unwrap();
    println!("CASE: explicit");
    println!("data: {}", norm(&base_s, &get_data_dir()));
    println!("logs: {}", norm(&base_s, &get_logs_dir()));
    println!("artifacts: {}", norm(&base_s, &get_artifacts_dir()));
    println!("cfgpath: {}", norm(&base_s, &get_config_path()));
    let raw2 = std::fs::read_to_string(get_config_path()).unwrap();
    println!("STARTER: {}", norm_quoted(&base_s, &raw2));
    let _ = std::fs::remove_dir_all(&base);
}

/// Formats `norm(base, raw)` with Go `%q`-like escaping on a single line.
fn norm_quoted(base: &str, raw: &str) -> String {
    let n = norm(base, raw);
    let mut out = String::from("\"");
    for c in n.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
