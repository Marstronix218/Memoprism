use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};
pub fn mcp_binary_path() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let parent = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing application directory"))?;
    for candidate in [
        parent.join("knov-mcp"),
        parent.join("../Resources/knov-mcp"),
    ] {
        if let Ok(path) = candidate.canonicalize() {
            if path.starts_with("/Volumes") || path.to_string_lossy().contains("/AppTranslocation/")
            {
                return Err(io::Error::other("Move Knov to Applications first"));
            }
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "MCP binary has not been built",
    ))
}
pub fn snippets(binary: &Path, token: &str) -> BTreeMap<String, String> {
    let path = binary.to_string_lossy();
    let json = serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": {
            "knov": { "command": path, "args": [], "env": { "KNOV_CLIENT_TOKEN": token } }
        }
    }))
    .unwrap();
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let claude_code = format!(
        "claude mcp add --transport stdio --scope user --env {} knov -- {}",
        quote(&format!("KNOV_CLIENT_TOKEN={token}")),
        quote(&path)
    );
    let codex = format!(
        "[mcp_servers.knov]\ncommand = {}\nargs = []\n\n[mcp_servers.knov.env]\nKNOV_CLIENT_TOKEN = {}\n",
        serde_json::to_string(&path).unwrap(), serde_json::to_string(token).unwrap()
    );
    BTreeMap::from([
        ("claude_desktop".into(), json.clone()),
        ("cursor".into(), json),
        ("claude_code".into(), claude_code),
        ("codex".into(), codex),
    ])
}
#[allow(dead_code)] // Shared with the independently linked stdio binary.
pub fn socket_path(app_data: &Path) -> io::Result<PathBuf> {
    let pointer = app_data.join("mcp-socket-path");
    if pointer.exists() {
        let value = std::fs::read_to_string(pointer)?;
        return Ok(PathBuf::from(value.trim()));
    }
    Ok(app_data.join("mcp.sock"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snippets_quote_paths() {
        let snippets = snippets(
            Path::new("/Applications/Knov's App/knov-mcp"),
            "knov_mcp_token",
        );
        assert_eq!(snippets.len(), 4);
        assert!(snippets["claude_code"].contains("'\\''"));
        assert!(snippets["codex"].contains("[mcp_servers.knov.env]"));
    }
}
