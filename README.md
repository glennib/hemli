# hemli

A secret management CLI tool for local development. hemli fetches secrets on-demand from external providers via shell commands and caches them as age-encrypted files, with the private key in a key store of your choice.

## Installation

### With mise (recommended)

```sh
mise use -g github:glennib/hemli
```

### With cargo-binstall

```sh
cargo binstall hemli-cli
```

### With mise from crates.io

```sh
mise use -g cargo:hemli-cli
```

### From source

```sh
cargo install --path .
```

## Quick start

```sh
# Fetch a secret and cache it
hemli get -n myapp db_password --source-sh "vault kv get -field=password secret/myapp/db"

# Retrieve cached secret (no external call)
hemli get -n myapp db_password

# List all cached secrets
hemli list

# Inspect a cached secret's metadata
hemli inspect -n myapp db_password

# Edit metadata of a cached secret
hemli edit -n myapp db_password --ttl 2h

# Delete a cached secret
hemli delete -n myapp db_password
```

## Commands

<!-- BEGIN GENERATED HELP -->

### `hemli`

```
Secret management CLI for local development

hemli fetches secrets on-demand from external providers via shell commands and caches them as age-encrypted files. Secrets are organized by namespace and automatically re-fetched when their TTL expires.

hemli generates the private key that encrypts the cache itself and keeps it in the key store selected by --key-store. If the key store is empty, or holds something other than a key, hemli writes a new key there; values cached under the old key are then fetched again with their stored source command. A key file given with --key-file is the exception: hemli creates it if it is missing, but never overwrites it.

Usage: hemli [OPTIONS] <COMMAND>

Commands:
  get          Get a secret, fetching from source if needed
  delete       Delete a secret from the cache
  list         List stored secrets
  inspect      Inspect a cached secret, showing full metadata as JSON
  edit         Edit metadata of a cached secret (TTL, source command)
  completions  Generate shell completion scripts
  help         Print this message or the help of the given subcommand(s)

Options:
      --key-store <KEY_STORE>
          Where to keep the private key that encrypts the cache

          Possible values:
          - auto:    kernel on Linux, falling back to runtime if the kernel keyring is unavailable (e.g. in a container); keyring on macOS and Windows
          - kernel:  The Linux kernel's per-user keyring: in memory, shared by the user's processes, gone after a reboot
          - runtime: key.txt under $XDG_RUNTIME_DIR/hemli: in memory (tmpfs), gone after logout or reboot
          - keyring: The OS keystore: Keychain on macOS, Credential Manager on Windows, Secret Service (D-Bus) on Linux
          - file:    A file: the one given by --key-file, or key.txt in the cache directory
          
          [env: HEMLI_KEY_STORE=]
          [default: auto]

      --key-file <KEY_FILE>
          Key file to use; implies --key-store file
          
          The file must either not exist yet, in which case hemli creates it, or contain an age post-quantum identity (AGE-SECRET-KEY-PQ-1...). hemli never overwrites it.
          
          [env: HEMLI_KEY_FILE=]

      --cache-dir <CACHE_DIR>
          Directory for the encrypted cache [default: the OS cache directory, e.g. ~/.cache/hemli]
          
          [env: HEMLI_CACHE_DIR=]

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Repository: https://github.com/glennib/hemli
```

### `hemli get`

