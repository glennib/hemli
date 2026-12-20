# hemli

hemli keeps encrypted local copies of the secrets you need for development,
and fetches them again from wherever they really live when the copies expire.

You tell hemli once how to get a secret, as a command:

```sh
hemli get -n myapp db_password --ttl 8h \
  --source-sh "gcloud secrets versions access latest --secret=db-password --project=my-project"
```

hemli runs the command, prints its output, and stores it in your cache directory,
encrypted with [age](https://age-encryption.org).
From then on, the name is enough:

```sh
hemli get -n myapp db_password
```

For the next eight hours this returns the cached value straight away, without a network call or a login prompt.
After that, the next call runs the stored `gcloud` command again by itself.

## Why it exists

Most projects need a few real secrets to run locally: a database password, an API token, a service-account key.
They live in a secret manager such as GCP Secret Manager, AWS Secrets Manager, Vault or 1Password.
Asking the secret manager every time you open a shell or start a dev server is slow,
and some of them want you to log in or approve each request.
So the values get copied into a `.env` file, where they sit in plain text, get picked up by backups and editor plugins,
and now and then end up in a commit.

hemli sits between those two.
The secret manager is still where each secret is kept and rotated, and hemli only holds a copy that expires.
The copy is encrypted on disk.
On Linux, the key it is encrypted with is held in memory by default and is gone after a reboot,
so the files in the cache directory are useless to anyone who gets hold of them later.

## What hemli doesn't do

- hemli is not a secret manager.
  It can't create, share or rotate secrets; it only copies values from a tool that can.
- It doesn't protect your secrets from programs running as you.
  Any process you start can run `hemli get`, and on Linux the default key stores let it read the key as well.
  The encryption protects the cache files when they are read somewhere else: in a backup, on a copy of your disk,
  or on Linux after a reboot.
  Nor does it check a cached secret's source command before running it again when the copy expires,
  so anyone who can write to the cache directory can make hemli run a command of their choosing.
  `hemli inspect` shows the stored command.
  A `get` that passes the source, as the script in [In a project](#in-a-project) does, runs that one instead.
- It doesn't hide what you have cached.
  The namespace, name, TTL and source command of each secret are stored in plain text next to the encrypted value.
  That is what lets `hemli list` work without the key,
  and it is why a source command should fetch a secret rather than contain one.
- It is made for one person's machine, not for CI or production.
- It doesn't set environment variables or start your program.
  It prints one value to stdout, and you decide which command gets it,
  for example with a small script or with [envoke](https://github.com/glennib/envoke)
  (see [In a project](#in-a-project)).

## Installing

With [mise](https://mise.jdx.dev):

```sh
mise use -g github:glennib/hemli
```

With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall), or from source with cargo:

```sh
cargo binstall hemli-cli
cargo install hemli-cli
```

Prebuilt binaries for Linux, macOS and Windows are on the [releases page](https://github.com/glennib/hemli/releases).

## Using it

### Getting a secret

Every secret has a name and belongs to a namespace, usually one per project.
The same name in two namespaces is two separate secrets.
You can pass the namespace with `-n` each time, or set `HEMLI_NAMESPACE` once for the project.

The first `get` of a secret needs a source.
`--source-sh` runs the command with `sh -c`, so quotes, pipes and `$VARIABLES` work as they would in your shell.
`--source-cmd` splits the command into arguments the way a shell would, so quotes and backslashes work,
and runs it without a shell, so `$VARIABLES`, globs and pipes don't.
On Windows, `--source-sh` needs an `sh` on the `PATH`, such as the one that comes with Git for Windows.

hemli removes leading and trailing whitespace from the command's output,
and prints the value without a trailing newline.
If the command fails, `hemli get` fails too and shows what the command wrote to stderr.

A few sources, for different secret managers:

```sh
# GCP Secret Manager
hemli get -n myapp db_password --ttl 1h \
  --source-sh "gcloud secrets versions access latest --secret=db-password --project=my-project"

# AWS Secrets Manager
hemli get -n myapp api_key --ttl 1h \
  --source-sh "aws secretsmanager get-secret-value --secret-id my-secret --query SecretString --output text"

# HashiCorp Vault
hemli get -n myapp db_password --ttl 30m \
  --source-sh "vault kv get -field=password secret/myapp/db"

# 1Password
hemli get -n myapp api_token --ttl 2h \
  --source-sh "op read 'op://vault/item/field'"
```

### Expiry and refreshing

`--ttl` takes a duration like `30m`, `8h` or `1d12h`, or a number of seconds, from 1 second up to 100 years.
Once a secret's TTL has passed, the next `get` runs its stored source command again and caches the new value.
A `get` with a different `--ttl` replaces the cached secret's TTL, counted from when the secret was fetched.
A secret cached without a TTL stays cached until you delete it or hemli loses its key.

If you have rotated a secret and don't want to wait for the TTL, fetch it again right away:

```sh
hemli get -n myapp db_password --force-refresh
```

If you are offline and an expired copy is good enough, use it without asking the secret manager:

```sh
hemli get -n myapp db_password --no-refresh
```

To look up a secret once without caching it, pass `--no-store`.

### In a project

Give a secret only to the command that needs it.
It is tempting to export secrets into your shell so they are always there, with direnv,
mise's `[env]` or by sourcing a `.env` file.
But then every command you start from that shell gets them,
and they are still there after you have moved on to something else.
A shell that kept the production database password after you switched to local can run a migration against production.

A small script in the project can fetch the secret and start the command with it.
The variable lives in the script's process and the command it starts, and nowhere else:

```sh
#!/bin/sh
# bin/dev: run the dev server with the database password from the secret manager
set -e
# Assign and export separately: `export VAR="$(...)"` hides a failing hemli from set -e.
DATABASE_PASSWORD="$(hemli get -n myapp db_password --ttl 8h \
  --source-sh 'gcloud secrets versions access latest --secret=db-password --project=my-project')"
export DATABASE_PASSWORD
exec npm run dev "$@"
```

Passing the source on every call costs nothing,
because hemli only runs it when there is no cached copy or the copy has expired.
If you change the source, say to point at another project, the next call fetches the secret again with the new one.
Anyone who checks out the project and has access to the secret manager can run `bin/dev` as it is.

When a project needs several secrets, or different values per environment,
[envoke](https://github.com/glennib/envoke) does the rest of the job.
It builds environment variables from literals, commands and templates for each environment you define,
and `envoke exec` runs a single command with them,
so they never reach your shell. hemli caches and encrypts the secrets; envoke decides which command gets them.
In `envoke.yaml`, read a secret through hemli with a `sh` source,
and use one namespace per environment so that the staging and production copies stay apart:

```yaml
variables:
  DATABASE_PASSWORD:
    envs:
      local:
        literal: devpassword
      staging:
        sh: >-
          hemli get -n myapp-staging db_password --ttl 8h
          --source-sh 'gcloud secrets versions access latest --secret=db-password --project=my-staging-project'
      production:
        sh: >-
          hemli get -n myapp-production db_password --ttl 8h
          --source-sh 'gcloud secrets versions access latest --secret=db-password --project=my-production-project'
```

```sh
envoke exec staging -- npm run dev
```

### Looking after the cache

```sh
# List cached secrets: namespace, name and when they were fetched
hemli list
hemli list -n myapp

# Show everything stored about a secret, including the decrypted value, as JSON
hemli inspect -n myapp db_password

# Change the TTL or the source command without fetching the secret again
hemli edit -n myapp db_password --ttl 12h
hemli edit -n myapp db_password --source-sh "vault kv get -field=password secret/myapp/db"

# Forget a secret
hemli delete -n myapp db_password
```

`hemli --help` and `hemli <command> --help` describe every option.
`hemli completions <shell>` prints a completion script for bash, zsh, fish, elvish or PowerShell.

## Where hemli keeps things

Each cached secret is one JSON file in hemli's cache directory: `~/.cache/hemli` on Linux,
`~/Library/Caches/hemli` on macOS and `%LOCALAPPDATA%\hemli` on Windows.
You can move it with `--cache-dir` or `HEMLI_CACHE_DIR`.
The directory has a [`CACHEDIR.TAG`](https://bford.info/cachedir/) file, so `tar`,
`borg` and `restic` leave it out of backups when run with `--exclude-caches`.

hemli creates its own age key the first time it stores a secret.
On Linux it keeps the key in the kernel's keyring for your user,
or in `$XDG_RUNTIME_DIR` in containers where the kernel keyring is blocked.
Both are in memory only, so after a reboot the first `get` of each secret fetches it again.
On macOS the key goes in the Keychain and on Windows in the Credential Manager, where it survives reboots.
If you'd rather keep the key across reboots on Linux too, use `--key-store keyring`
(it needs a Secret Service provider such as gnome-keyring or KWallet) or `--key-store file`.

If the key is lost or replaced, hemli treats the cached values as missing
and fetches them again with their stored source commands.
There is nothing to repair.

## Developing

The project uses [mise](https://mise.jdx.dev) to run its tasks.
`mise run ci` runs the same checks as CI: formatting, clippy, the tests and a build.
`cargo nextest run -- --ignored` runs the tests that use the real OS key stores.
Pass `--log debug` or set `HEMLI_LOG=debug` to see what hemli is doing.

## License

MIT OR Apache-2.0
