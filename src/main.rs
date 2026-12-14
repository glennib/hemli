mod cache;
mod cli;
mod error;
mod fsutil;
mod key;
mod model;
mod source;

use anyhow::Result;
use clap::CommandFactory;
use clap::Parser;
use clap_complete::generate;
use tracing::debug;
use tracing_subscriber::EnvFilter;

use crate::cache::Cache;
use crate::cli::Cli;
use crate::cli::Command;
use crate::error::HemliError;
use crate::key::KeyStore;
use crate::model::SourceType;
use crate::model::StoredSecret;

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
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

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
    let existing = match &key {
        Some(key) => ctx.cache.get(key, namespace, secret)?,
        None => None,
    };

    if no_refresh {
        let entry = existing.ok_or_else(|| not_found(namespace, secret))?;
        print!("{}", entry.value);
        return Ok(());
    }

    let needs_refresh =
        force_refresh || existing.is_none() || existing.as_ref().is_some_and(|e| e.is_expired());

    if !needs_refresh {
        let entry = existing.unwrap();
        debug!("returning cached secret");
        print!("{}", entry.value);
        return Ok(());
    }

    // Determine source: CLI args take priority, fall back to stored source
    let (cmd_str, src_type) = if let Some(ref sh) = source_sh {
        (sh.clone(), SourceType::Sh)
    } else if let Some(ref cmd) = source_cmd {
        (cmd.clone(), SourceType::Cmd)
    } else if let Some(ref entry) = existing {
        match (&entry.source_command, &entry.source_type) {
            (Some(cmd), Some(st)) => (cmd.clone(), *st),
            _ => return Err(HemliError::NoSource.into()),
        }
    } else {
        return Err(HemliError::NoSource.into());
    };

    debug!(command = %cmd_str, source_type = ?src_type, "fetching secret from source");
    let value = source::fetch_secret(&cmd_str, &src_type)?;

    // Determine TTL: CLI arg takes priority, fall back to existing entry's TTL
    let effective_ttl = ttl.or_else(|| existing.as_ref().and_then(|e| e.ttl_seconds));

    let stored = StoredSecret::new(value.clone(), Some(cmd_str), Some(src_type), effective_ttl);

    if !no_store {
        let key = match key {
            Some(key) => key,
            None => ctx.key_store.load_or_create(&ctx.cache)?,
        };
        ctx.cache.set(&key, namespace, secret, &stored)?;
        debug!("stored secret in cache");
    }

    print!("{}", value);
    Ok(())
}

fn cmd_delete(ctx: &Ctx, namespace: &str, secret: &str) -> Result<()> {
    ctx.cache.delete(namespace, secret)?;
    eprintln!("Deleted secret '{secret}' from namespace '{namespace}'");
    Ok(())
}

fn cmd_inspect(ctx: &Ctx, namespace: &str, secret: &str) -> Result<()> {
    let key = ctx
        .key_store
        .load()?
        .ok_or_else(|| not_found(namespace, secret))?;
    let stored = ctx
        .cache
        .get(&key, namespace, secret)?
        .ok_or_else(|| not_found(namespace, secret))?;
    println!("{}", serde_json::to_string_pretty(&stored)?);
    Ok(())
}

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

    let key = ctx
        .key_store
        .load()?
        .ok_or_else(|| not_found(namespace, secret))?;
    let mut stored = ctx
        .cache
        .get(&key, namespace, secret)?
        .ok_or_else(|| not_found(namespace, secret))?;

    if clear_ttl {
        stored.ttl_seconds = None;
        stored.recalculate_expires_at();
    } else if let Some(ttl) = ttl {
        stored.ttl_seconds = Some(ttl);
        stored.recalculate_expires_at();
    }

    if let Some(sh) = source_sh {
        stored.source_command = Some(sh);
        stored.source_type = Some(SourceType::Sh);
    } else if let Some(cmd) = source_cmd {
        stored.source_command = Some(cmd);
        stored.source_type = Some(SourceType::Cmd);
    }

    ctx.cache.set(&key, namespace, secret, &stored)?;
    eprintln!("Updated secret '{secret}' in namespace '{namespace}'");
    Ok(())
}

fn cmd_list(ctx: &Ctx, namespace: Option<&str>) -> Result<()> {
    let Some(key) = ctx.key_store.load()? else {
        return Ok(());
    };
    for entry in ctx.cache.list(&key)? {
        if namespace.is_some_and(|ns| ns != entry.namespace) {
            continue;
        }
        println!(
            "{}\t{}\t{}",
            entry.namespace, entry.secret, entry.stored.created_at
        );
    }
    Ok(())
}
