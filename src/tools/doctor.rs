use crate::envelope::CommandOutput;
use serde_json::json;
use std::env;
use std::ffi::OsStr;
use std::fmt::Write;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

async fn version(tool: &OsStr, arg: &str) -> Option<String> {
    let mut cmd = Command::new(tool);
    cmd.env_clear()
        .env("LIGHTPANDA_DISABLE_TELEMETRY", "true")
        .arg(arg)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(path) = env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    let output = timeout(Duration::from_secs(2), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    for bytes in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(bytes);
        let raw = text
            .trim()
            .strip_prefix("pdftotext version ")
            .unwrap_or(text.trim());
        if let Some(v) = raw.split_whitespace().next() {
            let v = v.trim_start_matches('v');
            if v.len() <= 32
                && v.split('.').count() == 3
                && v.split('.').all(|n| n.parse::<u32>().is_ok())
            {
                return Some(v.to_owned());
            }
        }
    }
    Some("unknown".into())
}

pub(crate) async fn report() -> CommandOutput {
    let binary = env::var_os("SCOUT_LIGHTPANDA").unwrap_or_else(|| "lightpanda".into());
    let (pdf, browser) = tokio::join!(
        version(OsStr::new("pdftotext"), "-v"),
        version(&binary, "version")
    );
    let js = cfg!(feature = "js-rendering");
    let mut markdown = format!(
        "# Scout doctor\n\n- JS rendering compiled in: {js}\n- pdftotext: {}\n- Lightpanda: {}\n",
        pdf.as_deref().unwrap_or("unavailable"),
        browser.as_deref().unwrap_or("unavailable")
    );
    let mut environment = json!({});
    for key in [
        "PARALLEL_API_KEY",
        "BRAVE_SEARCH_API_KEY",
        "GITHUB_TOKEN",
        "GH_TOKEN",
    ] {
        let set = env::var(key).is_ok_and(|s| !s.trim().is_empty());
        environment[key] = json!(set);
        let _ = writeln!(markdown, "- {key}: {}", if set { "set" } else { "unset" });
    }
    markdown.push_str("- Keychain and gh credentials: unchecked\n");
    let mut invalid = json!({});
    for (name, range) in super::config::invalid_settings() {
        let _ = writeln!(markdown, "- Invalid {name} (expected {range})");
        invalid[name] = json!(range);
    }
    CommandOutput::ok(
        markdown,
        json!({"invalid_settings":invalid,"js_rendering":js,"pdftotext":pdf,"lightpanda":browser,"environment":environment,"keychain":"unchecked","gh":"unchecked"}),
    )
}
