use std::process::Command;
use std::time::Instant;

use tracing::debug;
use tracing::trace;

use crate::error::HemliError;
use crate::model::SourceType;

pub fn fetch_secret(command: &str, source_type: &SourceType) -> Result<String, HemliError> {
    let started = Instant::now();
    let output = match source_type {
        SourceType::Sh => Command::new("sh").arg("-c").arg(command).output()?,
        SourceType::Cmd => {
            let parts = shell_words::split(command).map_err(|e| {
                HemliError::SourceFailed(format!("cannot split the command into arguments: {e}"))
            })?;
            let Some((program, args)) = parts.split_first() else {
                return Err(HemliError::SourceFailed("empty command".into()));
            };
            Command::new(program).args(args).output()?
        }
    };
    debug!(
        status = %output.status,
        elapsed = ?started.elapsed(),
        stdout_bytes = output.stdout.len(),
        "source command finished"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(HemliError::SourceFailed(format!(
            "command exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }
    if !stderr.trim().is_empty() {
        trace!(stderr = %stderr.trim(), "source command wrote to stderr");
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_echo() {
        let result = fetch_secret("echo hello", &SourceType::Sh).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn cmd_echo() {
        let result = fetch_secret("echo hello", &SourceType::Cmd).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn cmd_quoted_argument() {
        let result = fetch_secret(r#"printf %s|%s 'a b' "c  d""#, &SourceType::Cmd).unwrap();
        assert_eq!(result, "a b|c  d");
    }

    #[test]
    fn cmd_unbalanced_quote() {
        match fetch_secret("echo 'a", &SourceType::Cmd) {
            Err(HemliError::SourceFailed(msg)) => assert!(msg.contains("split")),
            other => panic!("expected SourceFailed, got {other:?}"),
        }
    }

    #[test]
    fn cmd_empty() {
        assert!(fetch_secret("  ", &SourceType::Cmd).is_err());
    }

    #[test]
    fn sh_failure() {
        let result = fetch_secret("exit 1", &SourceType::Sh);
        assert!(result.is_err());
        match result.unwrap_err() {
            HemliError::SourceFailed(_) => {}
            other => panic!("expected SourceFailed, got {other:?}"),
        }
    }

    #[test]
    fn cmd_failure() {
        let result = fetch_secret("false", &SourceType::Cmd);
        assert!(result.is_err());
    }

    #[test]
    fn whitespace_trimming() {
        let result = fetch_secret("echo '  hello  '", &SourceType::Sh).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn sh_multiword_output() {
        let result = fetch_secret("echo 'hello world'", &SourceType::Sh).unwrap();
        assert_eq!(result, "hello world");
    }
}
