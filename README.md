# Gitmun

Gitmun is a crossplatform desktop Git client built with Tauri (Rust + React/TypeScript).

![gitmun screenshot placeholder](docs/gitmun-example-screenshot.png)

## Get Gitmun
[![build result](https://build.opensuse.org/projects/home:cst8t:gitmun/packages/gitmun/badge.svg?type=default)](https://build.opensuse.org/package/show/home:cst8t:gitmun/gitmun)
[![Build Bundles](https://github.com/cst8t/gitmun/actions/workflows/build-bundles.yml/badge.svg)](https://github.com/cst8t/gitmun/actions/workflows/build-bundles.yml)

| Source | Platform | Link |
| --- | --- | --- |
| Releases | Cross-platform | https://github.com/cst8t/gitmun/releases |
| openSUSE Build Service | DEB, RPM, and AppImage (Various Linux Distros) | https://software.opensuse.org/download.html?project=home%3Acst8t%3Agitmun&package=gitmun|
| AUR | Arch Linux | https://aur.archlinux.org/packages/gitmun-bin |
| Flathub (Flatpak) | Linux | Coming Soon |
| Winget | Windows | ```winget install -e --id cst8t.gitmun``` |
| Microsoft Store | Windows | https://apps.microsoft.com/detail/9nbvnckh5j9v |

## File manager integration

Gitmun Shell adds commands for opening a repository, opening a new window,
cloning into a suggested subfolder and immediately initialising a directory.
Within a working tree, Update and Push ask for confirmation. Commit opens Changes
and Show Commit Log opens history. Add immediately stages the selected paths,
including deletions below selected directories. Multiple selections must share
one working tree.

For Linux, extract the matching Gitmun Shell archive and run
`./linux/install.sh --kde` for Dolphin or `./linux/install.sh --gnome` for
Nautilus. Use `--all` for both. Only Nautilus requires the Nautilus 4 Python
bindings. Restart Nautilus after active transfers finish. Dolphin requires
CMake, a C++17 compiler and development files for Qt 6 Widgets, KF6 KIO and
KF6 CoreAddons. Sign out and back in after installing the Dolphin plugin.
For an AppImage, append `--gitmun "/path/to/Gitmun.AppImage"`.
Remove the integrations with `./linux/uninstall.sh --all`.

Windows builds with the companion enabled include the Explorer extension in MSIX.
NSIS and MSI offer a preselected classic menu under **Show more options** on
Windows 11. To opt out silently, use `/NoShellIntegration` for NSIS or
`GITMUN_SHELL=0` for MSI. WinGet uses the switch for its selected installer.
See [packaging instructions](packaging/gitmun-shell.md) for release setup.

## What it does

- Open local repositories and inspect status, branches, tags, remotes, and history.
- Stage, commit, fetch, pull, and push without leaving the app.
- View operation output in the built-in Result Log.

## Local development

Prerequisites:

- Node.js + npm
- Rust toolchain
- Tauri prerequisites for your OS
- `git` on PATH

Install dependencies:

```bash
npm install
```

Run in development:

```bash
npm run tauri dev
```

Build desktop bundles:

```bash
npm run tauri build
```

## Command line launcher

Gitmun can be launched from a terminal or shell integration:

```bash
gitmun
gitmun .
gitmun open /path/to/repo
gitmun clone git@github.com:owner/repo.git /path/to/destination
gitmun clone --to /path/to/destination
gitmun clone --parent /path/to/containing/directory
gitmun clone https://github.com/owner/repo.git --start
gitmun init /path/to/folder
gitmun --reuse-window open .
gitmun --reuse-window update .
gitmun --reuse-window commit .
gitmun --reuse-window push .
gitmun --reuse-window add README.md src
gitmun --reuse-window log .
gitmun completions bash
gitmun version
```

`gitmun <path>` is the shorthand for opening a repository. `clone` accepts an optional repository URL or SSH path, an optional destination, and `--start` to begin cloning after the window opens. Use `--to` to set only the destination, or `--parent` to suggest a repository-named subdirectory as the URL is entered. `--parent` cannot be combined with an exact destination or `--start`. `init` defaults to the current directory when no path is supplied. Use `--help` for the full command reference.

The terminal and file manager run `push`, `update` and `add` immediately without opening a project or asking for confirmation. Push uses the current branch's tracked upstream and never forces. Update fetches and fast-forwards only. If history has diverged, open Gitmun to choose how to integrate the changes.

`gitmun commit .` opens a standalone Changes window. Stage or revert changes there, then commit the staged files. Select a file and choose **Open in Gitmun** to review its diff in the full application.

### Experimental Local Copy

Local Copy is disabled by default. Enable **Local Copy** under **Settings > Application > Experimental**, or set `enableLocalCopy = true` in `config.toml`. The command remains available for testing but is omitted from normal help and generated completions:

```bash
gitmun copy /path/to/source /path/to/destination
gitmun copy /path/to/source --to /path/to/destination --mode files-only --start
gitmun copy https://github.com/owner/repo.git /path/to/destination --mode complete-repository --start
```

`copy` opens the Local Copy tab and accepts optional source and destination values. Use `--mode files-only` or `--mode complete-repository`; `--start` requires both paths and an explicit mode. Files only copies every hidden, ignored, untracked, and tracked file physically present while excluding every `.git` entry. It preserves symbolic links and materialises checked-out submodules. An existing usable destination `.git` is preserved; otherwise Gitmun initialises a fresh repository. `--delete-existing` removes only the destination working tree. Complete repository recursively clones the source and requires a destination that does not exist.

Linux-only helper setup (if needed):

```bash
npm run linux:setup
```

### Experimental AI extension

Gitmun includes an opt-in AI extension for commit-message previews and conflict-resolution proposals. It is disabled by default and supports hosted, local and OpenAI-compatible providers. See [AI extension configuration](docs/ai-extension.md) for provider profiles, privacy controls and launch-time environment overrides.

## Notes

- Gitmun uses your system Git authentication setup (SSH agent, credential helpers, HTTPS tokens).
- Settings are stored in a TOML config file; the path is shown in the Settings window.
- macOS bundles are built in CI but are currently untested because I do not have access to macOS hardware. Any help testing macOS releases is greatly appreciated.