```
Get a secret, fetching from source if needed

Checks the cache first. If the secret is missing or expired, fetches it from the source command, stores the result in the cache, and prints the value to stdout.

When a secret is stored with a source command, subsequent calls will automatically re-fetch using that stored source when the TTL expires -- no need to pass --source-sh/--source-cmd again.

Usage: hemli get [OPTIONS] --namespace <NAMESPACE> <SECRET>

Arguments:
  <SECRET>
          Name of the secret
          
          The identifier for this secret within its namespace.

Options:
  -n, --namespace <NAMESPACE>
          Namespace for the secret
          
          Groups secrets by project or environment. Secrets with the same name in different namespaces are independent.
          
          [env: HEMLI_NAMESPACE=]

      --force-refresh
          Force refresh from source even if cached
          
          Re-fetches the secret from the source command regardless of whether a valid cached value exists. Mutually exclusive with --no-refresh.
          
          [env: HEMLI_FORCE_REFRESH=]

      --no-refresh
          Only return cached value, never refresh
          
          Returns the cached secret even if expired. Errors if no cached value exists. Mutually exclusive with --force-refresh.
          
          [env: HEMLI_NO_REFRESH=]

      --no-store
          Don't store the fetched secret in the cache
          
          Fetches and prints the secret but does not cache it. Useful for one-off lookups.
          
          [env: HEMLI_NO_STORE=]

      --ttl <TTL>
          TTL (duration) for the cached secret
          
          Sets how long the cached secret is considered valid. After this duration, the next get call will re-fetch from the source. If omitted, falls back to the TTL stored with the existing cached secret, or no expiration if none was ever set.
          
          Accepts a human-readable duration (e.g. "2h", "30m", "1d12h") or a plain number of seconds.

      --source-sh <SOURCE_SH>
          Source command to run via sh -c
          
          The command string is passed to the system shell as "sh -c <CMD>". Supports pipes, redirects, and shell syntax. Mutually exclusive with --source-cmd.

      --key-store <KEY_STORE>
          Where to keep the private key that encrypts the cache

          Possible values:
          - auto:    kernel on Linux, falling back to runtime if the kernel keyring is unavailable (e.g. in a container); keyring on macOS and Windows
          - kernel:  The Linux kernel's per-user keyring: in memory, shared by the user's processes, gone after a reboot
          - runtime: key.txt under $XDG_RUNTIME_DIR/hemli: in memory (tmpfs), gone after logout or reboot
          - keyring: The OS keystore: Keychain on macOS, Credential Manager on Windows, Secret Service (D-Bus) on Linux
          - file:    A file: the one given by --key-file, or key.txt in the cache directory
          
          [env: HEMLI_KEY_STORE=]
          [default: auto]

      --source-cmd <SOURCE_CMD>
          Source command to run directly
          
          The command string is split on whitespace and executed directly without a shell. Use this when you don't need shell features. Mutually exclusive with --source-sh.

      --key-file <KEY_FILE>
          Key file to use; implies --key-store file
          
          The file must either not exist yet, in which case hemli creates it, or contain an age post-quantum identity (AGE-SECRET-KEY-PQ-1...). hemli never overwrites it.
          
          [env: HEMLI_KEY_FILE=]

      --cache-dir <CACHE_DIR>
          Directory for the encrypted cache [default: the OS cache directory, e.g. ~/.cache/hemli]
          
          [env: HEMLI_CACHE_DIR=]

  -h, --help
          Print help (see a summary with '-h')
```

<!-- END GENERATED HELP -->

## How secrets are stored

