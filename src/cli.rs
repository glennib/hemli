use std::path::PathBuf;

use clap::Parser;
use clap::Subcommand;
use clap_complete::Shell;
use tracing_subscriber::EnvFilter;

use crate::key::KeyStoreKind;
use crate::model;

/// Parse a TTL value as either a human-readable duration (e.g. "2h", "30m",
/// "1d12h") or a plain integer (interpreted as seconds for backwards
/// compatibility). Accepts 1 second up to 100 years.
fn parse_ttl(s: &str) -> Result<i64, String> {
    let secs = match s.parse::<i128>() {
        Ok(secs) => secs,
        Err(_) => humantime::parse_duration(s)
            .map(|d| d.as_secs().into())
            .map_err(|e| format!("invalid TTL '{s}': {e}"))?,
    };
    i64::try_from(secs)
        .ok()
        .filter(|&secs| model::is_valid_ttl(secs))
        .ok_or_else(|| format!("TTL '{s}' is not between 1 second and 100 years"))
}

/// Checks that a --source-cmd command splits into arguments, so that a bad
/// one fails before anything runs or is stored.
fn parse_source_cmd(s: &str) -> Result<String, String> {
    match shell_words::split(s) {
        Ok(parts) if !parts.is_empty() => Ok(s.to_owned()),
        Ok(_) => Err("the command is empty".to_owned()),
        Err(e) => Err(format!("cannot split '{s}' into arguments: {e}")),
    }
}

fn parse_log_filter(s: &str) -> Result<String, String> {
    EnvFilter::try_new(s)
        .map(|_| s.to_owned())
        .map_err(|e| format!("invalid log filter '{s}': {e}"))
}

