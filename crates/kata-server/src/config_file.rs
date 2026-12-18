//! The user config file, `$XDG_CONFIG_HOME/kata/config.toml`.
//!
//! Lets an operator keep their usual `kata serve` options in one place
//! instead of retyping flags. Every key mirrors a CLI flag (kebab-case,
//! with a flag's `--auth-` / `--tls-` / `--oidc-` / `--mcp-` / `--admin-`
//! prefix becoming a `[section]`), and list-valued keys take the plural
//! (`workspaces` ↔ `--workspace`).
//!
//! Precedence is CLI flag > `KATA_*` env var > config file > built-in
//! default. The file feeds clap as *defaults* (see [`ConfigFile::apply`]),
//! so clap keeps doing the precedence, the parsing, and the `--help`
//! rendering. A list given on the command line replaces the config's
//! list rather than appending to it.
//!
//! A missing file is the same as an empty one. Unknown keys and
//! wrongly-typed values stop startup. Parse errors omit the source text
//! and values because the file may contain credentials.

use std::path::{Path, PathBuf};

use clap::Command;
use serde::Deserialize;

/// Resolve the config path: `$XDG_CONFIG_HOME/kata/config.toml`, falling
/// back to `$HOME/.config/kata/config.toml`. Ignore relative config
/// directories rather than implicitly trusting the working directory.
pub fn config_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    resolve_config_path(xdg.as_deref(), home.as_deref())
}

fn resolve_config_path(xdg: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let base = xdg
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(".config")))?;
    Some(base.join("kata").join("config.toml"))
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid TOML configuration in {}{location} (check syntax, key names, and value types)", path.display())]
    Parse { path: PathBuf, location: String },
}

/// The parsed config file. Field names are the TOML keys.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ConfigFile {
    /// `--data`. Applies to every subcommand.
    pub data: Option<String>,
    /// `--workspace` entries, in any of its forms (`path`, `name=path`,
    /// `*=path`).
    pub workspaces: Vec<String>,
    /// Directories scanned for jj repos; each is shorthand for a
    /// `--workspace '*=PATH'` entry.
    pub project_roots: Vec<String>,
    /// `--author`.
    pub author: Option<String>,
    /// `--bind`.
    pub bind: Option<String>,
    /// `--web-dir`.
    pub web_dir: Option<String>,
    /// `--branch-poll-secs`.
    pub branch_poll_secs: Option<u64>,
    /// `--workspace-scan-interval`.
    pub workspace_scan_interval: Option<u64>,
    pub auth: AuthSection,
    pub admin: AdminSection,
    pub tls: TlsSection,
    pub oidc: OidcSection,
    pub mcp: McpSection,
}

/// `[auth]` — the `--auth-*` flags.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct AuthSection {
    pub mode: Option<String>,
    pub trusted_header: Option<String>,
    pub trust_upstream: Vec<String>,
    pub groups_header: Option<String>,
}

/// `[admin]` — the `--admin-*` flags.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct AdminSection {
    pub emails: Vec<String>,
    pub group: Option<String>,
}

/// `[tls]` — the `--tls-*` flags.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct TlsSection {
    pub cert: Option<String>,
    pub key: Option<String>,
    pub acme: Option<String>,
    pub acme_cache: Option<String>,
    pub acme_contact: Option<String>,
    pub acme_staging: Option<bool>,
}

/// `[oidc]` — the `--oidc-*` flags.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct OidcSection {
    pub issuer: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub redirect_uri: Option<String>,
    pub session_secret: Option<String>,
    pub session_seconds: Option<i64>,
}

/// `[mcp]` — the `--mcp-*` flags.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct McpSection {
    pub author: Option<String>,
    pub cors_origins: Vec<String>,
    pub allowed_hosts: Vec<String>,
}

/// One config value destined for a clap arg's default.
struct ArgDefault {
    /// The clap arg id (the `ServeArgs` field name).
    id: &'static str,
    values: Vec<String>,
    /// Keep the value out of `--help`.
    secret: bool,
}

