//! Configuration loading and validation for the server.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::Deserialize;
use thiserror::Error;

/// Server settings and the profiles that clients may select.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Plain HTTP bind address; TLS is terminated by a proxy.
    pub listen: String,
    /// Maximum number of concurrent WebSocket sessions.
    pub max_sessions: usize,
    /// Maximum number of seconds without client activity before ending a session.
    pub lease_secs: u64,
    /// Ping interval in seconds.
    pub ping_interval_secs: u64,
    /// Maximum seconds to wait for the engine's `usiok` response.
    pub handshake_timeout_secs: u64,
    /// Maximum seconds to wait for the engine's `readyok` response.
    pub ready_timeout_secs: u64,
    /// Seconds to wait after sending `quit` before killing an engine.
    pub quit_grace_secs: u64,
    /// Minimum milliseconds between forwarded `info` frames per candidate.
    pub info_interval_ms: u64,
    /// Server-registered engines that clients may select.
    pub engines: Vec<EngineProfile>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0:8080".to_owned(),
            max_sessions: 2,
            lease_secs: 30,
            ping_interval_secs: 10,
            handshake_timeout_secs: 10,
            ready_timeout_secs: 120,
            quit_grace_secs: 2,
            info_interval_ms: 100,
            engines: Vec::new(),
        }
    }
}

/// One server-managed engine executable and its allowed options.
#[derive(Debug, Clone, Deserialize)]
pub struct EngineProfile {
    /// Stable, client-visible profile identifier.
    pub id: String,
    /// Display name returned by the engines endpoint.
    pub name: String,
    /// Path to the server-installed engine executable.
    pub path: String,
    /// Arguments passed directly to the executable.
    #[serde(default)]
    pub args: Vec<String>,
    /// Working directory for the engine process.
    pub working_dir: String,
    /// Optional process address-space limit in MiB.
    #[serde(default)]
    pub memory_limit_mb: Option<u64>,
    /// Option values always applied by the server.
    #[serde(default)]
    pub fixed_options: std::collections::BTreeMap<String, String>,
    /// Option names clients may change.
    #[serde(default)]
    pub client_options: Vec<String>,
}

/// Errors returned while reading or validating configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The configuration file could not be read.
    #[error("could not read config file {path}: {source}")]
    Read {
        /// Path of the configuration file.
        path: PathBuf,
        /// Underlying filesystem error.
        #[source]
        source: io::Error,
    },
    /// The file did not contain valid TOML.
    #[error("invalid config TOML: {0}")]
    Parse(#[from] toml::de::Error),
    /// A configuration invariant was violated.
    #[error("invalid config: {0}")]
    Invalid(String),
}

impl Config {
    /// Loads and validates the file named by `USI_JSON_API_CONFIG`.
    ///
    /// Uses `/app/config.toml` when the environment variable is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, parsed, or validated.
    pub fn load() -> Result<Self, ConfigError> {
        let path = env::var_os("USI_JSON_API_CONFIG")
            .map_or_else(|| PathBuf::from("/app/config.toml"), PathBuf::from);
        let contents = fs::read_to_string(&path).map_err(|source| ConfigError::Read {
            path: path.clone(),
            source,
        })?;
        let config: Self = toml::from_str(&contents)?;
        config.validate()?;
        Ok(config)
    }

    /// Checks profile identifiers, session limits, and option constraints.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid session limit or engine profile.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.max_sessions == 0 {
            return Err(ConfigError::Invalid(
                "max_sessions must be at least 1".to_owned(),
            ));
        }

        let mut profile_ids = HashSet::with_capacity(self.engines.len());
        for profile in &self.engines {
            if !valid_profile_id(&profile.id) {
                return Err(ConfigError::Invalid(format!(
                    "invalid engine profile id {:?}",
                    profile.id
                )));
            }
            if !profile_ids.insert(profile.id.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate engine profile id {:?}",
                    profile.id
                )));
            }

            for (name, value) in &profile.fixed_options {
                if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
                    return Err(ConfigError::Invalid(format!(
                        "fixed option for profile {:?} contains a line break",
                        profile.id
                    )));
                }
            }

            if profile
                .client_options
                .iter()
                .any(|name| profile.fixed_options.contains_key(name))
            {
                return Err(ConfigError::Invalid(format!(
                    "client_options overlap fixed_options for profile {:?}",
                    profile.id
                )));
            }
        }
        Ok(())
    }
}