/// Secret management CLI for local development
///
/// hemli fetches secrets on-demand from external providers via shell commands
/// and caches them as age-encrypted files. Secrets are organized by namespace
/// and automatically re-fetched when their TTL expires.
///
/// hemli generates the private key that encrypts the cache itself and keeps it
/// in the key store selected by --key-store. If the key store is empty, or
/// holds something other than a key, hemli writes a new key there; values
/// cached under the old key are then fetched again with their stored source
/// command. A key file given with --key-file is the exception: hemli creates
/// it if it is missing, but never overwrites it.
#[derive(Debug, Parser)]
#[command(
    name = "hemli",
    version,
    after_help = concat!("Repository: ", env!("CARGO_PKG_REPOSITORY"))
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    /// Where to keep the private key that encrypts the cache
    #[arg(
        long,
        global = true,
        env = "HEMLI_KEY_STORE",
        value_enum,
        default_value_t = KeyStoreKind::Auto
    )]
    pub key_store: KeyStoreKind,

    /// Key file to use; implies --key-store file
    ///
    /// The file must either not exist yet, in which case hemli creates it, or
    /// contain an age post-quantum identity (AGE-SECRET-KEY-PQ-1...). hemli
    /// never overwrites it.
    #[arg(long, global = true, env = "HEMLI_KEY_FILE")]
    pub key_file: Option<PathBuf>,

    /// Directory for the encrypted cache [default: the OS cache directory,
    /// e.g. ~/.cache/hemli]
    #[arg(long, global = true, env = "HEMLI_CACHE_DIR")]
    pub cache_dir: Option<PathBuf>,

    /// Which log messages to print to stderr, e.g. "debug" or "hemli=trace"
    ///
    /// Takes tracing-subscriber's EnvFilter directives. RUST_LOG is not read.
    #[arg(
        long,
        global = true,
        env = "HEMLI_LOG",
        default_value = "error",
        value_parser = parse_log_filter
    )]
    pub log: String,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Get a secret, fetching from source if needed
    ///
    /// Checks the cache first. If the secret is missing or expired, fetches it
    /// from the source command, stores the result in the cache, and prints the
    /// value to stdout.
    ///
    /// When a secret is stored with a source command, subsequent calls will
    /// automatically re-fetch using that stored source when the TTL expires --
    /// no need to pass --source-sh/--source-cmd again. A source that differs
    /// from the stored one, in its command or its type, fetches the secret
    /// again and replaces the stored source.
    Get {
        /// Namespace for the secret
        ///
        /// Groups secrets by project or environment. Secrets with the same
        /// name in different namespaces are independent.
        #[arg(short, long, env = "HEMLI_NAMESPACE")]
        namespace: String,

        /// Name of the secret
        ///
        /// The identifier for this secret within its namespace.
        secret: String,

        /// Force refresh from source even if cached
        ///
        /// Re-fetches the secret from the source command regardless of whether
        /// a valid cached value exists. Mutually exclusive with --no-refresh.
        #[arg(long, env = "HEMLI_FORCE_REFRESH", conflicts_with = "no_refresh")]
        force_refresh: bool,

        /// Only return cached value, never refresh
        ///
        /// Returns the cached secret even if expired, or if it was fetched
        /// with a different source than the one given, which prints a
        /// warning. Errors if no cached value exists. Mutually exclusive with
        /// --force-refresh.
        #[arg(long, env = "HEMLI_NO_REFRESH", conflicts_with = "force_refresh")]
        no_refresh: bool,

        /// Don't store the fetched secret in the cache
        ///
        /// Fetches and prints the secret but does not cache it. Useful for
        /// one-off lookups.
        #[arg(long, env = "HEMLI_NO_STORE")]
        no_store: bool,

        /// TTL (duration) for the cached secret
        ///
        /// Sets how long the cached secret is considered valid. After this
        /// duration, the next get call will re-fetch from the source. If
        /// omitted, falls back to the TTL stored with the existing cached
        /// secret, or no expiration if none was ever set.
        ///
        /// A TTL that differs from the cached secret's replaces it, and the
        /// expiration is recalculated from when the secret was fetched, as
        /// with `hemli edit --ttl`.
        ///
        /// Accepts a human-readable duration (e.g. "2h", "30m", "1d12h")
        /// or a plain number of seconds, from 1 second up to 100 years.
        #[arg(long, value_parser = parse_ttl)]
        ttl: Option<i64>,

        /// Source command to run via sh -c
        ///
        /// The command string is passed to the system shell as "sh -c <CMD>".
        /// Supports pipes, redirects, and shell syntax. Mutually exclusive
        /// with --source-cmd.
        #[arg(long, conflicts_with = "source_cmd")]
        source_sh: Option<String>,

        /// Source command to run directly
        ///
        /// The command string is split into arguments the way a POSIX shell
        /// splits words, so single quotes, double quotes and backslashes
        /// work, and is executed directly without a shell. Variables, globs,
        /// pipes and redirects are not expanded. Use this when you don't need
        /// shell features, or have no `sh`. Mutually exclusive with
        /// --source-sh.
        #[arg(long, conflicts_with = "source_sh", value_parser = parse_source_cmd)]
        source_cmd: Option<String>,
    },

    /// Delete a secret from the cache
    ///
    /// Deleting a non-existent secret is a no-op.
    Delete {
        /// Namespace for the secret
        #[arg(short, long, env = "HEMLI_NAMESPACE")]
        namespace: String,

        /// Name of the secret
        secret: String,
    },

    /// List stored secrets
    ///
    /// Prints all cached secrets as tab-separated lines: namespace, secret
    /// name, and creation timestamp, sorted by namespace and name. Use -n to
    /// filter by namespace.
    List {
        /// Filter by namespace
        ///
        /// Only show secrets belonging to this namespace. If omitted, all
        /// namespaces are shown.
        #[arg(short, long, env = "HEMLI_NAMESPACE")]
        namespace: Option<String>,
    },

    /// Inspect a cached secret, showing full metadata as JSON
    ///
    /// Prints the complete stored secret including value, creation time,
    /// source command, source type, TTL, and expiration time. Errors if the
    /// secret is not cached. If the value cannot be decrypted with the current
    /// key, prints the metadata without it.
    Inspect {
        /// Namespace for the secret
        #[arg(short, long, env = "HEMLI_NAMESPACE")]
        namespace: String,

        /// Name of the secret
        secret: String,
    },

    /// Edit metadata of a cached secret (TTL, source command)
    ///
    /// Modifies metadata of an existing cached secret without re-fetching
    /// from the source. The secret value and creation timestamp are preserved.
    /// At least one modification flag must be provided.
    Edit {
        /// Namespace for the secret
        #[arg(short, long, env = "HEMLI_NAMESPACE")]
        namespace: String,

        /// Name of the secret
        secret: String,

        /// New TTL (duration)
        ///
        /// Replaces the existing TTL and recalculates the expiration time
        /// from the original creation timestamp. Mutually exclusive with
        /// --clear-ttl.
        ///
        /// Accepts a human-readable duration (e.g. "2h", "30m", "1d12h")
        /// or a plain number of seconds, from 1 second up to 100 years.
        #[arg(long, conflicts_with = "clear_ttl", value_parser = parse_ttl)]
        ttl: Option<i64>,

        /// Remove TTL (secret will never expire)
        ///
        /// Clears both the TTL and the expiration time so the secret never
        /// expires. Mutually exclusive with --ttl.
        #[arg(long, conflicts_with = "ttl")]
        clear_ttl: bool,

        /// New source command (sh -c)
        ///
        /// Replaces the stored source command and sets the source type to
        /// "sh". Mutually exclusive with --source-cmd.
        #[arg(long, conflicts_with = "source_cmd")]
        source_sh: Option<String>,

        /// New source command (direct)
        ///
        /// Replaces the stored source command and sets the source type to
        /// "cmd". It is split into arguments as for `hemli get --source-cmd`.
        /// Mutually exclusive with --source-sh.
        #[arg(long, conflicts_with = "source_sh", value_parser = parse_source_cmd)]
        source_cmd: Option<String>,
    },

    /// Generate shell completion scripts
    ///
    /// Prints a completion script for the given shell to stdout. Source the
    /// output in your shell profile, e.g.:
    ///
    ///   eval "$(hemli completions bash)"
    Completions {
        /// The shell to generate completions for
        shell: Shell,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_get_basic() {
        let cli = Cli::try_parse_from(["hemli", "get", "-n", "myns", "mysecret"]).unwrap();
        match cli.command {
            Command::Get {
                namespace, secret, ..
            } => {
                assert_eq!(namespace, "myns");
                assert_eq!(secret, "mysecret");
            }
            _ => panic!("expected Get"),
        }
    }

    #[test]
    fn parse_get_with_source_sh() {
        let cli =
            Cli::try_parse_from(["hemli", "get", "-n", "ns", "sec", "--source-sh", "echo hi"])
                .unwrap();
        match cli.command {
            Command::Get { source_sh, .. } => {
                assert_eq!(source_sh.as_deref(), Some("echo hi"));
            }
            _ => panic!("expected Get"),
        }
    }

    #[test]
    fn parse_get_with_source_cmd() {
        let cli = Cli::try_parse_from([
            "hemli",
            "get",
            "-n",
            "ns",
            "sec",
            "--source-cmd",
            "my-cmd arg1",
        ])
        .unwrap();
        match cli.command {
            Command::Get { source_cmd, .. } => {
                assert_eq!(source_cmd.as_deref(), Some("my-cmd arg1"));
            }
            _ => panic!("expected Get"),
        }
    }

    #[test]
    fn source_cmd_must_split() {
        for sub in ["get", "edit"] {
            for bad in ["echo 'a", "echo \"a", "", "  "] {
                let result =
                    Cli::try_parse_from(["hemli", sub, "-n", "ns", "sec", "--source-cmd", bad]);
                assert!(result.is_err(), "{sub} accepted {bad:?}");
            }
        }
    }

    #[test]
    fn source_sh_and_source_cmd_conflict() {
        let result = Cli::try_parse_from([
            "hemli",
            "get",
            "-n",
            "ns",
            "sec",
            "--source-sh",
            "echo hi",
            "--source-cmd",
            "my-cmd",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn force_refresh_and_no_refresh_conflict() {
        let result = Cli::try_parse_from([
            "hemli",
            "get",
            "-n",
            "ns",
            "sec",
            "--force-refresh",
            "--no-refresh",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn parse_get_with_ttl() {
        let cli =
            Cli::try_parse_from(["hemli", "get", "-n", "ns", "sec", "--ttl", "3600"]).unwrap();
        match cli.command {
            Command::Get { ttl, .. } => {
                assert_eq!(ttl, Some(3600));
            }
            _ => panic!("expected Get"),
        }
    }

    #[test]
    fn parse_get_with_ttl_human_duration() {
        let cli = Cli::try_parse_from(["hemli", "get", "-n", "ns", "sec", "--ttl", "2h"]).unwrap();
        match cli.command {
            Command::Get { ttl, .. } => {
                assert_eq!(ttl, Some(7200));
            }
            _ => panic!("expected Get"),
        }
    }

    #[test]
    fn parse_get_with_ttl_compound_duration() {
        // matches the "1d12h" example in help text
        let cli =
            Cli::try_parse_from(["hemli", "get", "-n", "ns", "sec", "--ttl", "1d12h"]).unwrap();
        match cli.command {
            Command::Get { ttl, .. } => {
                assert_eq!(ttl, Some(36 * 3600));
            }
            _ => panic!("expected Get"),
        }

        let cli =
            Cli::try_parse_from(["hemli", "get", "-n", "ns", "sec", "--ttl", "1h30m"]).unwrap();
        match cli.command {
            Command::Get { ttl, .. } => {
                assert_eq!(ttl, Some(5400));
            }
            _ => panic!("expected Get"),
        }
    }

    #[test]
    fn ttl_range() {
        assert_eq!(parse_ttl("1"), Ok(1));
        assert_eq!(parse_ttl("100y"), Ok(model::MAX_TTL_SECONDS));
        assert_eq!(
            parse_ttl(&model::MAX_TTL_SECONDS.to_string()),
            Ok(model::MAX_TTL_SECONDS)
        );
        for invalid in [
            "0",
            "-60",
            "500ms",
            "101y",
            "9999999999999",
            "99999999999999999999",
            "1000000y",
        ] {
            assert!(parse_ttl(invalid).is_err(), "{invalid} was accepted");
        }
    }

    #[test]
    fn edit_rejects_negative_ttl() {
        let result = Cli::try_parse_from(["hemli", "edit", "-n", "ns", "sec", "--ttl=-60"]);
        assert!(result.is_err());
    }

    #[test]
    fn parse_delete() {
        let cli = Cli::try_parse_from(["hemli", "delete", "-n", "myns", "mysecret"]).unwrap();
        match cli.command {
            Command::Delete {
                namespace, secret, ..
            } => {
                assert_eq!(namespace, "myns");
                assert_eq!(secret, "mysecret");
            }
            _ => panic!("expected Delete"),
        }
    }

    #[test]
    fn parse_list_no_namespace() {
        let cli = Cli::try_parse_from(["hemli", "list"]).unwrap();
        match cli.command {
            Command::List { namespace } => {
                assert!(namespace.is_none());
            }
            _ => panic!("expected List"),
        }
    }

    #[test]
    fn parse_list_with_namespace() {
        let cli = Cli::try_parse_from(["hemli", "list", "-n", "myns"]).unwrap();
        match cli.command {
            Command::List { namespace } => {
                assert_eq!(namespace.as_deref(), Some("myns"));
            }
            _ => panic!("expected List"),
        }
    }

    #[test]
    fn parse_inspect() {
        let cli = Cli::try_parse_from(["hemli", "inspect", "-n", "myns", "mysecret"]).unwrap();
        match cli.command {
            Command::Inspect {
                namespace, secret, ..
            } => {
                assert_eq!(namespace, "myns");
                assert_eq!(secret, "mysecret");
            }
            _ => panic!("expected Inspect"),
        }
    }

    #[test]
    fn inspect_missing_namespace_errors() {
        let result = Cli::try_parse_from(["hemli", "inspect", "mysecret"]);
        assert!(result.is_err());
    }

    #[test]
    fn parse_edit_with_ttl() {
        let cli = Cli::try_parse_from(["hemli", "edit", "-n", "myns", "mysecret", "--ttl", "7200"])
            .unwrap();
        match cli.command {
            Command::Edit {
                namespace,
                secret,
                ttl,
                clear_ttl,
                source_sh,
                source_cmd,
            } => {
                assert_eq!(namespace, "myns");
                assert_eq!(secret, "mysecret");
                assert_eq!(ttl, Some(7200));
                assert!(!clear_ttl);
                assert!(source_sh.is_none());
                assert!(source_cmd.is_none());
            }
            _ => panic!("expected Edit"),
        }
    }

    #[test]
    fn parse_edit_with_ttl_human_duration() {
        let cli = Cli::try_parse_from(["hemli", "edit", "-n", "myns", "mysecret", "--ttl", "2h"])
            .unwrap();
        match cli.command {
            Command::Edit { ttl, clear_ttl, .. } => {
                assert_eq!(ttl, Some(7200));
                assert!(!clear_ttl);
            }
            _ => panic!("expected Edit"),
        }
    }

    #[test]
    fn parse_edit_with_clear_ttl() {
        let cli = Cli::try_parse_from(["hemli", "edit", "-n", "ns", "sec", "--clear-ttl"]).unwrap();
        match cli.command {
            Command::Edit { clear_ttl, ttl, .. } => {
                assert!(clear_ttl);
                assert!(ttl.is_none());
            }
            _ => panic!("expected Edit"),
        }
    }

    #[test]
    fn edit_ttl_and_clear_ttl_conflict() {
        let result = Cli::try_parse_from([
            "hemli",
            "edit",
            "-n",
            "ns",
            "sec",
            "--ttl",
            "60",
            "--clear-ttl",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn parse_edit_with_source_sh() {
        let cli =
            Cli::try_parse_from(["hemli", "edit", "-n", "ns", "sec", "--source-sh", "echo hi"])
                .unwrap();
        match cli.command {
            Command::Edit {
                source_sh,
                source_cmd,
                ..
            } => {
                assert_eq!(source_sh.as_deref(), Some("echo hi"));
                assert!(source_cmd.is_none());
            }
            _ => panic!("expected Edit"),
        }
    }

    #[test]
    fn parse_edit_with_source_cmd() {
        let cli = Cli::try_parse_from([
            "hemli",
            "edit",
            "-n",
            "ns",
            "sec",
            "--source-cmd",
            "my-cmd arg1",
        ])
        .unwrap();
        match cli.command {
            Command::Edit {
                source_sh,
                source_cmd,
                ..
            } => {
                assert!(source_sh.is_none());
                assert_eq!(source_cmd.as_deref(), Some("my-cmd arg1"));
            }
            _ => panic!("expected Edit"),
        }
    }

    #[test]
    fn edit_source_sh_and_source_cmd_conflict() {
        let result = Cli::try_parse_from([
            "hemli",
            "edit",
            "-n",
            "ns",
            "sec",
            "--source-sh",
            "echo hi",
            "--source-cmd",
            "my-cmd",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn edit_missing_namespace_errors() {
        let result = Cli::try_parse_from(["hemli", "edit", "mysecret", "--ttl", "60"]);
        assert!(result.is_err());
    }

    #[test]
    fn missing_namespace_errors() {
        let result = Cli::try_parse_from(["hemli", "get", "mysecret"]);
        assert!(result.is_err());
    }

    #[test]
    fn log_defaults_to_error() {
        let cli = Cli::try_parse_from(["hemli", "list"]).unwrap();
        assert_eq!(cli.log, "error");
    }

    #[test]
    fn log_is_global() {
        let cli = Cli::try_parse_from(["hemli", "list", "--log", "hemli=debug"]).unwrap();
        assert_eq!(cli.log, "hemli=debug");
    }

    #[test]
    fn invalid_log_filter_errors() {
        let result = Cli::try_parse_from(["hemli", "--log", "hemli=loud", "list"]);
        assert!(result.is_err());
    }

    #[test]
    fn missing_secret_name_errors() {
        let result = Cli::try_parse_from(["hemli", "get", "-n", "ns"]);
        assert!(result.is_err());
    }
}