impl ConfigFile {
    /// Load and validate the file at `path`. A missing file yields an
    /// empty config.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        Self::parse(&text, path)
    }

    /// Deserialize the file's structure. Clap validates individual option
    /// values only when they're used by the selected command.
    pub fn parse(text: &str, path: &Path) -> Result<Self, ConfigError> {
        toml::from_str(text).map_err(|error: toml::de::Error| {
            // Both the TOML diagnostic and its message can contain literal
            // values. Use only the span, never the error or source excerpt.
            let location = error.span().map_or_else(String::new, |span| {
                let before = &text.as_bytes()[..span.start.min(text.len())];
                let line = before.split(|&b| b == b'\n').count();
                let column = before.rsplit(|&b| b == b'\n').next().unwrap_or_default().len() + 1;
                format!(" at line {line}, column {column}")
            });
            ConfigError::Parse {
                path: path.to_path_buf(),
                location,
            }
        })
    }

    /// The `--workspace` default: `workspaces` followed by one
    /// `*=PATH` entry per `project-roots` directory, with a leading `~`
    /// on each path expanded.
    fn workspace_values(&self) -> Vec<String> {
        let explicit = self.workspaces.iter().map(|w| match w.split_once('=') {
            Some((name, path)) => format!("{name}={}", expand_tilde(path)),
            None => expand_tilde(w),
        });
        let roots = self
            .project_roots
            .iter()
            .map(|r| format!("*={}", expand_tilde(r)));
        explicit.chain(roots).collect()
    }

    fn serve_defaults(&self) -> Vec<ArgDefault> {
        let mut out = Vec::new();
        let mut one = |id: &'static str, value: Option<String>, secret: bool| {
            if let Some(v) = value {
                out.push(ArgDefault {
                    id,
                    values: vec![v],
                    secret,
                });
            }
        };
        let path = |v: &Option<String>| v.as_deref().map(expand_tilde);
        let num = |v: Option<u64>| v.map(|n| n.to_string());

        one("author", self.author.clone(), false);
        one("bind", self.bind.clone(), false);
        one("web_dir", path(&self.web_dir), false);
        one("branch_poll_secs", num(self.branch_poll_secs), false);
        one("workspace_scan_interval", num(self.workspace_scan_interval), false);

        one("auth_mode", self.auth.mode.clone(), false);
        one("auth_trusted_header", self.auth.trusted_header.clone(), false);
        one("auth_groups_header", self.auth.groups_header.clone(), false);
        one("admin_group", self.admin.group.clone(), false);

        one("tls_cert", path(&self.tls.cert), false);
        one("tls_key", path(&self.tls.key), false);
        one("tls_acme", self.tls.acme.clone(), false);
        one("tls_acme_cache", path(&self.tls.acme_cache), false);
        one("tls_acme_contact", self.tls.acme_contact.clone(), false);
        one("tls_acme_staging", self.tls.acme_staging.map(|b| b.to_string()), false);

        one("oidc_issuer", self.oidc.issuer.clone(), false);
        one("oidc_client_id", self.oidc.client_id.clone(), false);
        one("oidc_client_secret", self.oidc.client_secret.clone(), true);
        one("oidc_redirect_uri", self.oidc.redirect_uri.clone(), false);
        one("oidc_session_secret", self.oidc.session_secret.clone(), true);
        one(
            "oidc_session_seconds",
            self.oidc.session_seconds.map(|n| n.to_string()),
            false,
        );

        one("mcp_author", self.mcp.author.clone(), false);

        let mut many = |id: &'static str, values: Vec<String>| {
            if !values.is_empty() {
                out.push(ArgDefault {
                    id,
                    values,
                    secret: false,
                });
            }
        };
        many("workspaces", self.workspace_values());
        many("auth_trust_upstream", self.auth.trust_upstream.clone());
        many("admin_email", self.admin.emails.clone());
        many("mcp_cors_origins", self.mcp.cors_origins.clone());
        many("mcp_allowed_hosts", self.mcp.allowed_hosts.clone());
        out
    }

    /// Install the config's values as defaults on the `kata` command:
    /// `data` on the root (it's a global arg), everything else on the
    /// `serve` subcommand. Args the config supplies stop being
    /// `required`, so e.g. `workspaces` + `author` in the file let a
    /// bare `kata serve` start.
    pub fn apply(&self, mut cmd: Command) -> Command {
        if let Some(data) = &self.data {
            let data = expand_tilde(data);
            cmd = cmd.mut_arg("data", |a| a.default_value(data));
        }
        let defaults = self.serve_defaults();
        if defaults.is_empty() {
            return cmd;
        }
        cmd.mut_subcommand("serve", |mut serve| {
            for d in defaults {
                serve = serve.mut_arg(d.id, |a| {
                    a.required(false)
                        .default_values(d.values)
                        .hide_default_value(d.secret)
                });
            }
            serve
        })
    }
}

