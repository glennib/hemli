mod cache;
mod cli;
mod error;
mod fsutil;
mod key;
mod model;
mod source;

use std::io::IsTerminal;

use anyhow::Result;
use clap::CommandFactory;
use clap::Parser;
use clap_complete::generate;
use tracing::debug;
use tracing::instrument;
use tracing_subscriber::EnvFilter;

use crate::cache::Cache;
use crate::cli::Cli;
use crate::cli::Command;
use crate::error::HemliError;
use crate::key::KeyStore;
use crate::model::SecretMeta;
use crate::model::SourceType;

struct Ctx {
    cache: Cache,
    key_store: KeyStore,
}

impl Ctx {
    fn from_cli(cli: &Cli) -> Result<Self, HemliError> {
        let cache = Cache::new(match &cli.cache_dir {
            Some(dir) => dir.clone(),
            None => cache::default_dir()?,
        });
        let key_store = KeyStore::resolve(cli.key_store, cli.key_file.clone(), &cache)?;
        debug!(cache = %cache.dir().display(), ?key_store, "resolved storage");
        Ok(Self { cache, key_store })
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(&cli.log))
        .with_writer(std::io::stderr);
    // `with_ansi(true)` would override tracing-subscriber's NO_COLOR handling,
    // so colours are only ever switched off here.
    let subscriber = if std::io::stderr().is_terminal() {
        subscriber
    } else {
        subscriber.with_ansi(false)
    };
    subscriber.init();

    if let Command::Completions { shell } = cli.command {
        let mut cmd = Cli::command();
        generate(shell, &mut cmd, "hemli", &mut std::io::stdout());
        return Ok(());
    }

    let ctx = Ctx::from_cli(&cli)?;
    match cli.command {
        Command::Get {
            namespace,
            secret,
            force_refresh,
            no_refresh,
            no_store,
            ttl,
            source_sh,
            source_cmd,
        } => cmd_get(
            &ctx,
            &namespace,
            &secret,
            force_refresh,
            no_refresh,
            no_store,
            ttl,
            source_sh,
            source_cmd,
        )?,
        Command::Completions { .. } => unreachable!("handled above"),
        Command::Delete { namespace, secret } => cmd_delete(&ctx, &namespace, &secret)?,
        Command::List { namespace } => cmd_list(&ctx, namespace.as_deref())?,
        Command::Inspect { namespace, secret } => cmd_inspect(&ctx, &namespace, &secret)?,
        Command::Edit {
            namespace,
            secret,
            ttl,
            clear_ttl,
            source_sh,
            source_cmd,
        } => cmd_edit(
            &ctx, &namespace, &secret, ttl, clear_ttl, source_sh, source_cmd,
        )?,
    }

    Ok(())
}

