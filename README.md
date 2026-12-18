# isanager

Manage your docker compose services.

Start, stop, update and inspect the docker compose services declared in one config file. One by one, by group, or all together.

This is the Rust rewrite of the original Python isanager. Where it behaves differently, [docs/decisions.md](docs/decisions.md) explains what changed and why.

## Compatibility

- Linux only.
- Needs `docker` with the Compose v2 plugin (`docker compose`) on `PATH`. isanager only runs the `docker` command, it never talks to the Docker socket.

## Installation

### From a release

Each [GitHub release](https://github.com/isama92/isanager/releases) has a Linux x86_64 binary, `isanager-v<version>-x86_64-unknown-linux-gnu.tar.gz`, with a `.sha256` file next to it. Download both into a folder, then:

```bash
sha256sum -c isanager-*.tar.gz.sha256
tar -xzf isanager-*.tar.gz
install -Dm755 isanager ~/.local/bin/isanager
```

Any folder on your `PATH` works instead of `~/.local/bin`.

### Updating

Once a release binary is installed, update it with:

```bash
sudo isanager self-update
```

It asks GitHub for the latest release and stops with `isanager <version> is up to date` when there is nothing newer. Otherwise it downloads the tarball and its `.sha256`, checks the checksum, unpacks it and replaces the running binary in one step, then prints `isanager updated from <old> to <new>`. It needs `curl`, `tar` and `sha256sum`, which Debian and Ubuntu ship by default.

- Use `sudo` when the binary is in a folder only root can write, such as `/usr/local/bin`. Without it, isanager stops with `cannot replace <path>: Permission denied (os error 13), run: sudo isanager self-update` and leaves the binary as it was. For a binary in your own folder (for example `~/.local/bin`), run it without `sudo`.
- It never reads your configuration, so it works the same under `sudo`.
- The checksum comes from the same release, so it catches a broken download, not a tampered release. Downloads go over HTTPS from this repository's GitHub releases only.
- Only the Linux x86_64 binary is published. On other machines it stops with `no release binary for <arch>, build from source`.

### From source

Install [rustup](https://rustup.rs). The repository pins its Rust version in `rust-toolchain.toml`, and rustup installs that version on the first build. Then, from a clone of this repository:

```bash
cargo install --locked --path .
```

This puts the `isanager` binary in `~/.cargo/bin`, which rustup adds to your `PATH`. Run the same command again to update it (`self-update` would replace a source build with the release binary).

## Configuration

isanager reads its files from one config directory, the first of:

1. `$ISANAGER_CONFIG_DIR`, if set and not empty
2. `$XDG_CONFIG_HOME/isanager`, if `XDG_CONFIG_HOME` is set to an absolute path
3. `$HOME/.config/isanager`

The current directory is never used, so isanager works the same from anywhere. `isanager.ini` always lives in this directory. The service list is `config.yaml` next to it, unless `config_file` in `isanager.ini` points somewhere else (see [Keeping the service list in a repo](#keeping-the-service-list-in-a-repo)). Create the directory and copy the examples into it:

```bash
mkdir -p ~/.config/isanager
cp config.yaml.example ~/.config/isanager/config.yaml
cp isanager.ini.example ~/.config/isanager/isanager.ini
```

### `config.yaml`

The list of services. Each service has:

| Field | Required | Meaning |
|---|---|---|
| `code` | yes | The name used on the command line. |
| `path` | yes | The folder holding the service's compose file. docker runs there. |
| `name` | no | Shown in output instead of the code. Defaults to the code. |
| `group` | no | Used with `-g` to target several services at once. |
| `priority` | no | A whole number that sets the start order: lower numbers start first, services without one start last (see [Start and stop order](#start-and-stop-order)). |
| `disabled` | no | `true` to keep the entry in the file but ignore it everywhere (see [Disabled services](#disabled-services)). Defaults to `false`. |
| `build` | no | `true` when the service builds an image from a Dockerfile: `update` then also rebuilds it from fresh base images (see [Locally built images](#locally-built-images)). Defaults to `false`. |

```yaml
services:
  - code: nextcloud
    path: '/srv/docker/nextcloud'
    name: 'Nextcloud'
    group: cloud
  - code: gitea
    path: '${SERVICES_DIR}/gitea'
```

- `code` and `group` are matched case insensitively, so `isanager up Gitea` finds `gitea`. Output keeps the text as written.
- A path can contain `${VAR}` or `$VAR`, replaced with the value of the environment variable `VAR`. Variable names use ASCII letters, digits and underscores (for `$VAR`, not starting with a digit). A variable that is not set fails that service with `environment variable 'VAR' is required, used in '<path>'` (in `status`, an error row `missing env var VAR`), and the other services still run.
- After expansion, an **absolute path** is used as it is. A **relative path** starts from a folder set in `isanager.ini` (see [Where relative paths start](#where-relative-paths-start)).
- When a service folder is not found, `level = debug` shows the full path isanager tried and what it was resolved from.
- The file is YAML 1.2: `yes`, `no`, `on` and `off` are plain strings, and a duplicated key is an error ([docs/decisions.md](docs/decisions.md) D21).

### Locally built images

A compose service with `build:` gets its image from a Dockerfile instead of a registry. `docker compose pull` skips it, and the recreate of `update` rebuilds it from the layer cache, so a new base image pushed under the same tag (for example a security fix in `alpine:3.25`) never arrives. Add `build: true` to such a service:

```yaml
  - code: mail
    path: mail
    build: true
```

`isanager update mail` then runs, in the service's folder:

1. `docker compose pull`, which pulls the images that are not built and skips the others
2. `docker compose build --pull --no-cache`, which pulls the base images again and rebuilds every layer
3. `docker compose up -d --force-recreate`, so the stack is recreated once, with both the pulled and the rebuilt images

Each step runs only when the previous one succeeded. A failed pull or build fails the service, and its containers are not touched. Everything else is as for any `update`: the next service still runs, the summary line lists the failures and `docker image prune -f` runs once at the end. Only `update` builds: `recreate` and `up` start from the images already there, as before. `build` must be `true` or `false`; leaving it out means `false`.

### Rebooting the server

To stop everything before a reboot and start again only what was running:

```bash
isanager suspend   # before the reboot
isanager resume    # after the reboot
```

- `suspend` checks which services run (`up` or `restarting`, as in `status`), saves their codes to `~/.local/state/isanager/suspended` (or `$XDG_STATE_HOME/isanager/suspended`), prints `saved 3 running services: …` and then runs `down` on every service, the ones with the lowest `priority` last.
- If nothing runs, `suspend` warns `nothing is running: the saved list is kept and nothing is stopped` and does nothing, so running it twice never loses the list. When something runs, it replaces the previous list.
- `resume` runs `up` only on the saved services, the lowest `priority` first, and deletes the list. Services that fail to start stay in the list, so running `resume` again retries them. A saved service that is no longer in `config.yaml` or is now disabled is skipped with a warning. With no saved list, or when every saved service was skipped, it prints `nothing to resume`.
- A service whose state `suspend` cannot read is not saved, and the run exits with 1 after a warning.

### Disabled services

Add `disabled: true` to a service to switch it off without deleting its entry:

```yaml
  - code: jellyfin
    path: jellyfin
    disabled: true
```

isanager then behaves as if the entry were not in the file: `up -a`, `down -a`, groups and `status` skip it, `isanager up jellyfin` fails with `Service code 'jellyfin' does not exist`, and its other fields are not checked, so it can be left half edited. `disabled` must be `true` or `false`; leaving it out means `false`. With `level = debug`, each skipped entry is logged as `ignoring disabled service <name>`.

Disabling a service does not stop it. To find disabled services that still run, use `isanager check-disabled`: it shows the `status` table for the disabled services only, then one line such as `1 disabled service is running: Jellyfin` or `no disabled service is running`. It exits with 1 when a disabled service runs or could not be checked, so it also works from cron:

```bash
isanager check-disabled > /dev/null || echo "a disabled service is still running"
```

### Start and stop order

When a command runs several services (`-a`, `-g`, or several codes), `priority` decides the order:

- `up`, `recreate` and `update` go from the lowest `priority` to the highest, then the services without a `priority`.
- `down` goes the other way round: services without a `priority` first, then from the highest to the lowest. Whatever started first stops last.
- Services with the same `priority` keep the order they have in `config.yaml`.

So give the things others depend on the lowest numbers:

```yaml
services:
  - code: postgres
    path: postgres
    priority: 1
  - code: traefik
    path: traefik
    priority: 1
  - code: nextcloud
    path: nextcloud
    priority: 2
  - code: metube
    path: metube        # no priority: starts last, stops first
```

`isanager up -a` starts postgres and traefik, then nextcloud, then metube. `isanager down -a` stops metube, then nextcloud, then postgres and traefik. `priority` must be a whole number (negative is fine), anything else stops isanager with exit code 2 (except on a disabled service, whose fields are not checked). With `level = debug`, isanager logs the `run order:` it uses. `status` always lists services in `config.yaml` order.

### `isanager.ini`

Optional. Sets the log level, where the service list lives and where relative service paths start:

```ini
[logging]
level = error

[services]
config_file = ${SERVICES_DIR}/isanager.yaml
base_dir = ${SERVICES_DIR}
```

- `level` is one of `error` (the default), `warning`, `info` or `debug`. Logs go to stderr.
- `config_file` is the service list to read instead of `config.yaml` in the config directory. It is the path of the **file itself**, including its name, not of its folder: `config_file = /var/Dev/nas-services/config.yaml`. Any file name works. Pointing it at a folder stops isanager with `cannot read <folder>: Is a directory` (exit code 2).
- `base_dir` is the folder relative service paths start from.
- `config_file` and `base_dir` can use `${VAR}` and `$VAR` like a service path, and must be absolute once expanded, otherwise isanager stops with exit code 2. An empty value is the same as leaving the line out.
- Lines starting with `;` or `#` are comments. A line isanager cannot read is skipped with a warning.

### Where relative paths start

A service `path` that starts with `/` (after expanding variables) is always used exactly as written. For a relative path such as `path: metube`, isanager picks the starting folder like this:

1. `base_dir`, if you set it.
2. Otherwise the folder that holds `config_file`, if you set it.
3. Otherwise the folder you run isanager from. This is rarely what you want, because the same entry then points somewhere else depending on where you are.

| You set in `isanager.ini` | Service list read from | `path: metube` points to |
|---|---|---|
| nothing | `~/.config/isanager/config.yaml` | `./metube`, from wherever you run isanager |
| `base_dir = /var/docker` | `~/.config/isanager/config.yaml` | `/var/docker/metube` |
| `config_file = /srv/repo/isanager.yaml` | `/srv/repo/isanager.yaml` | `/srv/repo/metube` |
| both of the above | `/srv/repo/isanager.yaml` | `/var/docker/metube` |

To check what isanager decided, set `level = debug`: it prints `config_file:` and `base_dir:` at startup (with `(folder of config_file)` when `base_dir` comes from rule 2), and for a folder that is not found, the full path it tried and the folder it started from (`relative to base_dir <dir>` for rules 1 and 2, `relative to the current directory <dir>` for rule 3).

### Keeping the service list in a repo

If your services live in one git repository, the service list can live there too, and be committed together with the services it describes. For example:

```
/var/Dev/nas-services/
├── isanager.yaml          <- the service list
├── metube/compose.yaml
└── gitea/compose.yaml
```

`~/.config/isanager/isanager.ini` then only needs one line in `[services]`:

```ini
[services]
config_file = ${VAR_DIR_SERVICES}/isanager.yaml
```

with `export VAR_DIR_SERVICES=/var/Dev/nas-services` in your shell profile. In `isanager.yaml`, paths are relative to the repo:

```yaml
services:
  - code: metube
    path: metube        # /var/Dev/nas-services/metube
    group: downloads
```

Adding a service is then one entry in `isanager.yaml`, in the same commit as the service's own folder. Clones of the repo in other places work the same way, as long as `VAR_DIR_SERVICES` points at them.

Point `config_file` at the file in the repo rather than symlinking it into `~/.config/isanager`: relative paths start from the folder that holds the path you give, so through a symlink they would start in `~/.config/isanager`.

## Usage

```
isanager [OPTIONS] <COMMAND> [TARGETS]...
```

Targets are service codes, or group names with `-g`. `-a` targets every service.

| Command | What it runs, in each service's folder |
|---|---|
| `up` | `docker compose up -d` |
| `down` | `docker compose down` |
| `recreate` | `docker compose up -d --force-recreate` |
| `update` | `docker compose pull`, then `docker compose up -d --force-recreate` only if the pull succeeded. For a service with `build: true`, `docker compose build --pull --no-cache` runs between the two, and the recreate only if the build succeeded too (see [Locally built images](#locally-built-images)). After all services, `docker image prune -f` runs once if at least one service was recreated. |
| `logs` | `docker compose logs`, or `docker compose logs -f` with `-f`. Exactly one service. |
| `status` | A table of the services (see below). Without targets it lists every service. |
| `check-disabled` | Shows whether services with `disabled: true` still run (see [Disabled services](#disabled-services)). Takes no targets or options. |
| `suspend` | Saves which services run, then stops every service (see [Rebooting the server](#rebooting-the-server)). Takes no targets or options. |
| `resume` | Starts the services saved by `suspend`. Takes no targets or options. |
| `self-update` | Replaces isanager with the latest release (see [Updating](#updating)). Takes no targets or options. |

| Option | Meaning |
|---|---|
| `-g`, `--group` | The targets are groups, not service codes. |
| `-a`, `--all` | Target every service. Not allowed with targets or with `-g`. |
| `-f`, `--follow` | Follow the log output. Only with `logs`. |
| `-h`, `--help` | Print help. |
| `-V`, `--version` | Print the version. |

Examples:

- `isanager up srvname`: bring up the service `srvname`
- `isanager update srv1 srv2`: update the services `srv1` and `srv2`
- `isanager up grpname -g`: bring up every service in the group `grpname`
- `isanager up grp1 grp2 -g`: bring up every service in the group `grp1` or `grp2`
- `isanager up -a`: bring up every service
- `isanager logs srvname -f`: follow the logs of `srvname` (Ctrl+C to stop)
- `isanager status`: show the status of every service
- `isanager status grpname -g`: show the status of the services in the group `grpname`

`up`, `down`, `recreate` and `update` go on with the next service when one fails, and end with a summary line such as `3 ok, 2 failed: foo, bar`. docker's output is shown only when a command fails, or always with `level = debug`.

### `status`

```
NAME       GROUP  STATUS  HEALTH   CONTAINERS  UPTIME
Nextcloud  cloud  up      healthy  2/2         2 hours
gitea      -      down             0/1
```

- `STATUS` is `up` when at least one container runs, `restarting` when none runs but one is stuck in a restart loop, and `down` otherwise.
- `HEALTH` is the healthcheck result when the service has one.
- A service whose state cannot be read gets an `error` row with the reason, for example `path not found: /srv/docker/nextcloud`.
- Colours are used only when stdout is a terminal and `NO_COLOR` is not set (or empty). For long lists, `isanager status | less` works.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Everything succeeded. Stopping `logs` with Ctrl+C counts as success. |
| 1 | At least one service failed, `status` has an error row or could not write its table, the final `docker image prune -f` failed, `self-update` failed, `check-disabled` found a disabled service that runs or could not be checked, or `suspend`/`resume` could not read a state, save the list or start or stop a service. |
| 2 | Usage or configuration error: invalid arguments, a validation failure, a missing or malformed `config.yaml`, or an invalid `isanager.ini`. |

## Migrating from the Python version

1. Move `config.yaml` to the config directory (see [Configuration](#configuration)). Make every `path` absolute, or set `base_dir` in `isanager.ini` to the folder relative paths should start from.
2. Replace `.env` with `isanager.ini`: `LOG_LEVEL=debug` becomes `level = debug` under `[logging]`. isanager no longer reads `.env` or the `LOG_LEVEL` environment variable. Variables used in `${VAR}` paths must now be set in the real environment.
3. Remove the `isanager()` function from your `.zshrc` or `.bashrc`, open a new shell, and check with `type isanager` that it points to the installed binary.

Every other difference is listed in [docs/decisions.md](docs/decisions.md).

## Development

See [CLAUDE.md](CLAUDE.md) for the architecture and conventions. Every change must pass the same checks as CI:

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo cov
cargo deny check
```

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