/// Minimum bearer token length in bytes.
const MIN_TOKEN_BYTES: usize = 16;

/// Reads the bearer token from `USI_JSON_API_TOKEN`, or from the file named by
/// `USI_JSON_API_TOKEN_FILE` (surrounding whitespace trimmed).
///
/// # Errors
///
/// Returns an error when neither is set, the file cannot be read, or the token is shorter
/// than 16 bytes.
pub fn load_token() -> Result<String, ConfigError> {
    let token = if let Some(token) = env::var_os("USI_JSON_API_TOKEN") {
        token.to_string_lossy().trim().to_owned()
    } else if let Some(path) = env::var_os("USI_JSON_API_TOKEN_FILE") {
        let path = PathBuf::from(path);
        fs::read_to_string(&path)
            .map_err(|source| ConfigError::Read { path, source })?
            .trim()
            .to_owned()
    } else {
        return Err(ConfigError::Invalid(
            "set USI_JSON_API_TOKEN or USI_JSON_API_TOKEN_FILE".to_owned(),
        ));
    };
    if token.len() < MIN_TOKEN_BYTES {
        return Err(ConfigError::Invalid(format!(
            "bearer token must be at least {MIN_TOKEN_BYTES} bytes"
        )));
    }
    Ok(token)
}

fn valid_profile_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::{Config, ConfigError, EngineProfile};

    fn profile(id: &str) -> EngineProfile {
        EngineProfile {
            id: id.to_owned(),
            name: "Engine".to_owned(),
            path: "/engine".to_owned(),
            args: Vec::new(),
            working_dir: "/".to_owned(),
            memory_limit_mb: None,
            fixed_options: std::collections::BTreeMap::new(),
            client_options: Vec::new(),
        }
    }

    fn invalid(config: &Config) -> bool {
        matches!(config.validate(), Err(ConfigError::Invalid(_)))
    }

    #[test]
    fn defaults_match_the_documented_server_defaults() {
        let config = Config::default();
        assert_eq!(config.listen, "0.0.0.0:8080");
        assert_eq!(config.max_sessions, 2);
        assert_eq!(config.lease_secs, 30);
        assert_eq!(config.ping_interval_secs, 10);
        assert_eq!(config.handshake_timeout_secs, 10);
        assert_eq!(config.ready_timeout_secs, 120);
        assert_eq!(config.quit_grace_secs, 2);
        assert_eq!(config.info_interval_ms, 100);
    }

    #[test]
    fn rejects_zero_sessions() {
        let config = Config {
            max_sessions: 0,
            ..Config::default()
        };
        assert!(invalid(&config));
    }

    #[test]
    fn accepts_valid_unique_profile_ids_and_rejects_invalid_or_duplicate_ids() {
        let mut config = Config {
            engines: vec![profile("yaneuraou-material"), profile("engine_2")],
            ..Config::default()
        };
        assert!(config.validate().is_ok());

        config.engines.push(profile("yaneuraou-material"));
        assert!(invalid(&config));

        let config = Config {
            engines: vec![profile("bad id")],
            ..Config::default()
        };
        assert!(invalid(&config));
    }

    #[test]
    fn rejects_option_overlap_and_line_breaks_in_fixed_options() {
        let mut engine = profile("engine");
        engine
            .fixed_options
            .insert("Threads".to_owned(), "4".to_owned());
        engine.client_options.push("Threads".to_owned());
        let config = Config {
            engines: vec![engine],
            ..Config::default()
        };
        assert!(invalid(&config));

        let mut engine = profile("engine");
        engine
            .fixed_options
            .insert("Hash".to_owned(), "1024\nquit".to_owned());
        let config = Config {
            engines: vec![engine],
            ..Config::default()
        };
        assert!(invalid(&config));

        let mut engine = profile("engine");
        engine
            .fixed_options
            .insert("Hash\r\nquit".to_owned(), "1024".to_owned());
        let config = Config {
            engines: vec![engine],
            ..Config::default()
        };
        assert!(invalid(&config));
    }
}