/// Expand a leading `~` to `$HOME`. Left as-is when `HOME` is unset.
fn expand_tilde(p: &str) -> String {
    let rest = if p == "~" {
        ""
    } else if let Some(rest) = p.strip_prefix("~/") {
        rest
    } else {
        return p.to_string();
    };
    match non_empty_env("HOME") {
        Some(home) if rest.is_empty() => home,
        Some(home) => format!("{}/{rest}", home.trim_end_matches('/')),
        None => p.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<ConfigFile, ConfigError> {
        ConfigFile::parse(text, Path::new("config.toml"))
    }

    #[test]
    fn empty_file_is_empty_config() {
        let cfg = parse("").unwrap();
        assert!(cfg.serve_defaults().is_empty());
        assert!(cfg.data.is_none());
    }

    #[test]
    fn missing_file_is_empty_config() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = ConfigFile::load(&dir.path().join("nope.toml")).unwrap();
        assert!(cfg.serve_defaults().is_empty());
    }

    #[test]
    fn parses_sections() {
        let cfg = parse(
            r#"
            author = "me@example.com"
            bind = "0.0.0.0:7878"
            [auth]
            mode = "trust-forwarded-header"
            trust-upstream = ["10.0.0.5"]
            [tls]
            acme = "kata.example.com"
            acme-staging = true
            [oidc]
            session-seconds = 3600
            [mcp]
            allowed-hosts = ["kata.example.com"]
            "#,
        )
        .unwrap();
        assert_eq!(cfg.author.as_deref(), Some("me@example.com"));
        assert_eq!(cfg.auth.trust_upstream, ["10.0.0.5"]);
        assert_eq!(cfg.tls.acme_staging, Some(true));
        assert_eq!(cfg.oidc.session_seconds, Some(3600));
        assert_eq!(cfg.mcp.allowed_hosts, ["kata.example.com"]);
    }

    #[test]
    fn unknown_keys_and_wrong_types_are_errors() {
        assert!(parse("[tls]\ncertificate = \"x\"").is_err());
        assert!(parse("workspaces = \"/repo\"").is_err());
    }

    #[test]
    fn parse_errors_report_location_without_config_contents() {
        for text in [
            "[oidc]\nclient-secret = \"sensitive-value",
            "[oidc]\nclient-secret = [\"sensitive-value\"]",
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.to_string().contains("config.toml at line 2"), "{err}");
            assert!(!err.to_string().contains("sensitive-value"));
            assert!(!format!("{err:?}").contains("sensitive-value"));
        }
    }

    #[test]
    fn config_path_ignores_relative_xdg_directory() {
        let home = Some(Path::new("/home/operator"));
        assert_eq!(
            resolve_config_path(Some(Path::new(".config")), home),
            Some(PathBuf::from("/home/operator/.config/kata/config.toml")),
        );
        assert_eq!(
            resolve_config_path(Some(Path::new("/custom/config")), home),
            Some(PathBuf::from("/custom/config/kata/config.toml")),
        );
        assert_eq!(resolve_config_path(Some(Path::new(".config")), None), None);
    }

    #[test]
    fn workspaces_and_project_roots_combine() {
        let cfg = parse(
            r#"
            workspaces = ["/repos/a", "b=/repos/b"]
            project-roots = ["/srv/repos"]
            "#,
        )
        .unwrap();
        assert_eq!(
            cfg.workspace_values(),
            ["/repos/a", "b=/repos/b", "*=/srv/repos"]
        );
    }

    #[test]
    fn tilde_expansion_only_touches_a_leading_home() {
        let Some(home) = non_empty_env("HOME") else {
            return;
        };
        let home = home.trim_end_matches('/').to_string();
        assert_eq!(expand_tilde("~/Projects"), format!("{home}/Projects"));
        assert_eq!(expand_tilde("/abs/~/x"), "/abs/~/x");
        assert_eq!(expand_tilde("~other/x"), "~other/x");
    }
}