fn not_found(namespace: &str, secret: &str) -> HemliError {
    HemliError::NotFound {
        namespace: namespace.to_string(),
        secret: secret.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
#[instrument(name = "get", level = "debug", skip_all, fields(%namespace, %secret))]
fn cmd_get(
    ctx: &Ctx,
    namespace: &str,
    secret: &str,
    force_refresh: bool,
    no_refresh: bool,
    no_store: bool,
    ttl: Option<i64>,
    source_sh: Option<String>,
    source_cmd: Option<String>,
) -> Result<()> {
    let key = ctx.key_store.load()?;
    let (mut meta, cached_value) = match ctx.cache.get(key.as_ref(), namespace, secret)? {
        Some(cached) => (Some(cached.meta), cached.value),
        None => (None, None),
    };

    let cli_source = match (source_sh, source_cmd) {
        (Some(sh), _) => Some((sh, SourceType::Sh)),
        (None, Some(cmd)) => Some((cmd, SourceType::Cmd)),
        (None, None) => None,
    };
    let source_changed = match (&cli_source, &meta) {
        (Some((cmd, st)), Some(m)) => {
            m.source_command.as_deref() != Some(cmd.as_str()) || m.source_type != Some(*st)
        }
        _ => false,
    };

    // Without this, a TTL changed in a script would only take effect at the
    // next fetch.
    if let (Some(ttl), Some(m), Some(_)) = (ttl, meta.as_mut(), &cached_value)
        && !force_refresh
        && !source_changed
        && m.ttl_seconds != Some(ttl)
    {
        m.ttl_seconds = Some(ttl);
        m.recalculate_expires_at()?;
        if !no_store {
            ctx.cache.set_meta(namespace, secret, m)?;
        }
        debug!(
            ttl_seconds = ttl,
            expires_at = m.expires_at.map(tracing::field::display),
            stored = !no_store,
            "applied the TTL from the command line to the cached secret"
        );
    }
    let meta = meta.as_ref();
    let cached_value = cached_value.as_deref();

    if no_refresh {
        let value = cached_value.ok_or_else(|| not_found(namespace, secret))?;
        if source_changed {
            eprintln!(
                "Warning: the cached value of '{secret}' in namespace '{namespace}' was fetched \
                 with a different source command; returning it anyway because of --no-refresh."
            );
        }
        debug!(
            expires_at = meta.and_then(|m| m.expires_at).map(tracing::field::display),
            "returning cached secret without checking expiry"
        );
        print!("{value}");
        return Ok(());
    }

    let reason = match (meta, cached_value) {
        (None, _) => "not cached",
        (Some(_), None) if key.is_none() => "no key to decrypt the cached value",
        (Some(_), None) => "cached value cannot be decrypted",
        (Some(_), Some(_)) if force_refresh => "refresh forced",
        (Some(_), Some(_)) if source_changed => "source changed",
        (Some(m), Some(_)) if m.is_expired() => "cached value expired",
        (Some(m), Some(value)) => {
            debug!(
                expires_at = m.expires_at.map(tracing::field::display),
                "returning cached secret"
            );
            print!("{value}");
            return Ok(());
        }
    };
    debug!(
        reason,
        expires_at = meta.and_then(|m| m.expires_at).map(tracing::field::display),
        "not using the cached value"
    );

    // Determine source: CLI args take priority, fall back to stored source
    let (cmd_str, src_type, source_from) = match (cli_source, meta) {
        (Some((cmd, st)), _) => (cmd, st, "command line"),
        (
            None,
            Some(SecretMeta {
                source_command: Some(cmd),
                source_type: Some(st),
                ..
            }),
        ) => (cmd.clone(), *st, "cached entry"),
        _ => return Err(HemliError::NoSource.into()),
    };

    // CLI arg takes priority, fall back to existing entry's TTL
    let (effective_ttl, ttl_from) = match (ttl, meta.and_then(|m| m.ttl_seconds)) {
        (Some(ttl), _) => (Some(ttl), Some("command line")),
        (None, Some(ttl)) => (Some(ttl), Some("cached entry")),
        (None, None) => (None, None),
    };
    // Built before fetching, so that an invalid cached TTL fails without
    // running the source.
    let new_meta = (!no_store)
        .then(|| SecretMeta::new(Some(cmd_str.clone()), Some(src_type), effective_ttl))
        .transpose()?;

    debug!(
        command = %cmd_str,
        source_type = ?src_type,
        source_from,
        "fetching secret from source"
    );
    let value = source::fetch_secret(&cmd_str, &src_type)?;

    if let Some(new_meta) = new_meta {
        let key = match key {
            Some(key) => key,
            None => ctx.key_store.load_or_create(&ctx.cache)?,
        };
        ctx.cache.set(&key, namespace, secret, &new_meta, &value)?;
        debug!(
            ttl_seconds = effective_ttl,
            ttl_from,
            expires_at = new_meta.expires_at.map(tracing::field::display),
            "stored secret in cache"
        );
    } else {
        debug!("not storing the secret");
    }

    print!("{value}");
    Ok(())
}

#[instrument(name = "delete", level = "debug", skip_all, fields(%namespace, %secret))]
fn cmd_delete(ctx: &Ctx, namespace: &str, secret: &str) -> Result<()> {
    ctx.cache.delete(namespace, secret)?;
    eprintln!("Deleted secret '{secret}' from namespace '{namespace}'");
    Ok(())
}

#[derive(serde::Serialize)]
struct InspectOutput<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<&'a str>,
    #[serde(flatten)]
    meta: &'a SecretMeta,
}

#[instrument(name = "inspect", level = "debug", skip_all, fields(%namespace, %secret))]
fn cmd_inspect(ctx: &Ctx, namespace: &str, secret: &str) -> Result<()> {
    let key = ctx.key_store.load()?;
    let cached = ctx
        .cache
        .get(key.as_ref(), namespace, secret)?
        .ok_or_else(|| not_found(namespace, secret))?;
    if cached.value.is_none() {
        eprintln!(
            "The cached value cannot be decrypted with the current key; the next `hemli get` \
             fetches it again."
        );
    }
    let output = InspectOutput {
        value: cached.value.as_deref(),
        meta: &cached.meta,
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

#[instrument(name = "edit", level = "debug", skip_all, fields(%namespace, %secret))]
fn cmd_edit(
    ctx: &Ctx,
    namespace: &str,
    secret: &str,
    ttl: Option<i64>,
    clear_ttl: bool,
    source_sh: Option<String>,
    source_cmd: Option<String>,
) -> Result<()> {
    if ttl.is_none() && !clear_ttl && source_sh.is_none() && source_cmd.is_none() {
        return Err(HemliError::NoModifications.into());
    }

    let mut meta = ctx
        .cache
        .get(None, namespace, secret)?
        .ok_or_else(|| not_found(namespace, secret))?
        .meta;

    if clear_ttl {
        meta.ttl_seconds = None;
        meta.recalculate_expires_at()?;
    } else if let Some(ttl) = ttl {
        meta.ttl_seconds = Some(ttl);
        meta.recalculate_expires_at()?;
    }

    if let Some(sh) = source_sh {
        meta.source_command = Some(sh);
        meta.source_type = Some(SourceType::Sh);
    } else if let Some(cmd) = source_cmd {
        meta.source_command = Some(cmd);
        meta.source_type = Some(SourceType::Cmd);
    }

    if !ctx.cache.set_meta(namespace, secret, &meta)? {
        return Err(not_found(namespace, secret).into());
    }
    eprintln!("Updated secret '{secret}' in namespace '{namespace}'");
    Ok(())
}

fn cmd_list(ctx: &Ctx, namespace: Option<&str>) -> Result<()> {
    for entry in ctx.cache.list()? {
        if namespace.is_some_and(|ns| ns != entry.namespace) {
            continue;
        }
        println!(
            "{}\t{}\t{}",
            entry.namespace, entry.secret, entry.meta.created_at
        );
    }
    Ok(())
}