hemli keeps one JSON file per cached secret in its cache directory: `~/.cache/hemli` on Linux, `~/Library/Caches/hemli` on macOS and `%LOCALAPPDATA%\hemli` on Windows (override with `--cache-dir` or `HEMLI_CACHE_DIR`).
The directory carries a [`CACHEDIR.TAG`](https://bford.info/cachedir/), so backup tools that honour it (`tar`, `borg` and `restic` with `--exclude-caches`) skip it.

Only the value is encrypted, with [age](https://age-encryption.org); the metadata, including the source command, is plain text:

```json
{
  "namespace": "myapp",
  "secret": "db_password",
  "created_at": "2025-01-15T10:30:00Z",
  "source_command": "vault kv get -field=password secret/myapp/db",
  "source_type": "sh",
  "ttl_seconds": 3600,
  "expires_at": "2025-01-15T11:30:00Z",
  "value": "-----BEGIN AGE ENCRYPTED FILE-----\n...\n-----END AGE ENCRYPTED FILE-----\n"
}
```

So `list` and `edit` work without the key, and when the key is lost (see below) `get` can fetch the value again without `--source-sh`/`--source-cmd`.
Keep secrets out of source commands: read them from the provider, not from the command line.
The encrypted part also contains the namespace, name and creation time, so a value copied into another secret's file does not decrypt as that secret.

`hemli inspect` prints the metadata and the decrypted value.

### The private key

hemli generates the age private key (a post-quantum `AGE-SECRET-KEY-PQ-1…` identity) itself and keeps it in the key store chosen with `--key-store` or `HEMLI_KEY_STORE`:

| Key store | Where the key lives | Platforms |
| --- | --- | --- |
| `auto` (default) | `kernel` on Linux, or `runtime` if the kernel keyring is unavailable (Docker's default seccomp profile blocks it); `keyring` on macOS and Windows | all |
| `kernel` | The kernel's per-user keyring (`@u`), as `hemli:age-identity`. In memory, readable by your processes in every session (terminals, tmux, systemd user units), gone after a reboot | Linux |
| `runtime` | `$XDG_RUNTIME_DIR/hemli/key.txt`. On a tmpfs, gone after logout or reboot | Linux and other systems that set `XDG_RUNTIME_DIR` |
| `keyring` | The OS keystore: Keychain on macOS, Credential Manager on Windows, Secret Service (D-Bus) on Linux | all |
| `file` | `key.txt` in the cache directory, or the file given with `--key-file` / `HEMLI_KEY_FILE` | all |

With `kernel` and `runtime`, cached values are unreadable after a reboot, so the first `get` of each secret runs its stored source command again.
On Linux, `keyring` needs a running Secret Service provider (gnome-keyring, KWallet, KeePassXC), which is why it is not the default there.

hemli considers the key store its own.
If it is empty, or holds something other than an age post-quantum identity, the next command that stores a secret writes a new key there.
A file given with `--key-file` is the exception: hemli creates it if it does not exist, but refuses to use or overwrite a file that does not contain such an identity.

A cached value that does not decrypt with the current key, for example after a reboot or after switching key stores, is treated as not cached: `get` fetches it again with the stored source command and overwrites it.

## Namespacing

Namespaces let you group secrets by project or environment. Secrets with the same name in different namespaces are independent.

```sh
hemli get -n project-a api_key --source-sh "..."
hemli get -n project-b api_key --source-sh "..."  # independent secret
```

## Provider examples

### Google Cloud Secret Manager

```sh
hemli get -n myapp db_password \
  --source-sh "gcloud secrets versions access latest --secret=db-password --project=my-project" \
  --ttl 1h
```

### AWS Secrets Manager

```sh
hemli get -n myapp api_key \
  --source-sh "aws secretsmanager get-secret-value --secret-id my-secret --query SecretString --output text" \
  --ttl 1h
```

### HashiCorp Vault

```sh
hemli get -n myapp db_password \
  --source-sh "vault kv get -field=password secret/myapp/db" \
  --ttl 30m
```

### 1Password CLI

```sh
hemli get -n myapp api_token \
  --source-sh "op read 'op://vault/item/field'" \
  --ttl 2h
```

### Environment variable passthrough

```sh
hemli get -n myapp some_secret --source-sh "printenv SOME_SECRET"
```

## Development

```sh
# Format
cargo fmt

# Lint
cargo clippy --all-targets --all-features -- -D warnings

# Run unit tests
cargo nextest run

# Run the tests that use the real OS key stores
cargo nextest run -- --ignored

# Full CI pipeline
mise run ci
```

## Logging

hemli uses `tracing` for internal logging, output to stderr. Set the `RUST_LOG` environment variable to control verbosity:

```sh
RUST_LOG=debug hemli get -n myapp secret_name
```

## License

MIT OR Apache-2.0
